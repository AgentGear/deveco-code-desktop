//! Streaming chat-completions client for OpenAI-compatible providers.

use std::cell::Cell;
use std::io::{BufRead, BufReader};

use serde_json::{Value, json};

use crate::providers::{Dialect, ResolvedModel};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LlmEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCall {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments: Option<String>,
    },
    Usage {
        input: u64,
        output: u64,
        reasoning: u64,
        cache_read: u64,
        cache_write: u64,
    },
    Finish {
        reason: String,
    },
}

fn build_request_body(
    model: &ResolvedModel,
    variant: Option<&str>,
    system: &str,
    messages: &[Value],
    tools: &[Value],
) -> Value {
    let mut wire_messages = Vec::with_capacity(messages.len() + 1);
    if !system.trim().is_empty() {
        wire_messages.push(json!({ "role": "system", "content": system }));
    }
    wire_messages.extend(messages.iter().cloned());
    let mut body = json!({
        "model": model.model_id,
        "messages": wire_messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.to_vec());
    }
    if let Some(variant) = variant.map(str::trim).filter(|variant| !variant.is_empty()) {
        body["reasoning_effort"] = json!(variant);
    }
    body
}

fn emit_completion_chunk(chunk: &Value, emit: &mut dyn FnMut(LlmEvent) -> bool) -> (bool, bool) {
    let mut keep_going = true;
    let mut finished = false;
    if let Some(usage) = chunk.get("usage").filter(|usage| usage.is_object()) {
        let cache_read = usage["prompt_tokens_details"]["cached_tokens"]
            .as_u64()
            .or_else(|| usage["prompt_cache_hit_tokens"].as_u64())
            .unwrap_or(0);
        let reasoning = usage["completion_tokens_details"]["reasoning_tokens"]
            .as_u64()
            .unwrap_or(0);
        keep_going &= emit(LlmEvent::Usage {
            input: usage["prompt_tokens"].as_u64().unwrap_or(0),
            output: usage["completion_tokens"].as_u64().unwrap_or(0),
            reasoning,
            cache_read,
            cache_write: 0,
        });
    }
    let Some(choices) = chunk["choices"].as_array() else {
        return (keep_going, finished);
    };
    for choice in choices {
        if let Some(reasoning) = choice["delta"]["reasoning_content"]
            .as_str()
            .or_else(|| choice["delta"]["reasoning"].as_str())
            .filter(|text| !text.is_empty())
        {
            keep_going &= emit(LlmEvent::ReasoningDelta(reasoning.to_owned()));
        }
        if let Some(content) = choice["delta"]["content"]
            .as_str()
            .filter(|text| !text.is_empty())
        {
            keep_going &= emit(LlmEvent::TextDelta(content.to_owned()));
        }
        if let Some(tool_calls) = choice["delta"]["tool_calls"].as_array() {
            for tool_call in tool_calls {
                let index = tool_call["index"].as_u64().unwrap_or(0) as usize;
                keep_going &= emit(LlmEvent::ToolCall {
                    index,
                    id: tool_call["id"].as_str().map(ToOwned::to_owned),
                    name: tool_call["function"]["name"]
                        .as_str()
                        .map(ToOwned::to_owned),
                    arguments: tool_call["function"]["arguments"]
                        .as_str()
                        .map(ToOwned::to_owned),
                });
            }
        }
        if let Some(reason) = choice["finish_reason"].as_str() {
            finished = true;
            keep_going &= emit(LlmEvent::Finish {
                reason: reason.to_owned(),
            });
        }
    }
    (keep_going, finished)
}

