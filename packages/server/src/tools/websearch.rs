//! `websearch` — real-time web search through the Exa / Parallel MCP endpoints,
//! ported from upstream `tool/websearch.ts` + `tool/mcp-websearch.ts`.

use std::io::Read;
use std::time::Duration;

use serde_json::{Value, json};

use super::{ToolContext, ToolOutcome};

const EXA_URL: &str = "https://mcp.exa.ai/mcp";
const PARALLEL_URL: &str = "https://search.parallel.ai/mcp";
const SEARCH_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;
const NO_RESULTS: &str = "No search results found. Please try a different query.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebSearchProvider {
    Exa,
    Parallel,
}

impl WebSearchProvider {
    pub fn id(self) -> &'static str {
        match self {
            Self::Exa => "exa",
            Self::Parallel => "parallel",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Exa => "Exa Web Search",
            Self::Parallel => "Parallel Web Search",
        }
    }
}

fn checksum(text: &str) -> u32 {
    text.bytes().fold(0u32, |acc, byte| {
        acc.wrapping_mul(31).wrapping_add(u32::from(byte))
    })
}

pub fn select_provider(session_id: &str) -> WebSearchProvider {
    if let Ok(override_provider) = std::env::var("DEVECO_WEBSEARCH_PROVIDER") {
        match override_provider.trim().to_ascii_lowercase().as_str() {
            "exa" => return WebSearchProvider::Exa,
            "parallel" => return WebSearchProvider::Parallel,
            _ => {}
        }
    }
    if checksum(session_id) % 2 == 0 {
        WebSearchProvider::Exa
    } else {
        WebSearchProvider::Parallel
    }
}

fn payload_text(payload: &str) -> Option<String> {
    let trimmed = payload.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    value["result"]["content"]
        .as_array()?
        .iter()
        .find_map(|item| {
            item["text"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .map(ToOwned::to_owned)
        })
}

pub fn parse_response(body: &str) -> Option<String> {
    if let Some(text) = payload_text(body) {
        return Some(text);
    }
    for line in body.lines() {
        let Some(data) = line.strip_prefix("data: ") else {
            continue;
        };
        if let Some(text) = payload_text(data) {
            return Some(text);
        }
    }
    None
}

fn search_args(provider: WebSearchProvider, input: &Value, query: &str, session_id: &str) -> Value {
    match provider {
        WebSearchProvider::Parallel => {
            let mut args = json!({
                "objective": query,
                "search_queries": [query],
            });
            if !session_id.is_empty() {
                args["session_id"] = json!(session_id);
            }
            args
        }
        WebSearchProvider::Exa => {
            let mut args = json!({
                "query": query,
                "type": input["type"].as_str().unwrap_or("auto"),
                "numResults": input["numResults"].as_f64().unwrap_or(8.0),
                "livecrawl": input["livecrawl"].as_str().unwrap_or("fallback"),
            });
            if let Some(limit) = input["contextMaxCharacters"].as_f64() {
                args["contextMaxCharacters"] = json!(limit);
            }
            args
        }
    }
}

fn call_provider(
    provider: WebSearchProvider,
    input: &Value,
    query: &str,
    session_id: &str,
) -> Result<Option<String>, String> {
    let (url, tool) = match provider {
        WebSearchProvider::Exa => (EXA_URL, "web_search_exa"),
        WebSearchProvider::Parallel => (PARALLEL_URL, "web_search"),
    };
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": search_args(provider, input, query, session_id),
        }
    });
    let agent = ureq::AgentBuilder::new().timeout(SEARCH_TIMEOUT).build();
    let mut request = agent
        .post(url)
        .set("Accept", "application/json, text/event-stream")
        .set("Content-Type", "application/json")
        .set("User-Agent", "deveco-code");
    match provider {
        WebSearchProvider::Exa => {
            if let Ok(key) = std::env::var("EXA_API_KEY")
                && !key.trim().is_empty()
            {
                request = request.set("x-api-key", key.trim());
            }
        }
        WebSearchProvider::Parallel => {
            if let Ok(key) = std::env::var("PARALLEL_API_KEY")
                && !key.trim().is_empty()
            {
                request = request.set("Authorization", &format!("Bearer {}", key.trim()));
            }
        }
    }
    let response = match request.send_string(&body.to_string()) {
        Ok(response) => response,
        Err(ureq::Error::Status(status, response)) => {
            let mut text = String::new();
            let _ = response.into_reader().take(1024).read_to_string(&mut text);
            return Err(format!(
                "{tool} request failed with status {status}: {}",
                text.trim()
            ));
        }
        Err(error) => return Err(format!("{tool} request failed: {error}")),
    };
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_RESPONSE_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{tool} response read failed: {error}"))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(parse_response(&text))
}

pub fn execute(input: &Value, context: &ToolContext<'_>) -> Result<ToolOutcome, String> {
    let query = input["query"]
        .as_str()
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .ok_or_else(|| "query is required".to_owned())?;
    let provider = select_provider(context.session_id);
    let result = call_provider(provider, input, query, context.session_id)?;
    Ok(ToolOutcome {
        title: format!("{}: {query}", provider.label()),
        output: result.unwrap_or_else(|| NO_RESULTS.to_owned()),
        metadata: json!({ "provider": provider.id() }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_direct_and_sse_payloads() {
        let direct = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"direct answer"}]}}"#;
        assert_eq!(parse_response(direct), Some("direct answer".to_owned()));
        let sse = "event: message\ndata: {\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"streamed answer\"}]}}\n\n";
        assert_eq!(parse_response(sse), Some("streamed answer".to_owned()));
        assert_eq!(parse_response("not json"), None);
    }

    #[test]
    fn builds_provider_specific_search_arguments() {
        let input = json!({"query": "ArkTS List 组件", "numResults": 3, "type": "deep", "livecrawl": "preferred"});
        let exa = search_args(WebSearchProvider::Exa, &input, "ArkTS List 组件", "ses_1");
        assert_eq!(exa["query"], "ArkTS List 组件");
        assert_eq!(exa["numResults"], 3.0);
        assert_eq!(exa["type"], "deep");
        assert_eq!(exa["livecrawl"], "preferred");
        let parallel = search_args(
            WebSearchProvider::Parallel,
            &input,
            "ArkTS List 组件",
            "ses_1",
        );
        assert_eq!(parallel["objective"], "ArkTS List 组件");
        assert_eq!(parallel["search_queries"][0], "ArkTS List 组件");
        assert_eq!(parallel["session_id"], "ses_1");
    }

    #[test]
    fn provider_selection_is_deterministic() {
        assert_eq!(select_provider("ses_1"), select_provider("ses_1"));
        let providers: Vec<_> = (0..8)
            .map(|index| select_provider(&format!("ses_{index}")).id())
            .collect();
        assert!(providers.contains(&"exa"));
    }
}