fn stream_openai_compatible(
    model: &ResolvedModel,
    variant: Option<&str>,
    system: &str,
    messages: &[Value],
    tools: &[Value],
    emit: &mut dyn FnMut(LlmEvent) -> bool,
) -> Result<(), String> {
    let url = format!("{}/chat/completions", model.base_url.trim_end_matches('/'));
    let body = build_request_body(model, variant, system, messages, tools);
    // NOTE: ureq 2.12 leaves the socket in a state that breaks body reads on
    // macOS when `timeout_connect` is configured, so use the default agent.
    let agent = ureq::agent();
    let mut request = agent
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Accept", "text/event-stream");
    if let Some(key) = model.api_key.as_deref() {
        request = request.set("Authorization", &format!("Bearer {key}"));
    }
    for (name, value) in &model.headers {
        request = request.set(name, value);
    }
    let response = match request.send_string(&body.to_string()) {
        Ok(response) => response,
        Err(ureq::Error::Status(status, response)) => {
            let detail = response.into_string().unwrap_or_default();
            let detail = detail.trim();
            let detail = if detail.chars().count() > 600 {
                detail.chars().take(600).collect::<String>()
            } else {
                detail.to_owned()
            };
            return Err(format!("模型服务返回 HTTP {status}：{detail}"));
        }
        Err(error) => return Err(format!("模型请求失败：{error}")),
    };
    let content_type = response
        .header("content-type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !content_type.contains("text/event-stream") && content_type.contains("json") {
        let text = response.into_string().map_err(|error| error.to_string())?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("模型响应不是有效 JSON：{error}"))?;
        if let Some(message) = value["choices"][0]["message"].as_object() {
            if let Some(reasoning) = message
                .get("reasoning_content")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            {
                emit(LlmEvent::ReasoningDelta(reasoning.to_owned()));
            }
            if let Some(content) = message
                .get("content")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
            {
                emit(LlmEvent::TextDelta(content.to_owned()));
            }
            if let Some(tool_calls) = message.get("tool_calls").and_then(Value::as_array) {
                for (index, tool_call) in tool_calls.iter().enumerate() {
                    emit(LlmEvent::ToolCall {
                        index,
                        id: tool_call["id"].as_str().map(ToOwned::to_owned),
                        name: tool_call["function"]["name"]
                            .as_str()
                            .map(ToOwned::to_owned),
                        arguments: tool_call["function"]["arguments"]
                            .as_str()
                            .map(ToOwned::to_owned),
                    });
                }
            }
        }
        let mut usage = value.clone();
        usage["choices"] = Value::Array(Vec::new());
        if usage.get("usage").is_some_and(Value::is_object) {
            emit_completion_chunk(&usage, emit);
        }
        emit(LlmEvent::Finish {
            reason: "stop".to_owned(),
        });
        return Ok(());
    }

    let reader = response.into_reader();
    let mut reader = BufReader::new(reader);
    let mut line = String::new();
    let mut event_name = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| format!("读取模型流失败：{error}"))?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            event_name.clear();
            continue;
        }
        if let Some(name) = trimmed.strip_prefix("event:") {
            event_name = name.trim().to_owned();
            continue;
        }
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() {
            continue;
        }
        if data == "[DONE]" {
            break;
        }
        let Ok(chunk) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        if event_name.eq_ignore_ascii_case("error")
            || chunk.get("error").is_some_and(|error| !error.is_null())
        {
            return Err(provider_stream_error(&chunk));
        }
        let (keep_going, _) = emit_completion_chunk(&chunk, emit);
        if !keep_going {
            break;
        }
    }
    Ok(())
}

fn provider_stream_error(chunk: &Value) -> String {
    let error = chunk.get("error").unwrap_or(chunk);
    let message = error["message"]
        .as_str()
        .or_else(|| error["error"]["message"].as_str())
        .or_else(|| error.as_str())
        .filter(|message| !message.trim().is_empty())
        .unwrap_or("模型服务返回未知错误");
    match error["type"].as_str().filter(|kind| !kind.is_empty()) {
        Some(kind) => format!("模型服务返回错误（{kind}）：{message}"),
        None => format!("模型服务返回错误：{message}"),
    }
}

fn stream_anthropic(
    model: &ResolvedModel,
    variant: Option<&str>,
    system: &str,
    messages: &[Value],
    tools: &[Value],
    emit: &mut dyn FnMut(LlmEvent) -> bool,
) -> Result<(), String> {
    let url = format!("{}/messages", model.base_url.trim_end_matches('/'));
    let mut wire_messages = Vec::new();
    for message in messages {
        let role = message["role"].as_str().unwrap_or("user");
        if role == "tool" {
            continue;
        }
        let text = message["content"].as_str().unwrap_or_default();
        wire_messages.push(json!({
            "role": if role == "assistant" { "assistant" } else { "user" },
            "content": [{ "type": "text", "text": text }],
        }));
    }
    let wire_tools = tools
        .iter()
        .filter_map(|tool| {
            let function = &tool["function"];
            Some(json!({
                "name": function["name"].as_str()?,
                "description": function["description"].as_str().unwrap_or_default(),
                "input_schema": function["parameters"].clone(),
            }))
        })
        .collect::<Vec<_>>();
    let mut body = json!({
        "model": model.model_id,
        "max_tokens": 8192,
        "messages": wire_messages,
        "stream": true,
    });
    if !system.trim().is_empty() {
        body["system"] = json!(system);
    }
    if !wire_tools.is_empty() {
        body["tools"] = Value::Array(wire_tools);
    }
    if let Some(variant) = variant.map(str::trim).filter(|variant| !variant.is_empty()) {
        body["thinking"] = json!({ "type": "enabled", "budget_tokens": 4096 });
        body["effort"] = json!(variant);
    }
    // NOTE: ureq 2.12 leaves the socket in a state that breaks body reads on
    // macOS when `timeout_connect` is configured, so use the default agent.
    let agent = ureq::agent();
    let mut request = agent
        .post(&url)
        .set("Content-Type", "application/json")
        .set("Accept", "text/event-stream")
        .set("anthropic-version", "2023-06-01");
    if let Some(key) = model.api_key.as_deref() {
        request = request.set("x-api-key", key);
    }
    let response = match request.send_string(&body.to_string()) {
        Ok(response) => response,
        Err(ureq::Error::Status(status, response)) => {
            let detail = response.into_string().unwrap_or_default();
            return Err(format!("模型服务返回 HTTP {status}：{}", detail.trim()));
        }
        Err(error) => return Err(format!("模型请求失败：{error}")),
    };
    let mut reader = BufReader::new(response.into_reader());
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| format!("读取模型流失败：{error}"))?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let Ok(event) = serde_json::from_str::<Value>(data.trim()) else {
            continue;
        };
        match event["type"].as_str() {
            Some("content_block_start") => {
                let block = &event["content_block"];
                if block["type"].as_str() == Some("tool_use") {
                    emit(LlmEvent::ToolCall {
                        index: event["index"].as_u64().unwrap_or(0) as usize,
                        id: block["id"].as_str().map(ToOwned::to_owned),
                        name: block["name"].as_str().map(ToOwned::to_owned),
                        arguments: None,
                    });
                }
            }
            Some("content_block_delta") => match event["delta"]["type"].as_str() {
                Some("text_delta") => {
                    if let Some(text) = event["delta"]["text"].as_str() {
                        emit(LlmEvent::TextDelta(text.to_owned()));
                    }
                }
                Some("thinking_delta") => {
                    if let Some(text) = event["delta"]["thinking"].as_str() {
                        emit(LlmEvent::ReasoningDelta(text.to_owned()));
                    }
                }
                Some("input_json_delta") => {
                    if let Some(partial) = event["delta"]["partial_json"].as_str() {
                        emit(LlmEvent::ToolCall {
                            index: event["index"].as_u64().unwrap_or(0) as usize,
                            id: None,
                            name: None,
                            arguments: Some(partial.to_owned()),
                        });
                    }
                }
                _ => {}
            },
            Some("message_start") => {
                let usage = &event["message"]["usage"];
                emit(LlmEvent::Usage {
                    input: usage["input_tokens"].as_u64().unwrap_or(0),
                    output: 0,
                    reasoning: 0,
                    cache_read: usage["cache_read_input_tokens"].as_u64().unwrap_or(0),
                    cache_write: usage["cache_creation_input_tokens"].as_u64().unwrap_or(0),
                });
            }
            Some("message_delta") => {
                let usage = &event["usage"];
                emit(LlmEvent::Usage {
                    input: 0,
                    output: usage["output_tokens"].as_u64().unwrap_or(0),
                    reasoning: 0,
                    cache_read: 0,
                    cache_write: 0,
                });
                if let Some(reason) = event["delta"]["stop_reason"].as_str() {
                    emit(LlmEvent::Finish {
                        reason: reason.to_owned(),
                    });
                }
            }
            Some("message_stop") => break,
            _ => {}
        }
    }
    Ok(())
}

/// Run one streaming completion. `emit` returns `false` to stop reading early.
pub fn stream_chat(
    model: &ResolvedModel,
    variant: Option<&str>,
    system: &str,
    messages: &[Value],
    tools: &[Value],
    emit: &mut dyn FnMut(LlmEvent) -> bool,
) -> Result<(), String> {
    for attempt in 0..2 {
        let emitted = Cell::new(false);
        let result = {
            let mut tracked = |event: LlmEvent| {
                emitted.set(true);
                emit(event)
            };
            match model.dialect {
                Dialect::OpenAiCompatible => {
                    stream_openai_compatible(model, variant, system, messages, tools, &mut tracked)
                }
                Dialect::Anthropic => {
                    stream_anthropic(model, variant, system, messages, tools, &mut tracked)
                }
            }
        };
        match result {
            Ok(()) => return Ok(()),
            Err(error) if attempt == 0 && !emitted.get() && retryable_stream_error(&error) => {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!("stream_chat always returns from the first or second attempt")
}

fn retryable_stream_error(error: &str) -> bool {
    if error.starts_with("读取模型流失败") || error.starts_with("模型请求失败") {
        return true;
    }
    let Some(status) = error
        .strip_prefix("模型服务返回 HTTP ")
        .and_then(|rest| rest.split('：').next())
        .and_then(|status| status.parse::<u16>().ok())
    else {
        return false;
    };
    status == 429 || status >= 500
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::ResolvedModel;
    use std::io::Read;

    fn model(base_url: &str) -> ResolvedModel {
        ResolvedModel {
            provider_id: "deepseek".to_owned(),
            model_id: "deepseek-v4-flash".to_owned(),
            base_url: base_url.to_owned(),
            api_key: Some("sk-test".to_owned()),
            dialect: Dialect::OpenAiCompatible,
            headers: Vec::new(),
            context_limit: 0,
        }
    }

    /// Drain one HTTP request (headers plus `Content-Length` body) before the
    /// mock answers. Responding after a single partial read could close the
    /// socket while the client is still writing, turning the mock into a RST.
    fn read_http_request(stream: &mut std::net::TcpStream) {
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
            let Some(head_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8_lossy(&buffer[..head_end]).to_ascii_lowercase();
            let content_length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if buffer.len() >= head_end + 4 + content_length {
                return;
            }
        }
    }

    #[test]
    fn request_body_includes_system_tools_and_variant() {
        let body = build_request_body(
            &model("https://api.deepseek.com"),
            Some("high"),
            "system prompt",
            &[json!({ "role": "user", "content": "hi" })],
            &[json!({ "type": "function", "function": { "name": "read" } })],
        );
        assert_eq!(body["model"], "deepseek-v4-flash");
        assert_eq!(body["stream"], true);
        assert_eq!(body["reasoning_effort"], "high");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["content"], "hi");
        assert_eq!(body["tools"][0]["function"]["name"], "read");
    }

    #[test]
    fn parses_text_reasoning_tool_calls_and_usage_chunks() {
        let mut events = Vec::new();
        let mut emit = |event: LlmEvent| {
            events.push(event);
            true
        };
        emit_completion_chunk(
            &json!({ "choices": [{ "delta": { "content": "你好" } }] }),
            &mut emit,
        );
        emit_completion_chunk(
            &json!({ "choices": [{ "delta": { "reasoning_content": "先想" } }] }),
            &mut emit,
        );
        emit_completion_chunk(
            &json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "call_1", "function": { "name": "read", "arguments": "{\"filePath\":" } }] } }] }),
            &mut emit,
        );
        emit_completion_chunk(
            &json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }], "usage": { "prompt_tokens": 10, "completion_tokens": 5, "completion_tokens_details": { "reasoning_tokens": 2 }, "prompt_cache_hit_tokens": 4 } }),
            &mut emit,
        );
        assert_eq!(events[0], LlmEvent::TextDelta("你好".to_owned()));
        assert_eq!(events[1], LlmEvent::ReasoningDelta("先想".to_owned()));
        assert_eq!(
            events[2],
            LlmEvent::ToolCall {
                index: 0,
                id: Some("call_1".to_owned()),
                name: Some("read".to_owned()),
                arguments: Some("{\"filePath\":".to_owned()),
            }
        );
        assert!(events.contains(&LlmEvent::Usage {
            input: 10,
            output: 5,
            reasoning: 2,
            cache_read: 4,
            cache_write: 0,
        }));
        assert!(events.contains(&LlmEvent::Finish {
            reason: "tool_calls".to_owned(),
        }));
    }

    #[test]
    fn stream_chat_reads_sse_from_a_local_mock_server() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2}}\n\ndata: [DONE]\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
            );
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        read_http_request(&mut stream);
                        let _ = stream.write_all(response.as_bytes());
                        break;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => return,
                }
            }
            let retry_deadline = Instant::now() + Duration::from_millis(500);
            while Instant::now() < retry_deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        read_http_request(&mut stream);
                        let _ = stream.write_all(response.as_bytes());
                        break;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        let mut text = String::new();
        let mut usage = None;
        let result = stream_chat(
            &model(&format!("http://127.0.0.1:{port}")),
            None,
            "sys",
            &[json!({ "role": "user", "content": "hi" })],
            &[],
            &mut |event| {
                match event {
                    LlmEvent::TextDelta(delta) => text.push_str(&delta),
                    LlmEvent::Usage { input, output, .. } => usage = Some((input, output)),
                    _ => {}
                }
                true
            },
        );
        server.join().unwrap();
        result.unwrap();
        assert_eq!(text, "hello");
        assert_eq!(usage, Some((3, 2)));
    }

    #[test]
    fn stream_chat_retries_before_any_event_is_emitted() {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                read_http_request(&mut stream);
                let response = if attempt == 0 {
                    "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbusy".to_owned()
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned()
                };
                let _ = stream.write_all(response.as_bytes());
            }
        });
        let mut text = String::new();
        let result = stream_chat(
            &model(&format!("http://127.0.0.1:{port}")),
            None,
            "sys",
            &[json!({ "role": "user", "content": "hi" })],
            &[],
            &mut |event| {
                if let LlmEvent::TextDelta(delta) = event {
                    text.push_str(&delta);
                }
                true
            },
        );
        server.join().unwrap();
        result.unwrap();
        assert_eq!(text, "ok");
    }

    #[test]
    fn stream_chat_surfaces_sse_error_event() {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_http_request(&mut stream);
            let response = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\nid: 0\ndata: \nevent: error\ndata: {\"error\":{\"message\":\"服务器资源紧张，请稍后重试或配置自定义模型。\",\"type\":\"ModelServiceRateLimit\",\"code\":\"403\"}}\n\n";
            let _ = stream.write_all(response.as_bytes());
        });
        let result = stream_chat(
            &model(&format!("http://127.0.0.1:{port}")),
            None,
            "sys",
            &[json!({ "role": "user", "content": "hi" })],
            &[],
            &mut |_| true,
        );
        server.join().unwrap();
        let error = result.unwrap_err();
        assert!(error.contains("ModelServiceRateLimit"), "{error}");
        assert!(error.contains("服务器资源紧张"), "{error}");
    }
}
