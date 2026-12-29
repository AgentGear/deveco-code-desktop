use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use crate::history::{SessionHistoryProjection, parse_session_messages_with_revert};
use crate::http::{HttpBody, LoopbackHttp};
use crate::{
    AgentAuthAuthorization, AgentAuthKind, AgentAuthMethod, AgentAuthPrompt,
    AgentAuthPromptCondition, AgentAuthPromptKind, AgentAuthPromptOption, AgentCommandInfo,
    AgentCommandRequest, AgentCustomModelRequest, AgentError, AgentGoal, AgentGoalAction,
    AgentGoalStatus, AgentMcpServer, AgentMcpStatus, AgentMcpTransport, AgentMode, AgentModel,
    AgentOAuthMethod, AgentPermissionRule, AgentPrompt, AgentProviderAuth, AgentSessionSummary,
    AgentSkill, AgentSubagent, ProductAgreement,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const SESSION_CREATE_TIMEOUT: Duration = Duration::from_secs(30);
const MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(15);
const PROVIDER_AUTH_TIMEOUT: Duration = Duration::from_secs(20);
const OAUTH_START_TIMEOUT: Duration = Duration::from_secs(30);
const OAUTH_CODE_TIMEOUT: Duration = Duration::from_secs(30);
const OAUTH_CALLBACK_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const CATALOG_TIMEOUT: Duration = Duration::from_secs(5);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MCP_TOGGLE_TIMEOUT: Duration = Duration::from_secs(60);
const MCP_AUTH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_COMMANDS: usize = 200;
const MAX_COMMAND_HINTS: usize = 12;
const MAX_COMMAND_HINT_CHARS: usize = 80;
const MAX_COMMAND_DESCRIPTION_CHARS: usize = 500;
const MAX_COMMAND_RESULT_CHARS: usize = 200_000;
const MAX_MCP_ERROR_CHARS: usize = 400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommandOutcome {
    pub(crate) message_id: Option<String>,
    pub(crate) text: Option<String>,
}

#[derive(Clone)]
pub(crate) struct DevEcoClient {
    http: LoopbackHttp,
    directory: PathBuf,
}

impl DevEcoClient {
    pub(crate) fn new(port: u16, username: &str, password: &str, directory: PathBuf) -> Self {
        Self {
            http: LoopbackHttp::new(port, username, password),
            directory,
        }
    }

    pub(crate) fn health(&self) -> Result<bool, AgentError> {
        let value = self
            .http
            .json("GET", "/api/health", None, Duration::from_millis(800))?;
        Ok(value["healthy"].as_bool().unwrap_or(false))
    }

    pub(crate) fn create_session(&self, title: &str) -> Result<String, AgentError> {
        let path = self.path("/session");
        let value = self.http.json(
            "POST",
            &path,
            Some(&json!({ "title": title })),
            SESSION_CREATE_TIMEOUT,
        )?;
        value["id"].as_str().map(ToOwned::to_owned).ok_or_else(|| {
            AgentError::Protocol("session response did not contain an id".to_owned())
        })
    }

    pub(crate) fn prompt_async(
        &self,
        session_id: &str,
        prompt: &AgentPrompt,
        model: Option<&AgentModel>,
        variant: Option<&str>,
        mode: Option<&str>,
    ) -> Result<(), AgentError> {
        let path = self.path(&format!("/session/{session_id}/prompt_async"));
        let body = prompt_body(prompt, model, variant, mode);
        self.http
            .json("POST", &path, Some(&body), REQUEST_TIMEOUT)?;
        Ok(())
    }

    pub(crate) fn summarize_session(
        &self,
        session_id: &str,
        provider_id: &str,
        model_id: &str,
        manual: bool,
    ) -> Result<(), AgentError> {
        let encoded_id = percent_encode(session_id.as_bytes());
        let value = self.http.json(
            "POST",
            &self.path(&format!("/session/{encoded_id}/summarize")),
            Some(&json!({
                "providerID": provider_id,
                "modelID": model_id,
                "auto": !manual
            })),
            COMMAND_TIMEOUT,
        )?;
        if value.as_bool() == Some(true) || value.is_object() {
            Ok(())
        } else {
            Err(AgentError::Protocol(
                "summarize response did not confirm completion".to_owned(),
            ))
        }
    }

    pub(crate) fn list_commands(&self) -> Result<Vec<AgentCommandInfo>, AgentError> {
        let value = self
            .http
            .json("GET", &self.path("/command"), None, CATALOG_TIMEOUT)?;
        parse_commands(&value)
    }

    pub(crate) fn send_command(
        &self,
        session_id: &str,
        request: &AgentCommandRequest,
        model: Option<&AgentModel>,
        variant: Option<&str>,
    ) -> Result<CommandOutcome, AgentError> {
        let encoded_id = percent_encode(session_id.as_bytes());
        let mut body = json!({
            "command": request.command,
            "arguments": request.arguments,
        });
        if let Some(message_id) = request
            .message_id
            .as_deref()
            .filter(|message_id| !message_id.trim().is_empty())
        {
            body["messageID"] = json!(message_id);
        }
        if let Some(model) = model {
            body["model"] = json!(format!("{}/{}", model.provider_id, model.model_id));
        }
        if let Some(variant) = variant.map(str::trim).filter(|variant| !variant.is_empty()) {
            body["variant"] = json!(variant);
        }
        let value = self.http.json(
            "POST",
            &self.path(&format!("/session/{encoded_id}/command")),
            Some(&body),
            COMMAND_TIMEOUT,
        )?;
        Ok(parse_command_outcome(&value, request.message_id.as_deref()))
    }

    pub(crate) fn list_skills(&self) -> Result<Vec<AgentSkill>, AgentError> {
        let value = self
            .http
            .json("GET", &self.path("/skill"), None, CATALOG_TIMEOUT)?;
        parse_skills(&value)
    }

    pub(crate) fn list_agents(&self) -> Result<(Vec<AgentMode>, Vec<AgentSubagent>), AgentError> {
        let value = self
            .http
            .json("GET", &self.path("/agent"), None, CATALOG_TIMEOUT)?;
        parse_agents(&value)
    }

    pub(crate) fn list_mcp_servers(&self) -> Result<Vec<AgentMcpServer>, AgentError> {
        let value = self
            .http
            .json("GET", &self.path("/mcp"), None, CATALOG_TIMEOUT)?;
        parse_mcp_servers(&value)
    }

    pub(crate) fn set_mcp_connected(
        &self,
        name: &str,
        connected: bool,
    ) -> Result<Vec<AgentMcpServer>, AgentError> {
        let verb = if connected { "connect" } else { "disconnect" };
        let encoded = percent_encode(name.as_bytes());
        self.http.json(
            "POST",
            &self.path(&format!("/mcp/{encoded}/{verb}")),
            None,
            MCP_TOGGLE_TIMEOUT,
        )?;
        self.list_mcp_servers()
    }

    pub(crate) fn authenticate_mcp_server(
        &self,
        name: &str,
    ) -> Result<Vec<AgentMcpServer>, AgentError> {
        let encoded = percent_encode(name.as_bytes());
        self.http.json(
            "POST",
            &self.path(&format!("/mcp/{encoded}/auth/authenticate")),
            None,
            MCP_AUTH_TIMEOUT,
        )?;
        self.list_mcp_servers()
    }

    pub(crate) fn add_mcp_server(
        &self,
        name: &str,
        transport: &AgentMcpTransport,
    ) -> Result<Vec<AgentMcpServer>, AgentError> {
        let value = self.http.json(
            "POST",
            &self.path("/mcp"),
            Some(&json!({ "name": name, "config": transport.to_json() })),
            MCP_TOGGLE_TIMEOUT,
        )?;
        match parse_mcp_servers(&value) {
            Ok(servers) if !servers.is_empty() => Ok(servers),
            _ => self.list_mcp_servers(),
        }
    }

    pub(crate) fn list_sessions(&self) -> Result<Vec<AgentSessionSummary>, AgentError> {
        let value = self
            .http
            .json("GET", &self.path("/session"), None, CATALOG_TIMEOUT)?;
        parse_sessions(&value)
    }

    pub(crate) fn session_history(
        &self,
        session_id: &str,
    ) -> Result<SessionHistoryProjection, AgentError> {
        let encoded_id = percent_encode(session_id.as_bytes());
        let session = self.http.json(
            "GET",
            &self.path(&format!("/session/{encoded_id}")),
            None,
            CATALOG_TIMEOUT,
        )?;
        let revert_message_id = parse_session_revert_message_id(&session);
        let value = self.http.json(
            "GET",
            &self.path(&format!("/session/{encoded_id}/message")),
            None,
            CATALOG_TIMEOUT,
        )?;
        let mut history = parse_session_messages_with_revert(&value, revert_message_id.as_deref())?;
        history.revert_message_id = revert_message_id;
        history.agent = session["agent"]
            .as_str()
            .map(str::trim)
            .filter(|agent| !agent.is_empty())
            .map(ToOwned::to_owned);
        history.goal = parse_session_goal(&session);
        Ok(history)
    }

    pub(crate) fn list_models(&self) -> Result<Vec<AgentModel>, AgentError> {
        let value = self.http.json(
            "GET",
            &self.path("/config/providers"),
            None,
            MODEL_LIST_TIMEOUT,
        )?;
        parse_models(&value)
    }

    pub(crate) fn list_provider_auth(&self) -> Result<Vec<AgentProviderAuth>, AgentError> {
        let methods = self.http.json(
            "GET",
            &self.path("/provider/auth"),
            None,
            PROVIDER_AUTH_TIMEOUT,
        )?;
        let credentials = self
            .http
            .json("GET", "/auth", None, PROVIDER_AUTH_TIMEOUT)?;
        parse_provider_auth(&methods, &credentials)
    }

    pub(crate) fn start_provider_oauth(
        &self,
        provider_id: &str,
        method: usize,
        inputs: &[(String, String)],
    ) -> Result<AgentAuthAuthorization, AgentError> {
        let path = format!(
            "/provider/{}/oauth/authorize",
            percent_encode(provider_id.as_bytes())
        );
        let inputs = string_map(inputs);
        let value = self.http.json(
            "POST",
            &path,
            Some(&json!({ "method": method, "inputs": inputs })),
            OAUTH_START_TIMEOUT,
        )?;
        parse_auth_authorization(&value)
    }

    pub(crate) fn complete_provider_oauth(
        &self,
        provider_id: &str,
        method: usize,
        code: Option<&str>,
    ) -> Result<bool, AgentError> {
        let path = format!(
            "/provider/{}/oauth/callback",
            percent_encode(provider_id.as_bytes())
        );
        let code = code.map(str::trim).filter(|code| !code.is_empty());
        let mut body = json!({ "method": method });
        if let Some(code) = code {
            body["code"] = json!(code);
        }
        let timeout = if code.is_some() {
            OAUTH_CODE_TIMEOUT
        } else {
            OAUTH_CALLBACK_TIMEOUT
        };
        let value = self.http.json("POST", &path, Some(&body), timeout)?;
        parse_success_bool(&value, "OAuth callback")
    }

    pub(crate) fn cancel_provider_oauth(&self, provider_id: &str) -> Result<bool, AgentError> {
        let path = format!(
            "/provider/{}/oauth/cancel",
            percent_encode(provider_id.as_bytes())
        );
        let value = self
            .http
            .json("POST", &path, Some(&json!({})), REQUEST_TIMEOUT)?;
        parse_success_bool(&value, "OAuth cancel")
    }

    pub(crate) fn save_provider_api_key(
        &self,
        provider_id: &str,
        key: &str,
        metadata: &[(String, String)],
    ) -> Result<bool, AgentError> {
        let path = format!("/auth/{}", percent_encode(provider_id.as_bytes()));
        let mut body = json!({ "type": "api", "key": key });
        if !metadata.is_empty() {
            body["metadata"] = json!(string_map(metadata));
        }
        let value = self.http.json("PUT", &path, Some(&body), REQUEST_TIMEOUT)?;
        parse_success_bool(&value, "API key save")
    }

    pub(crate) fn add_custom_model(
        &self,
        request: &AgentCustomModelRequest,
    ) -> Result<bool, AgentError> {
        let path = format!(
            "/provider-config/{}",
            percent_encode(request.provider_id.as_bytes())
        );
        let body = json!({
            "name": request.provider_name,
            "base_url": request.base_url,
            "api_key": request.api_key,
            "model_id": request.model_id,
            "model_name": request.model_name,
            "context_limit": request.context_limit,
        });
        let value = self.http.json("PUT", &path, Some(&body), REQUEST_TIMEOUT)?;
        parse_success_bool(&value, "custom model save")
    }

    pub(crate) fn remove_custom_model(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Result<bool, AgentError> {
        let path = format!(
            "/provider-config/{}/model/{}",
            percent_encode(provider_id.as_bytes()),
            percent_encode(model_id.as_bytes())
        );
        let value = self.http.json("DELETE", &path, None, REQUEST_TIMEOUT)?;
        parse_success_bool(&value, "custom model delete")
    }

    pub(crate) fn product_agreement(&self) -> Result<ProductAgreement, AgentError> {
        let value = self
            .http
            .json("GET", "/global/product-agreement", None, REQUEST_TIMEOUT)?;
        parse_agreement(&value)
    }

    pub(crate) fn accept_product_agreement(
        &self,
        version: &str,
    ) -> Result<ProductAgreement, AgentError> {
        let value = self.http.json(
            "POST",
            "/global/product-agreement",
            Some(&json!({ "version": version, "accepted": true })),
            REQUEST_TIMEOUT,
        )?;
        parse_agreement(&value)
    }

    pub(crate) fn delete_session(&self, session_id: &str) -> Result<(), AgentError> {
        self.http.json(
            "DELETE",
            &self.path(&format!("/session/{session_id}")),
            None,
            REQUEST_TIMEOUT,
        )?;
        Ok(())
    }

    pub(crate) fn update_session_archive(
        &self,
        session_id: &str,
        archived_at: Option<u64>,
    ) -> Result<Option<u64>, AgentError> {
        let encoded_id = percent_encode(session_id.as_bytes());
        let archived = archived_at.filter(|timestamp| *timestamp > 0).unwrap_or(0);
        let value = self.http.json(
            "PATCH",
            &self.path(&format!("/session/{encoded_id}")),
            Some(&json!({ "time": { "archived": archived } })),
            REQUEST_TIMEOUT,
        )?;
        Ok(parse_session_archived_at(&value))
    }

    pub(crate) fn update_session_permission(
        &self,
        session_id: &str,
        permission: &[AgentPermissionRule],
    ) -> Result<(), AgentError> {
        let encoded_id = percent_encode(session_id.as_bytes());
        let value = self.http.json(
            "PATCH",
            &self.path(&format!("/session/{encoded_id}")),
            Some(&json!({ "permission": permission })),
            REQUEST_TIMEOUT,
        )?;
        if value.is_object() {
            Ok(())
        } else {
            Err(AgentError::Protocol(
                "session permission response was not an object".to_owned(),
            ))
        }
    }

    pub(crate) fn revert_session(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<Option<String>, AgentError> {
        let encoded_id = percent_encode(session_id.as_bytes());
        let value = self.http.json(
            "POST",
            &self.path(&format!("/session/{encoded_id}/revert")),
            Some(&json!({ "messageID": message_id })),
            REQUEST_TIMEOUT,
        )?;
        Ok(parse_session_revert_message_id(&value))
    }

    pub(crate) fn unrevert_session(&self, session_id: &str) -> Result<Option<String>, AgentError> {
        let encoded_id = percent_encode(session_id.as_bytes());
        let value = self.http.json(
            "POST",
            &self.path(&format!("/session/{encoded_id}/unrevert")),
            None,
            REQUEST_TIMEOUT,
        )?;
        Ok(parse_session_revert_message_id(&value))
    }

    pub(crate) fn fork_session(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> Result<AgentSessionSummary, AgentError> {
        let encoded_id = percent_encode(session_id.as_bytes());
        let value = self.http.json(
            "POST",
            &self.path(&format!("/session/{encoded_id}/fork")),
            Some(&json!({ "messageID": message_id })),
            REQUEST_TIMEOUT,
        )?;
        parse_forked_session(&value)
    }

    pub(crate) fn abort(&self, session_id: &str) -> Result<(), AgentError> {
        self.http.json(
            "POST",
            &self.path(&format!("/session/{session_id}/abort")),
            None,
            REQUEST_TIMEOUT,
        )?;
        Ok(())
    }

    pub(crate) fn goal_command(
        &self,
        session_id: &str,
        action: AgentGoalAction,
    ) -> Result<Option<AgentGoal>, AgentError> {
        let encoded_id = percent_encode(session_id.as_bytes());
        let value = self.http.json(
            "POST",
            &self.path(&format!("/session/{encoded_id}/goal")),
            Some(&json!({ "action": action.as_str() })),
            REQUEST_TIMEOUT,
        )?;
        Ok(parse_goal_object(&value["goal"]))
    }

    pub(crate) fn reply_permission(&self, request_id: &str, reply: &str) -> Result<(), AgentError> {
        self.http.json(
            "POST",
            &self.path(&format!("/permission/{request_id}/reply")),
            Some(&json!({ "reply": reply })),
            REQUEST_TIMEOUT,
        )?;
        Ok(())
    }

    pub(crate) fn reply_question(
        &self,
        request_id: &str,
        answers: &[Vec<String>],
    ) -> Result<(), AgentError> {
        self.http.json(
            "POST",
            &self.path(&format!("/question/{request_id}/reply")),
            Some(&json!({ "answers": answers })),
            REQUEST_TIMEOUT,
        )?;
        Ok(())
    }

    pub(crate) fn subscribe(&self) -> Result<HttpBody<TcpStream>, AgentError> {
        self.http.open_sse(&self.path("/event"))
    }

    fn path(&self, endpoint: &str) -> String {
        format!(
            "{endpoint}?directory={}",
            percent_encode(self.directory.to_string_lossy().as_bytes())
        )
    }
}

fn prompt_body(
    prompt: &AgentPrompt,
    model: Option<&AgentModel>,
    variant: Option<&str>,
    mode: Option<&str>,
) -> Value {
    let mut parts = vec![json!({
        "type": "text",
        "text": prompt.text,
    })];
    for mention in &prompt.mentions {
        if mention.name.trim().is_empty()
            || mention.start >= mention.end
            || mention.end > prompt.text.len()
            || !prompt.text.is_char_boundary(mention.start)
            || !prompt.text.is_char_boundary(mention.end)
            || prompt.text.get(mention.start..mention.end) != Some(mention.value.as_str())
        {
            continue;
        }
        parts.push(json!({
            "type": "agent",
            "name": mention.name,
            "source": {
                "value": mention.value,
                "start": utf16_offset(&prompt.text, mention.start),
                "end": utf16_offset(&prompt.text, mention.end),
            }
        }));
    }
    for file in &prompt.files {
        if file.mime.trim().is_empty()
            || file.filename.trim().is_empty()
            || file.url.trim().is_empty()
        {
            continue;
        }
        parts.push(json!({
            "type": "file",
            "url": file.url,
            "mime": file.mime,
            "filename": file.filename,
        }));
    }
    let mut body = json!({ "parts": parts });
    if let Some(message_id) = prompt
        .message_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    {
        body["messageID"] = json!(message_id);
    }
    if let Some(model) = model {
        body["model"] = json!({
            "providerID": model.provider_id,
            "modelID": model.model_id,
        });
    }
    if let Some(variant) = variant.map(str::trim).filter(|variant| !variant.is_empty()) {
        body["variant"] = json!(variant);
    }
    if let Some(mode) = mode.map(str::trim).filter(|mode| !mode.is_empty()) {
        body["agent"] = json!(mode);
    }
    body
}

fn parse_forked_session(value: &Value) -> Result<AgentSessionSummary, AgentError> {
    let id = value["id"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.starts_with("ses"))
        .ok_or_else(|| {
            AgentError::Protocol("fork response did not contain a session id".to_owned())
        })?;
    Ok(AgentSessionSummary {
        id: id.to_owned(),
        title: value["title"]
            .as_str()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or("分叉会话")
            .to_owned(),
        agent: value["agent"].as_str().unwrap_or_default().to_owned(),
        updated_at: value["time"]["updated"].as_u64().unwrap_or_default(),
        goal: parse_session_goal(value),
    })
}

fn utf16_offset(text: &str, byte_offset: usize) -> usize {
    text[..byte_offset.min(text.len())].encode_utf16().count()
}

fn data_list(value: &Value) -> Result<&[Value], AgentError> {
    value
        .as_array()
        .or_else(|| value["data"].as_array())
        .map(Vec::as_slice)
        .ok_or_else(|| AgentError::Protocol("catalog response did not contain an array".to_owned()))
}

fn string_map(values: &[(String, String)]) -> Value {
    let mut map = serde_json::Map::new();
    for (key, value) in values {
        map.insert(key.clone(), json!(value));
    }
    Value::Object(map)
}

fn parse_success_bool(value: &Value, operation: &str) -> Result<bool, AgentError> {
    value
        .as_bool()
        .or_else(|| value["success"].as_bool())
        .ok_or_else(|| AgentError::Protocol(format!("{operation} response was not a boolean")))
}

fn parse_provider_auth(
    methods: &Value,
    credentials: &Value,
) -> Result<Vec<AgentProviderAuth>, AgentError> {
    let catalog = methods.as_object().ok_or_else(|| {
        AgentError::Protocol("provider auth response did not contain an object".to_owned())
    })?;
    let mut credential_kinds = std::collections::HashMap::new();
    for item in credentials.as_array().into_iter().flatten() {
        let Some(provider_id) = item["providerID"]
            .as_str()
            .map(str::trim)
            .filter(|provider_id| !provider_id.is_empty())
        else {
            continue;
        };
        let kind = match item["type"].as_str() {
            Some("oauth") => Some(AgentAuthKind::OAuth),
            Some("api") => Some(AgentAuthKind::Api),
            _ => None,
        };
        if let Some(kind) = kind {
            credential_kinds.insert(provider_id.to_owned(), kind);
        }
    }
    let mut providers = Vec::new();
    for (provider_id, raw_methods) in catalog {
        let mut parsed_methods = Vec::new();
        for (index, raw) in raw_methods.as_array().into_iter().flatten().enumerate() {
            let kind = match raw["type"].as_str() {
                Some("oauth") => AgentAuthKind::OAuth,
                Some("api") => AgentAuthKind::Api,
                _ => continue,
            };
            let label = raw["label"]
                .as_str()
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| kind.label())
                .to_owned();
            let prompts = raw["prompts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(parse_auth_prompt)
                .collect();
            parsed_methods.push(AgentAuthMethod {
                index,
                kind,
                label,
                prompts,
            });
        }
        let provider_id = provider_id.trim();
        if provider_id.is_empty() {
            continue;
        }
        providers.push(AgentProviderAuth {
            provider_id: provider_id.to_owned(),
            methods: parsed_methods,
            credential: credential_kinds.remove(provider_id),
        });
    }
    for (provider_id, credential) in credential_kinds {
        providers.push(AgentProviderAuth {
            provider_id,
            methods: Vec::new(),
            credential: Some(credential),
        });
    }
    providers.sort_by(|left, right| left.provider_id.cmp(&right.provider_id));
    Ok(providers)
}

fn parse_auth_prompt(raw: &Value) -> Option<AgentAuthPrompt> {
    let kind = match raw["type"].as_str()? {
        "text" => AgentAuthPromptKind::Text,
        "select" => AgentAuthPromptKind::Select,
        _ => return None,
    };
    let key = raw["key"].as_str()?.trim();
    let message = raw["message"].as_str()?.trim();
    if key.is_empty() || message.is_empty() {
        return None;
    }
    let options = raw["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let value = option["value"].as_str()?.trim();
            let label = option["label"].as_str()?.trim();
            if value.is_empty() || label.is_empty() {
                return None;
            }
            Some(AgentAuthPromptOption {
                label: label.to_owned(),
                value: value.to_owned(),
                hint: option["hint"]
                    .as_str()
                    .map(str::trim)
                    .filter(|hint| !hint.is_empty())
                    .map(ToOwned::to_owned),
            })
        })
        .collect::<Vec<_>>();
    if kind == AgentAuthPromptKind::Select && options.is_empty() {
        return None;
    }
    let when = (|| {
        let when = raw["when"].as_object()?;
        let key = when.get("key")?.as_str()?.trim();
        let op = when.get("op")?.as_str()?;
        let value = when.get("value")?.as_str()?;
        if key.is_empty() || !matches!(op, "eq" | "neq") {
            return None;
        }
        Some(AgentAuthPromptCondition {
            key: key.to_owned(),
            equals: op == "eq",
            value: value.to_owned(),
        })
    })();
    Some(AgentAuthPrompt {
        kind,
        key: key.to_owned(),
        message: message.to_owned(),
        placeholder: raw["placeholder"]
            .as_str()
            .map(str::trim)
            .filter(|placeholder| !placeholder.is_empty())
            .map(ToOwned::to_owned),
        options,
        when,
    })
}

fn parse_auth_authorization(value: &Value) -> Result<AgentAuthAuthorization, AgentError> {
    let method = match value["method"].as_str() {
        Some("auto") => AgentOAuthMethod::Auto,
        Some("code") => AgentOAuthMethod::Code,
        _ => {
            return Err(AgentError::Protocol(
                "OAuth authorization response contained an unknown method".to_owned(),
            ));
        }
    };
    let raw_url = value["url"].as_str().map(str::trim).unwrap_or_default();
    let url = if raw_url.starts_with("http://") || raw_url.starts_with("https://") {
        raw_url.to_owned()
    } else if method == AgentOAuthMethod::Auto && raw_url.is_empty() {
        String::new()
    } else {
        return Err(AgentError::Protocol(
            "OAuth authorization response omitted a valid URL".to_owned(),
        ));
    };
    Ok(AgentAuthAuthorization {
        url,
        method,
        instructions: value["instructions"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    })
}

fn parse_skills(value: &Value) -> Result<Vec<AgentSkill>, AgentError> {
    let mut skills = Vec::new();
    for item in data_list(value)? {
        let Some(name) = item["name"]
            .as_str()
            .or_else(|| item["id"].as_str())
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let skill = AgentSkill {
            name: name.to_owned(),
            description: item["description"].as_str().unwrap_or_default().to_owned(),
            location: item["location"].as_str().unwrap_or_default().to_owned(),
            content: item["content"].as_str().unwrap_or_default().to_owned(),
        };
        if !skills
            .iter()
            .any(|existing: &AgentSkill| existing.name == skill.name)
        {
            skills.push(skill);
        }
    }
    Ok(skills)
}

fn clip_mcp_error(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_MCP_ERROR_CHARS {
        return collapsed;
    }
    let mut clipped = collapsed
        .chars()
        .take(MAX_MCP_ERROR_CHARS.saturating_sub(1))
        .collect::<String>();
    clipped.push('…');
    clipped
}

fn parse_mcp_servers(value: &Value) -> Result<Vec<AgentMcpServer>, AgentError> {
    let map = value
        .as_object()
        .ok_or_else(|| AgentError::Protocol("MCP 状态响应不是对象".to_owned()))?;
    let mut servers = Vec::with_capacity(map.len());
    for (name, entry) in map {
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        let raw_status = entry["status"].as_str().unwrap_or_default();
        let raw_error = entry["error"]
            .as_str()
            .or_else(|| entry["message"].as_str())
            .unwrap_or_default();
        let status = match raw_status {
            "connected" => AgentMcpStatus::Connected,
            "disabled" => AgentMcpStatus::Disabled,
            "failed" => AgentMcpStatus::Failed {
                error: clip_mcp_error(raw_error),
            },
            "needs_auth" => AgentMcpStatus::NeedsAuth,
            "needs_client_registration" => AgentMcpStatus::NeedsClientRegistration {
                error: clip_mcp_error(raw_error),
            },
            _ => AgentMcpStatus::Pending,
        };
        servers.push(AgentMcpServer {
            name: name.to_owned(),
            status,
        });
    }
    servers.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
            .then_with(|| left.name.cmp(&right.name))
    });
    Ok(servers)
}

fn parse_agents(value: &Value) -> Result<(Vec<AgentMode>, Vec<AgentSubagent>), AgentError> {
    let mut modes = Vec::new();
    let mut subagents = Vec::new();
    for item in data_list(value)? {
        if item["hidden"].as_bool().unwrap_or(false) {
            continue;
        }
        let Some(name) = item["id"]
            .as_str()
            .or_else(|| item["name"].as_str())
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let description = item["description"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        if item["mode"].as_str() == Some("primary") {
            if !modes
                .iter()
                .any(|existing: &AgentMode| existing.name == name)
            {
                modes.push(AgentMode {
                    name: name.to_owned(),
                    description,
                });
            }
        } else {
            let agent = AgentSubagent {
                name: name.to_owned(),
                description,
            };
            if !subagents
                .iter()
                .any(|existing: &AgentSubagent| existing.name == agent.name)
            {
                subagents.push(agent);
            }
        }
    }
    Ok((modes, subagents))
}

fn parse_commands(value: &Value) -> Result<Vec<AgentCommandInfo>, AgentError> {
    let mut commands = Vec::new();
    for item in data_list(value)? {
        let Some(name) = item["name"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        if commands
            .iter()
            .any(|existing: &AgentCommandInfo| existing.name == name)
        {
            continue;
        }
        let description = item["description"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(MAX_COMMAND_DESCRIPTION_CHARS)
            .collect::<String>();
        let source = item["source"]
            .as_str()
            .unwrap_or("command")
            .trim()
            .to_owned();
        let agent = item["agent"]
            .as_str()
            .map(str::trim)
            .filter(|agent| !agent.is_empty())
            .map(ToOwned::to_owned);
        let model = item["model"]
            .as_str()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                let provider = item["model"]["providerID"].as_str()?;
                let model = item["model"]["modelID"].as_str()?;
                Some(format!("{provider}/{model}"))
            });
        let mut hints = Vec::new();
        for hint in item["hints"].as_array().into_iter().flatten() {
            let Some(hint) = hint.as_str().map(str::trim).filter(|hint| !hint.is_empty()) else {
                continue;
            };
            let hint = hint
                .chars()
                .take(MAX_COMMAND_HINT_CHARS)
                .collect::<String>();
            if !hints.contains(&hint) {
                hints.push(hint);
            }
            if hints.len() >= MAX_COMMAND_HINTS {
                break;
            }
        }
        commands.push(AgentCommandInfo {
            name: name.to_owned(),
            description,
            source,
            agent,
            model,
            subtask: item["subtask"].as_bool().unwrap_or(false),
            goal_loop: item["loop"].as_bool().unwrap_or(false),
            hints,
        });
        if commands.len() >= MAX_COMMANDS {
            break;
        }
    }
    Ok(commands)
}

fn parse_command_outcome(value: &Value, request_message_id: Option<&str>) -> CommandOutcome {
    let message_id = value["info"]["id"]
        .as_str()
        .map(str::trim)
        .filter(|id| id.starts_with("msg"))
        .map(ToOwned::to_owned)
        .or_else(|| {
            request_message_id
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(ToOwned::to_owned)
        });
    let text = value["parts"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter(|part| part["type"] == "text" && !crate::events::is_hidden_part(part))
                .filter_map(|part| part["text"].as_str())
                .filter(|text| !text.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .filter(|text| !text.trim().is_empty())
        .map(|text| text.chars().take(MAX_COMMAND_RESULT_CHARS).collect());
    CommandOutcome { message_id, text }
}

fn parse_sessions(value: &Value) -> Result<Vec<AgentSessionSummary>, AgentError> {
    let mut sessions = Vec::new();
    for item in data_list(value)? {
        if item["parentID"].as_str().is_some()
            || item["parent_id"].as_str().is_some()
            || parse_session_archived_at(item).is_some()
        {
            continue;
        }
        let agent = item["agent"].as_str().unwrap_or_default().trim();
        if is_internal_session_agent(agent) {
            continue;
        }
        let Some(id) = item["id"]
            .as_str()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        let title = item["title"]
            .as_str()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .unwrap_or(id);
        let updated_at = item["time"]["updated"].as_u64().unwrap_or_default();
        sessions.push(AgentSessionSummary {
            id: id.to_owned(),
            title: title.to_owned(),
            agent: agent.to_owned(),
            updated_at,
            goal: parse_session_goal(item),
        });
    }
    sessions.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| left.id.cmp(&right.id))
    });
    sessions.truncate(40);
    Ok(sessions)
}

fn is_internal_session_agent(agent: &str) -> bool {
    matches!(
        agent.to_ascii_lowercase().as_str(),
        "memory" | "compaction" | "title" | "summary"
    )
}

fn parse_session_archived_at(value: &Value) -> Option<u64> {
    value["time"]["archived"]
        .as_u64()
        .filter(|timestamp| *timestamp > 0)
}

pub(crate) fn parse_session_revert_message_id(value: &Value) -> Option<String> {
    value["revert"]["messageID"]
        .as_str()
        .map(str::trim)
        .filter(|message_id| message_id.starts_with("msg"))
        .map(ToOwned::to_owned)
}

pub(crate) fn parse_session_goal(value: &Value) -> Option<AgentGoal> {
    parse_goal_object(&value["metadata"]["deveco_goal"])
}

pub(crate) fn parse_goal_object(goal: &Value) -> Option<AgentGoal> {
    if !goal.is_object() {
        return None;
    }
    let status = match goal["status"].as_str()? {
        "active" => AgentGoalStatus::Active,
        "paused" => AgentGoalStatus::Paused,
        "complete" => AgentGoalStatus::Complete,
        _ => return None,
    };
    let objective = goal["objective"].as_str()?;
    AgentGoal {
        objective: objective.to_owned(),
        status,
        reason: goal["reason"].as_str().map(ToOwned::to_owned),
        command: goal["command"].as_str().map(ToOwned::to_owned),
        created_at: goal["createdAt"].as_u64().unwrap_or_default(),
        updated_at: goal["updatedAt"].as_u64().unwrap_or_default(),
    }
    .normalized()
}

fn parse_models(value: &Value) -> Result<Vec<AgentModel>, AgentError> {
    let providers = value["providers"]
        .as_array()
        .ok_or_else(|| AgentError::Protocol("config/providers omitted providers".to_owned()))?;
    let defaults = &value["default"];
    let mut models = Vec::new();
    for provider in providers {
        let provider_id = provider["id"].as_str().unwrap_or_default();
        let provider_name = provider["name"].as_str().unwrap_or(provider_id);
        let provider_source = provider["source"].as_str().unwrap_or_default();
        let Some(provider_models) = provider["models"].as_object() else {
            continue;
        };
        let preferred = defaults[provider_id].as_str();
        for (key, model) in provider_models {
            if model["status"]
                .as_str()
                .is_some_and(|status| status != "active")
            {
                continue;
            }
            let tool_call = model["capabilities"]["toolcall"].as_bool().unwrap_or(true);
            if !tool_call {
                continue;
            }
            let custom = model["custom"].as_bool().unwrap_or(false);
            let model_id = model["id"].as_str().unwrap_or(key);
            let model_name = model["name"].as_str().unwrap_or(model_id);
            let context_limit = model["limit"]["context"]
                .as_u64()
                .filter(|limit| *limit > 0);
            let variants = parse_model_variants(model);
            models.push(AgentModel {
                provider_id: provider_id.to_owned(),
                provider_name: provider_name.to_owned(),
                provider_source: provider_source.to_owned(),
                model_id: model_id.to_owned(),
                model_name: model_name.to_owned(),
                tool_call,
                preferred: preferred == Some(model_id),
                custom,
                context_limit,
                variants,
            });
        }
    }
    models.sort_by(|left, right| {
        provider_priority(left)
            .cmp(&provider_priority(right))
            .then_with(|| left.provider_name.cmp(&right.provider_name))
            .then_with(|| right.preferred.cmp(&left.preferred))
            .then_with(|| left.model_name.cmp(&right.model_name))
    });
    Ok(models)
}

fn parse_model_variants(model: &Value) -> Vec<String> {
    let Some(variants) = model["variants"].as_object() else {
        return Vec::new();
    };
    let mut variants = variants
        .keys()
        .map(|variant| variant.trim())
        .filter(|variant| !variant.is_empty() && *variant != "default")
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    variants.sort_by(|left, right| {
        model_variant_rank(left)
            .cmp(&model_variant_rank(right))
            .then_with(|| left.cmp(right))
    });
    variants.dedup();
    variants
}

fn model_variant_rank(variant: &str) -> u8 {
    match variant.to_ascii_lowercase().as_str() {
        "minimal" => 0,
        "low" => 1,
        "medium" => 2,
        "high" => 3,
        "xhigh" => 4,
        "max" => 5,
        _ => 6,
    }
}

fn provider_priority(model: &AgentModel) -> u8 {
    if model.is_official() {
        0
    } else if model.provider_source == "config" {
        1
    } else {
        2
    }
}

fn parse_agreement(value: &Value) -> Result<ProductAgreement, AgentError> {
    let text = |key: &str| {
        value[key]
            .as_str()
            .map(ToOwned::to_owned)
            .ok_or_else(|| AgentError::Protocol(format!("product agreement omitted {key}")))
    };
    Ok(ProductAgreement {
        version: text("version")?,
        terms_url: text("termsUrl")?,
        privacy_url: text("privacyUrl")?,
        accepted: value["accepted"]
            .as_bool()
            .ok_or_else(|| AgentError::Protocol("product agreement omitted accepted".to_owned()))?,
        upload_state: value["upload"]["state"]
            .as_str()
            .unwrap_or("unknown")
            .to_owned(),
        upload_error: value["upload"]["error"].as_str().map(ToOwned::to_owned),
    })
}

fn percent_encode(input: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut output = String::with_capacity(input.len());
    for &byte in input {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            output.push(byte as char);
        } else {
            output.push('%');
            output.push(HEX[(byte >> 4) as usize] as char);
            output.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentPromptFile;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn encodes_workspace_directory_as_query_value() {
        assert_eq!(
            percent_encode(b"/Users/demo/My Workspace"),
            "%2FUsers%2Fdemo%2FMy%20Workspace"
        );
    }

    #[test]
    fn builds_session_scoped_event_path() {
        let client = DevEcoClient::new(4096, "user", "pass", PathBuf::from("/tmp/demo"));
        assert_eq!(
            client.path("/session/ses_123/prompt_async"),
            "/session/ses_123/prompt_async?directory=%2Ftmp%2Fdemo"
        );
    }

    #[test]
    fn command_outcome_drops_hidden_text_parts() {
        let outcome = parse_command_outcome(
            &json!({
                "info": {"id": "msg_cmd"},
                "parts": [
                    {"type": "text", "text": "可见结果"},
                    {"type": "text", "text": "合成提示", "synthetic": true},
                    {"type": "text", "text": "忽略内容", "ignored": true}
                ]
            }),
            None,
        );
        assert_eq!(outcome.message_id.as_deref(), Some("msg_cmd"));
        assert_eq!(outcome.text.as_deref(), Some("可见结果"));
    }

    #[test]
    fn builds_agent_mention_parts_with_utf16_source_offsets() {
        let mut prompt = AgentPrompt::new("检查 @explore 后回答").mention(
            "explore",
            "@explore",
            "检查 ".len(),
            "检查 @explore".len(),
        );
        prompt.message_id = Some("msg_test".to_owned());
        let body = prompt_body(&prompt, None, None, Some("plan"));
        assert_eq!(body["messageID"], "msg_test");
        assert_eq!(body["agent"], "plan");
        assert_eq!(
            body["parts"][0],
            json!({"type": "text", "text": prompt.text})
        );
        assert_eq!(
            body["parts"][1],
            json!({
                "type": "agent",
                "name": "explore",
                "source": {"value": "@explore", "start": 3, "end": 11}
            })
        );
    }

    #[test]
    fn ignores_invalid_agent_mention_ranges() {
        let prompt = AgentPrompt::new("hello @explore")
            .mention("explore", "@missing", 6, 8)
            .mention("explore", "@explore", 6, 999);
        let body = prompt_body(&prompt, None, None, None);
        assert_eq!(body["parts"].as_array().unwrap().len(), 1);
        assert!(body.get("agent").is_none());
        let body = prompt_body(&prompt, None, None, Some("  "));
        assert!(body.get("agent").is_none());
    }

    #[test]
    fn appends_image_file_parts_after_text_and_mentions() {
        let mut prompt = AgentPrompt::new("看看这张截图 @explore").mention(
            "explore",
            "@explore",
            "看看这张截图 ".len(),
            "看看这张截图 @explore".len(),
        );
        prompt.files.push(AgentPromptFile::from_bytes(
            "image/png",
            "shot.png",
            &[0x89, b'P', b'N', b'G'],
        ));
        prompt.files.push(AgentPromptFile {
            mime: " ".to_owned(),
            filename: "ignored.png".to_owned(),
            url: "data:image/png;base64,AA==".to_owned(),
        });
        let body = prompt_body(&prompt, None, None, None);
        let parts = body["parts"].as_array().unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0]["type"], "text");
        assert_eq!(parts[1]["type"], "agent");
        assert_eq!(
            parts[2],
            json!({
                "type": "file",
                "url": "data:image/png;base64,iVBORw==",
                "mime": "image/png",
                "filename": "shot.png",
            })
        );
    }

    #[test]
    fn parses_skills_from_v1_and_data_wrapped_catalogs() {
        let skills = parse_skills(&json!([
            {
                "name": "demo",
                "description": "演示技能",
                "location": "/tmp/demo/SKILL.md",
                "content": "# Instructions\n"
            },
            {"name": "demo", "description": "重复项"},
            {"description": "缺少名称"}
        ]))
        .unwrap();
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "demo");
        assert_eq!(skills[0].content, "# Instructions\n");

        let wrapped = json!({"data": [{"id": "wrapped", "name": "Wrapped"}]});
        assert_eq!(parse_skills(&wrapped).unwrap()[0].name, "Wrapped");
    }

    #[test]
    fn parses_visible_primary_modes_and_subagents() {
        let (modes, agents) = parse_agents(&json!([
            {
                "name": "build",
                "mode": "primary",
                "hidden": false,
                "description": "Default"
            },
            {"name": "compaction", "mode": "primary", "hidden": true},
            {"name": "hidden", "mode": "subagent", "hidden": true},
            {"name": "explore", "mode": "subagent", "description": "Explore code"},
            {"id": "general", "mode": "all", "description": "General work"},
            {"name": "plan", "mode": "primary", "description": " Plan mode "}
        ]))
        .unwrap();
        assert_eq!(
            modes,
            vec![
                AgentMode {
                    name: "build".to_owned(),
                    description: "Default".to_owned(),
                },
                AgentMode {
                    name: "plan".to_owned(),
                    description: "Plan mode".to_owned(),
                },
            ]
        );
        assert_eq!(
            agents,
            vec![
                AgentSubagent {
                    name: "explore".to_owned(),
                    description: "Explore code".to_owned(),
                },
                AgentSubagent {
                    name: "general".to_owned(),
                    description: "General work".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn parses_root_sessions_newest_first_and_skips_children() {
        let sessions = parse_sessions(&json!([
            {
                "id": "ses_old",
                "title": "Old",
                "agent": "build",
                "time": {"updated": 10, "archived": null}
            },
            {
                "id": "ses_new",
                "title": "New",
                "agent": "plan",
                "time": {"updated": 20}
            },
            {
                "id": "ses_child",
                "parentID": "ses_new",
                "title": "Child",
                "time": {"updated": 99}
            },
            {
                "id": "ses_archived",
                "title": "Archived",
                "time": {"updated": 100, "archived": 101}
            },
            {
                "id": "ses_restored",
                "title": "Restored",
                "agent": "build",
                "time": {"updated": 5, "archived": 0}
            }
        ]))
        .unwrap();
        assert_eq!(
            sessions
                .iter()
                .map(|session| session.id.as_str())
                .collect::<Vec<_>>(),
            vec!["ses_new", "ses_old", "ses_restored"]
        );
    }

    #[test]
    fn skips_hidden_internal_agent_sessions_in_the_server_list() {
        let sessions = parse_sessions(&json!([
            {
                "id": "ses_build",
                "title": "Fix the footer",
                "agent": " build ",
                "time": {"updated": 40}
            },
            {
                "id": "ses_memory",
                "title": "💭 记忆整合 — 新会话 (@dream subagent)",
                "agent": "memory",
                "time": {"updated": 30}
            },
            {
                "id": "ses_compaction",
                "title": "Compaction",
                "agent": "compaction",
                "time": {"updated": 25}
            },
            {
                "id": "ses_title",
                "title": "Title",
                "agent": " Title ",
                "time": {"updated": 22}
            },
            {
                "id": "ses_summary",
                "title": "Summary",
                "agent": "SUMMARY",
                "time": {"updated": 21}
            },
            {
                "id": "ses_default_agent",
                "title": "Legacy session",
                "time": {"updated": 10}
            }
        ]))
        .unwrap();
        assert_eq!(
            sessions
                .iter()
                .map(|session| session.id.as_str())
                .collect::<Vec<_>>(),
            vec!["ses_build", "ses_default_agent"]
        );
        assert_eq!(sessions[0].agent, "build");
        assert_eq!(sessions[1].agent, "");
    }

    #[test]
    fn parses_deveco_goal_metadata_on_sessions() {
        let sessions = parse_sessions(&json!([
            {
                "id": "ses_goal",
                "title": "Goal session",
                "agent": "build",
                "time": {"updated": 30},
                "metadata": {
                    "deveco_goal": {
                        "objective": "  修好设置页溢出  ",
                        "status": "paused",
                        "createdAt": 1700000000000_u64,
                        "updatedAt": 1700000005000_u64,
                        "sourceMessageID": "msg_1",
                        "reason": "stalled",
                        "agent": "build",
                        "command": "loop"
                    }
                }
            },
            {
                "id": "ses_plain",
                "title": "Plain",
                "agent": "build",
                "time": {"updated": 20},
                "metadata": {"other": true}
            },
            {
                "id": "ses_broken",
                "title": "Broken",
                "agent": "build",
                "time": {"updated": 10},
                "metadata": {"deveco_goal": {"objective": "x", "status": "unknown"}}
            },
            {
                "id": "ses_blank",
                "title": "Blank",
                "agent": "build",
                "time": {"updated": 5},
                "metadata": {"deveco_goal": {"objective": "   ", "status": "active"}}
            }
        ]))
        .unwrap();
        let goal = sessions
            .iter()
            .find(|session| session.id == "ses_goal")
            .unwrap()
            .goal
            .as_ref()
            .unwrap();
        assert_eq!(goal.objective, "修好设置页溢出");
        assert_eq!(goal.status, AgentGoalStatus::Paused);
        assert_eq!(goal.reason.as_deref(), Some("stalled"));
        assert_eq!(goal.command.as_deref(), Some("loop"));
        assert_eq!(goal.created_at, 1700000000000);
        assert_eq!(goal.updated_at, 1700000005000);
        assert!(
            sessions
                .iter()
                .find(|session| session.id == "ses_plain")
                .unwrap()
                .goal
                .is_none()
        );
        assert!(
            sessions
                .iter()
                .find(|session| session.id == "ses_broken")
                .unwrap()
                .goal
                .is_none()
        );
        assert!(
            sessions
                .iter()
                .find(|session| session.id == "ses_blank")
                .unwrap()
                .goal
                .is_none()
        );
    }

    #[test]
    fn sends_goal_commands_and_parses_the_updated_goal() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8_lossy(&request);
            let length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap_or(0);
            let mut body = vec![0_u8; length];
            if length > 0 {
                stream.read_exact(&mut body).unwrap();
            }
            assert!(
                headers.starts_with(
                    "POST /session/ses_source/goal?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n"
                )
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"action": "resume"})
            );
            let response = json!({
                "goal": {
                    "objective": "修好设置页溢出",
                    "status": "active",
                    "createdAt": 1,
                    "updatedAt": 2,
                    "sourceMessageID": null,
                    "reason": null,
                    "agent": "build"
                },
                "replaced": false
            })
            .to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )
            .unwrap();
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        let goal = client
            .goal_command("ses_source", AgentGoalAction::Resume)
            .unwrap()
            .unwrap();
        assert_eq!(goal.status, AgentGoalStatus::Active);
        assert_eq!(goal.objective, "修好设置页溢出");
        server.join().unwrap();
    }

    #[test]
    fn selects_tool_capable_configured_models() {
        let value = json!({
            "providers": [{
                "id": "demo",
                "name": "Demo",
                "models": {
                    "good": {
                        "id": "good",
                        "name": "Good Model",
                        "status": "active",
                        "limit": {"context": 200000, "output": 8192},
                        "capabilities": {"toolcall": true},
                        "variants": {
                            "high": {},
                            "low": {},
                            "default": {},
                            "xhigh": {}
                        }
                    },
                    "chat-only": {
                        "id": "chat-only",
                        "name": "Chat Only",
                        "capabilities": {"toolcall": false}
                    }
                }
            }],
            "default": {"demo": "good"}
        });
        let models = parse_models(&value).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].model_id, "good");
        assert_eq!(models[0].provider_source, "");
        assert!(models[0].preferred);
        assert_eq!(models[0].context_limit, Some(200000));
        assert_eq!(models[0].variants, vec!["low", "high", "xhigh"]);
    }

    #[test]
    fn includes_reasoning_variant_in_prompt_body() {
        let body = prompt_body(
            &AgentPrompt::new("分析这个模块"),
            None,
            Some("xhigh"),
            Some("plan"),
        );
        assert_eq!(body["variant"], "xhigh");
        assert_eq!(body["agent"], "plan");
        let body = prompt_body(&AgentPrompt::new("继续"), None, Some("  "), None);
        assert!(body.get("variant").is_none());
    }

    #[test]
    fn prefers_official_deveco_models_and_keeps_provider_source() {
        let value = json!({
            "providers": [{
                "id": "alibaba-cn",
                "name": "Alibaba (China)",
                "source": "api",
                "models": {
                    "qwen": {
                        "id": "qwen",
                        "name": "Qwen",
                        "capabilities": {"toolcall": true}
                    }
                }
            }, {
                "id": "deveco",
                "name": "DevEco Code",
                "source": "config",
                "models": {
                    "deepseek": {
                        "id": "deepseek",
                        "name": "DeepSeek",
                        "capabilities": {"toolcall": true}
                    },
                    "glm": {
                        "id": "glm",
                        "name": "GLM",
                        "capabilities": {"toolcall": true}
                    }
                }
            }],
            "default": {"alibaba-cn": "qwen", "deveco": "glm"}
        });
        let models = parse_models(&value).unwrap();
        assert_eq!(models[0].provider_id, "deveco");
        assert_eq!(models[0].model_id, "glm");
        assert!(models[0].preferred);
        assert_eq!(models[0].provider_source, "config");
        assert_eq!(models[2].provider_id, "alibaba-cn");
        assert_eq!(
            AgentModel::preferred_initial(&models).map(|model| model.model_id),
            Some("glm".to_owned())
        );
    }

    #[test]
    fn parses_provider_auth_methods_conditions_and_saved_credentials() {
        let methods = json!({
            "github-copilot": [{
                "type": "oauth",
                "label": "Login with GitHub Copilot",
                "prompts": [{
                    "type": "select",
                    "key": "deploymentType",
                    "message": "Select GitHub deployment type",
                    "options": [
                        {"label": "GitHub.com", "value": "github.com", "hint": "Public"},
                        {"label": "GitHub Enterprise", "value": "enterprise"}
                    ]
                }, {
                    "type": "text",
                    "key": "enterpriseUrl",
                    "message": "Enterprise URL",
                    "when": {"key": "deploymentType", "op": "eq", "value": "enterprise"}
                }]
            }],
            "openai": [
                {"type": "oauth", "label": "Browser"},
                {"type": "api", "label": "Manually enter API Key"}
            ]
        });
        let credentials = json!([
            {"providerID": "deveco", "type": "oauth", "removable": true},
            {"providerID": "alibaba-cn", "type": "api", "removable": true}
        ]);
        let providers = parse_provider_auth(&methods, &credentials).unwrap();
        assert_eq!(
            providers
                .iter()
                .map(|provider| provider.provider_id.as_str())
                .collect::<Vec<_>>(),
            vec!["alibaba-cn", "deveco", "github-copilot", "openai"]
        );
        assert_eq!(providers[0].credential, Some(AgentAuthKind::Api));
        assert!(providers[0].methods.is_empty());
        assert_eq!(providers[1].credential, Some(AgentAuthKind::OAuth));
        let copilot = &providers[2].methods[0];
        assert_eq!(copilot.index, 0);
        assert_eq!(copilot.kind, AgentAuthKind::OAuth);
        assert_eq!(copilot.prompts.len(), 2);
        assert!(copilot.prompts[0].is_active(&std::collections::HashMap::new()));
        let mut values = std::collections::HashMap::new();
        values.insert("deploymentType".to_owned(), "github.com".to_owned());
        assert!(!copilot.prompts[1].is_active(&values));
        values.insert("deploymentType".to_owned(), "enterprise".to_owned());
        assert!(copilot.prompts[1].is_active(&values));
        let openai = &providers[3];
        assert_eq!(openai.methods.len(), 2);
        assert_eq!(openai.methods[1].index, 1);
        assert_eq!(openai.methods[1].kind, AgentAuthKind::Api);
    }

    #[test]
    fn saves_api_key_as_a_put_body_with_metadata() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8_lossy(&request).into_owned();
            assert!(headers.starts_with("PUT /auth/alibaba-cn HTTP/1.1\r\n"));
            assert!(!headers.contains("secret-api-key"));
            let length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap();
            let mut body = vec![0_u8; length];
            stream.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["type"], "api");
            assert_eq!(body["key"], "secret-api-key");
            assert_eq!(body["metadata"]["region"], "cn");
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntrue",
                )
                .unwrap();
        });
        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        let saved = client
            .save_provider_api_key(
                "alibaba-cn",
                "secret-api-key",
                &[("region".to_owned(), "cn".to_owned())],
            )
            .unwrap();
        assert!(saved);
        server.join().unwrap();
    }

    #[test]
    fn saves_and_removes_custom_models_over_http() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8_lossy(&request).into_owned();
            assert!(headers.starts_with("PUT /provider-config/my-gateway HTTP/1.1\r\n"));
            let length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap();
            let mut body = vec![0_u8; length];
            stream.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["name"], "My Gateway");
            assert_eq!(body["base_url"], "https://gateway.example/v1");
            assert_eq!(body["api_key"], "sk-custom");
            assert_eq!(body["model_id"], "gateway-model");
            assert_eq!(body["model_name"], "Gateway Model");
            assert_eq!(body["context_limit"], 128000);
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntrue",
                )
                .unwrap();

            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8_lossy(&request).into_owned();
            assert!(headers.starts_with(
                "DELETE /provider-config/my-gateway/model/gateway-model HTTP/1.1\r\n"
            ));
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntrue",
                )
                .unwrap();
        });
        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        let saved = client
            .add_custom_model(&AgentCustomModelRequest {
                provider_id: "my-gateway".to_owned(),
                provider_name: Some("My Gateway".to_owned()),
                base_url: Some("https://gateway.example/v1".to_owned()),
                api_key: Some("sk-custom".to_owned()),
                model_id: "gateway-model".to_owned(),
                model_name: Some("Gateway Model".to_owned()),
                context_limit: Some(128_000),
            })
            .unwrap();
        assert!(saved);
        let removed = client
            .remove_custom_model("my-gateway", "gateway-model")
            .unwrap();
        assert!(removed);
        server.join().unwrap();
    }

    #[test]
    fn starts_provider_oauth_with_method_and_inputs() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8_lossy(&request).into_owned();
            assert!(
                headers.starts_with("POST /provider/github-copilot/oauth/authorize HTTP/1.1\r\n")
            );
            let length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap();
            let mut body = vec![0_u8; length];
            stream.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["method"], 1);
            assert_eq!(body["inputs"]["deploymentType"], "enterprise");
            let response = json!({
                "url": "https://example.test/oauth/authorize",
                "method": "code",
                "instructions": "Sign in and paste the code"
            });
            let payload = response.to_string();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            );
            stream.write_all(reply.as_bytes()).unwrap();
        });
        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        let authorization = client
            .start_provider_oauth(
                "github-copilot",
                1,
                &[("deploymentType".to_owned(), "enterprise".to_owned())],
            )
            .unwrap();
        assert_eq!(authorization.url, "https://example.test/oauth/authorize");
        assert_eq!(authorization.method, AgentOAuthMethod::Code);
        assert_eq!(authorization.instructions, "Sign in and paste the code");
        server.join().unwrap();
    }

    #[test]
    fn parses_browser_managed_auto_oauth_without_a_url() {
        let authorization = parse_auth_authorization(&json!({
            "url": "",
            "method": "auto",
            "instructions": "Opening browser for login..."
        }))
        .unwrap();
        assert_eq!(authorization.url, "");
        assert_eq!(authorization.method, AgentOAuthMethod::Auto);
        assert_eq!(authorization.instructions, "Opening browser for login...");
        assert!(
            parse_auth_authorization(&json!({
                "url": "",
                "method": "code",
                "instructions": ""
            }))
            .is_err()
        );
        assert!(
            parse_auth_authorization(&json!({
                "url": "file:///tmp/oauth",
                "method": "auto",
                "instructions": ""
            }))
            .is_err()
        );
    }

    #[test]
    fn completes_provider_oauth_with_optional_code() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for expected_code in [Some("auth-code-123"), None] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0_u8; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let headers = String::from_utf8_lossy(&request).into_owned();
                assert!(headers.starts_with("POST /provider/openai/oauth/callback HTTP/1.1\r\n"));
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("Content-Length: ")
                            .and_then(|value| value.parse::<usize>().ok())
                    })
                    .unwrap();
                let mut body = vec![0_u8; length];
                stream.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(body["method"], 0);
                assert_eq!(body["code"].as_str(), expected_code);
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntrue",
                    )
                    .unwrap();
            }
        });
        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        assert!(
            client
                .complete_provider_oauth("openai", 0, Some(" auth-code-123 "))
                .unwrap()
        );
        assert!(client.complete_provider_oauth("openai", 0, None).unwrap());
        server.join().unwrap();
    }

    #[test]
    fn cancels_provider_oauth_flow() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8_lossy(&request).into_owned();
            assert!(headers.starts_with("POST /provider/deveco/oauth/cancel HTTP/1.1\r\n"));
            let length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap();
            let mut body = vec![0_u8; length];
            stream.read_exact(&mut body).unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntrue",
                )
                .unwrap();
        });
        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        assert!(client.cancel_provider_oauth("deveco").unwrap());
        server.join().unwrap();
    }

    #[test]
    fn parses_product_agreement_without_implicit_acceptance() {
        let value = json!({
            "version": "2026-12",
            "termsUrl": "https://example.test/terms",
            "privacyUrl": "https://example.test/privacy",
            "accepted": false,
            "upload": {"state": "not_signed"}
        });
        let agreement = parse_agreement(&value).unwrap();
        assert!(!agreement.accepted);
        assert_eq!(agreement.terms_url, "https://example.test/terms");
    }

    #[test]
    fn accepts_the_exact_agreement_version_in_the_request_body() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8_lossy(&request);
            assert!(headers.starts_with("POST /global/product-agreement HTTP/1.1\r\n"));
            let length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap();
            let mut body = vec![0_u8; length];
            stream.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body, json!({ "version": "2026-12", "accepted": true }));
            let response = json!({
                "version": "2026-12",
                "termsUrl": "https://example.test/terms",
                "privacyUrl": "https://example.test/privacy",
                "accepted": true,
                "upload": { "state": "local" }
            })
            .to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )
            .unwrap();
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        let agreement = client.accept_product_agreement("2026-12").unwrap();
        assert!(agreement.accepted);
        assert_eq!(agreement.upload_state, "local");
        server.join().unwrap();
    }

    #[test]
    fn replies_to_all_questions_in_order() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8_lossy(&request);
            assert!(
                headers
                    .starts_with("POST /question/que_1/reply?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n")
            );
            let length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap();
            let mut body = vec![0_u8; length];
            stream.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body, json!({ "answers": [["手机", "平板"], ["Debug"]] }));
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntrue",
                )
                .unwrap();
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        client
            .reply_question(
                "que_1",
                &[
                    vec!["手机".to_owned(), "平板".to_owned()],
                    vec!["Debug".to_owned()],
                ],
            )
            .unwrap();
        server.join().unwrap();
    }

    #[test]
    fn forks_at_a_message_and_returns_the_new_session() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8_lossy(&request);
            assert!(
                headers.starts_with(
                    "POST /session/ses_source/fork?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n"
                )
            );
            let length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap();
            let mut body = vec![0_u8; length];
            stream.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"messageID": "msg_source"})
            );
            let response = json!({
                "id": "ses_fork",
                "title": "修复布局 (fork #1)",
                "agent": "build",
                "time": {"updated": 42}
            })
            .to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )
            .unwrap();
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        let session = client.fork_session("ses_source", "msg_source").unwrap();
        assert_eq!(session.id, "ses_fork");
        assert_eq!(session.title, "修复布局 (fork #1)");
        assert_eq!(session.agent, "build");
        assert_eq!(session.updated_at, 42);
        server.join().unwrap();
    }

    #[test]
    fn updates_session_archive_and_treats_zero_as_restored() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for (expected_archived, response_archived) in [(123_u64, 456_u64), (0, 0)] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0_u8; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let headers = String::from_utf8_lossy(&request);
                assert!(
                    headers.starts_with(
                        "PATCH /session/ses_source?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n"
                    )
                );
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("Content-Length: ")
                            .and_then(|value| value.parse::<usize>().ok())
                    })
                    .unwrap();
                let mut body = vec![0_u8; length];
                stream.read_exact(&mut body).unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({"time": {"archived": expected_archived}})
                );
                let response = json!({"time": {"archived": response_archived}}).to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                )
                .unwrap();
            }
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        assert_eq!(
            client
                .update_session_archive("ses_source", Some(123))
                .unwrap(),
            Some(456)
        );
        assert_eq!(
            client.update_session_archive("ses_source", None).unwrap(),
            None
        );
        server.join().unwrap();
    }

    #[test]
    fn patches_session_permission_rules() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let expected = json!({
            "permission": [
                {"permission": "edit", "pattern": "*", "action": "ask"},
                {"permission": "read", "pattern": "*.env", "action": "allow"}
            ]
        });
        let server = thread::spawn({
            let expected = expected.clone();
            move || {
                respond_json(
                    &listener,
                    "PATCH /session/ses_source?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n",
                    Some(&expected),
                    &json!({"id": "ses_source"}),
                );
            }
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        let rules = vec![
            AgentPermissionRule::ask("edit", "*"),
            AgentPermissionRule::allow("read", "*.env"),
        ];
        client
            .update_session_permission("ses_source", &rules)
            .unwrap();
        server.join().unwrap();
    }

    #[test]
    fn reverts_and_unreverts_a_session() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let cases = [
                (
                    "/session/ses_source/revert?directory=%2Ftmp%2Fdemo",
                    Some(json!({"messageID": "msg_second"})),
                    json!({"id": "ses_source", "revert": {"messageID": "msg_second"}}),
                ),
                (
                    "/session/ses_source/unrevert?directory=%2Ftmp%2Fdemo",
                    None,
                    json!({"id": "ses_source"}),
                ),
            ];
            for (expected_path, expected_body, response) in cases {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0_u8; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let headers = String::from_utf8_lossy(&request);
                assert!(headers.starts_with(&format!("POST {expected_path} HTTP/1.1\r\n")));
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("Content-Length: ")
                            .and_then(|value| value.parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if let Some(expected_body) = expected_body {
                    let mut body = vec![0_u8; length];
                    stream.read_exact(&mut body).unwrap();
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap(),
                        expected_body
                    );
                } else {
                    assert_eq!(length, 0);
                }
                let response = response.to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                )
                .unwrap();
            }
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        assert_eq!(
            client.revert_session("ses_source", "msg_second").unwrap(),
            Some("msg_second".to_owned())
        );
        assert_eq!(client.unrevert_session("ses_source").unwrap(), None);
        server.join().unwrap();
    }

    #[test]
    fn parses_slash_commands_with_deduplication_and_hints() {
        let commands = parse_commands(&json!([
            {
                "name": "review",
                "description": "review changes [commit|branch|pr]",
                "source": "command",
                "subtask": true,
                "hints": ["$1", "$ARGUMENTS", "$1", ""]
            },
            {
                "name": "ship",
                "description": "keep shipping until done",
                "source": "command",
                "agent": "build",
                "loop": true,
                "hints": ["$ARGUMENTS"]
            },
            {
                "name": "review",
                "description": "duplicate",
                "source": "skill"
            },
            {
                "name": "deploy",
                "description": "deploy the app",
                "source": "mcp",
                "agent": "build",
                "model": {"providerID": "deveco", "modelID": "GLM-5.3"},
                "hints": ["$ARGUMENTS"]
            },
            {"description": "missing name"}
        ]))
        .unwrap();
        assert_eq!(commands.len(), 3);
        assert_eq!(commands[0].name, "review");
        assert_eq!(commands[0].source, "command");
        assert!(commands[0].subtask);
        assert!(!commands[0].goal_loop);
        assert_eq!(commands[0].hints, vec!["$1", "$ARGUMENTS"]);
        assert_eq!(commands[1].name, "ship");
        assert!(commands[1].goal_loop);
        assert!(!commands[1].subtask);
        assert_eq!(commands[1].agent.as_deref(), Some("build"));
        assert_eq!(commands[2].name, "deploy");
        assert_eq!(commands[2].source, "mcp");
        assert_eq!(commands[2].agent.as_deref(), Some("build"));
        assert_eq!(commands[2].model.as_deref(), Some("deveco/GLM-5.3"));
        assert!(!commands[2].subtask);
    }

    #[test]
    fn lists_commands_and_submits_a_slash_command_with_model() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for index in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0_u8; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let headers = String::from_utf8_lossy(&request);
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("Content-Length: ")
                            .and_then(|value| value.parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let mut body = vec![0_u8; length];
                if length > 0 {
                    stream.read_exact(&mut body).unwrap();
                }
                let response = if index == 0 {
                    assert!(
                        headers.starts_with("GET /command?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n")
                    );
                    json!([
                        {
                            "name": "init",
                            "description": "guided setup",
                            "source": "command",
                            "hints": [],
                            "template": "ignored"
                        },
                        {
                            "name": "review",
                            "description": "review changes",
                            "source": "command",
                            "subtask": true,
                            "hints": ["$ARGUMENTS"]
                        }
                    ])
                } else {
                    assert!(headers.starts_with(
                        "POST /session/ses_source/command?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n"
                    ));
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap(),
                        json!({
                            "command": "review",
                            "arguments": "HEAD~1",
                            "messageID": "msg_cmd",
                            "model": "deveco/GLM-5.3",
                            "variant": "high"
                        })
                    );
                    json!({
                        "info": {"id": "msg_cmd", "role": "user"},
                        "parts": [{"type": "text", "text": "Review changes HEAD~1"}]
                    })
                }
                .to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                )
                .unwrap();
            }
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        let commands = client.list_commands().unwrap();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[1].hints, vec!["$ARGUMENTS"]);
        let model = AgentModel {
            provider_id: "deveco".to_owned(),
            provider_name: "DevEco".to_owned(),
            provider_source: "config".to_owned(),
            model_id: "GLM-5.3".to_owned(),
            model_name: "GLM 5.3".to_owned(),
            tool_call: true,
            preferred: true,
            custom: false,
            context_limit: None,
            variants: vec!["low".to_owned(), "high".to_owned()],
        };
        let mut request = AgentCommandRequest::new("review", "HEAD~1");
        request.message_id = Some("msg_cmd".to_owned());
        let outcome = client
            .send_command("ses_source", &request, Some(&model), Some("high"))
            .unwrap();
        assert_eq!(outcome.message_id.as_deref(), Some("msg_cmd"));
        assert_eq!(outcome.text.as_deref(), Some("Review changes HEAD~1"));
        server.join().unwrap();
    }

    #[test]
    fn summarizes_a_session_with_the_selected_model() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let headers = String::from_utf8_lossy(&request);
            let length = headers
                .lines()
                .find_map(|line| {
                    line.strip_prefix("Content-Length: ")
                        .and_then(|value| value.parse::<usize>().ok())
                })
                .unwrap_or(0);
            let mut body = vec![0_u8; length];
            if length > 0 {
                stream.read_exact(&mut body).unwrap();
            }
            assert!(headers.starts_with(
                "POST /session/ses_source/summarize?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n"
            ));
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({
                    "providerID": "deveco",
                    "modelID": "GLM-5.3",
                    "auto": false
                })
            );
            let response = "true";
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )
            .unwrap();
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        client
            .summarize_session("ses_source", "deveco", "GLM-5.3", true)
            .unwrap();
        server.join().unwrap();
    }

    #[test]
    fn session_history_reads_the_revert_boundary_before_projecting_todos() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let session = json!({
                "id": "ses_source",
                "agent": "plan",
                "revert": {"messageID": "msg_3"}
            })
            .to_string();
            let messages = json!([
                {
                    "info": {"id": "msg_1", "role": "user"},
                    "parts": [{"type": "text", "text": "保留的提问"}]
                },
                {
                    "info": {"id": "msg_2", "role": "assistant"},
                    "parts": [{
                        "type": "tool",
                        "tool": "todowrite",
                        "state": {
                            "status": "completed",
                            "input": {"todos": [
                                {"content": "保留的计划", "status": "pending"}
                            ]}
                        }
                    }]
                },
                {
                    "info": {"id": "msg_3", "role": "user"},
                    "parts": [{"type": "text", "text": "已回退的提问"}]
                },
                {
                    "info": {"id": "msg_4", "role": "assistant"},
                    "parts": [{
                        "type": "tool",
                        "tool": "todowrite",
                        "state": {
                            "status": "completed",
                            "input": {"todos": [
                                {"content": "已回退的计划", "status": "completed"}
                            ]}
                        }
                    }]
                }
            ])
            .to_string();
            for (expected_path, response) in [
                ("/session/ses_source?directory=%2Ftmp%2Fdemo", session),
                (
                    "/session/ses_source/message?directory=%2Ftmp%2Fdemo",
                    messages,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0_u8; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                let headers = String::from_utf8_lossy(&request);
                assert!(headers.starts_with(&format!("GET {expected_path} HTTP/1.1\r\n")));
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                )
                .unwrap();
            }
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        let history = client.session_history("ses_source").unwrap();
        assert_eq!(history.revert_message_id.as_deref(), Some("msg_3"));
        assert_eq!(history.agent.as_deref(), Some("plan"));
        assert_eq!(history.todos.len(), 1);
        assert_eq!(history.todos[0].content, "保留的计划");
        server.join().unwrap();
    }

    #[test]
    fn parses_mcp_status_map_sorted_and_clips_errors() {
        let long_error = "x".repeat(600);
        let parsed = parse_mcp_servers(&json!({
            "zeta": {"status": "connected"},
            "Alpha": {"status": "failed", "error": format!("  连接\n失败 1800ms  {long_error}")},
            "beta": {"status": "needs_auth"},
            "gamma": {"status": "disabled"},
            "delta": {"status": "needs_client_registration", "error": "client_id required"},
            "omega": {"status": "starting"},
            " ": {"status": "connected"}
        }))
        .unwrap();
        assert_eq!(
            parsed
                .iter()
                .map(|server| server.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha", "beta", "delta", "gamma", "omega", "zeta"]
        );
        assert_eq!(parsed[0].status.label(), "连接失败");
        let error = parsed[0].status.error().unwrap();
        assert!(error.starts_with("连接 失败 1800ms x"));
        assert!(error.chars().count() <= MAX_MCP_ERROR_CHARS);
        assert!(error.ends_with('…'));
        assert!(parsed[0].status.needs_attention());
        assert_eq!(parsed[1].status, AgentMcpStatus::NeedsAuth);
        assert!(parsed[1].status.needs_attention());
        assert!(matches!(
            parsed[2].status,
            AgentMcpStatus::NeedsClientRegistration { ref error } if error == "client_id required"
        ));
        assert_eq!(parsed[3].status, AgentMcpStatus::Disabled);
        assert_eq!(parsed[4].status, AgentMcpStatus::Pending);
        assert!(parsed[5].status.is_connected());
        assert!(!parsed[3].status.needs_attention());
        assert!(parsed[3].status.error().is_none());
        assert!(parse_mcp_servers(&json!(["not", "a", "map"])).is_err());
        assert_eq!(parse_mcp_servers(&json!({})).unwrap(), Vec::new());
    }

    #[test]
    fn lists_connects_and_adds_mcp_servers_over_http() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            respond_json(
                &listener,
                "GET /mcp?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n",
                None,
                &json!({"docs": {"status": "disabled"}}),
            );
            respond_json(
                &listener,
                "POST /mcp/docs/connect?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n",
                None,
                &json!(true),
            );
            respond_json(
                &listener,
                "GET /mcp?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n",
                None,
                &json!({"docs": {"status": "connected"}}),
            );
            respond_json(
                &listener,
                "POST /mcp/docs%20beta/auth/authenticate?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n",
                None,
                &json!({"status": "connected"}),
            );
            respond_json(
                &listener,
                "GET /mcp?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n",
                None,
                &json!({
                    "docs": {"status": "connected"},
                    "docs beta": {"status": "connected"}
                }),
            );
            respond_json(
                &listener,
                "POST /mcp?directory=%2Ftmp%2Fdemo HTTP/1.1\r\n",
                Some(&json!({
                    "name": "web",
                    "config": {
                        "type": "remote",
                        "url": "https://example.com/mcp",
                        "headers": {"Authorization": "Bearer token"}
                    }
                })),
                &json!({
                    "docs": {"status": "connected"},
                    "docs beta": {"status": "connected"},
                    "web": {"status": "connected"}
                }),
            );
        });

        let client = DevEcoClient::new(port, "user", "pass", PathBuf::from("/tmp/demo"));
        let initial = client.list_mcp_servers().unwrap();
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].status, AgentMcpStatus::Disabled);

        let connected = client.set_mcp_connected("docs", true).unwrap();
        assert!(connected[0].status.is_connected());

        let authenticated = client.authenticate_mcp_server("docs beta").unwrap();
        assert_eq!(authenticated.len(), 2);

        let remote = AgentMcpTransport::Remote {
            url: "https://example.com/mcp".to_owned(),
            headers: vec![("Authorization".to_owned(), "Bearer token".to_owned())],
        };
        let added = client.add_mcp_server("web", &remote).unwrap();
        assert!(added.iter().any(|server| server.name == "web"));
        server.join().unwrap();
    }

    fn respond_json(
        listener: &TcpListener,
        expected_start: &str,
        expected_body: Option<&Value>,
        response: &Value,
    ) {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut byte = [0_u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        let headers = String::from_utf8_lossy(&request).into_owned();
        assert!(
            headers.starts_with(expected_start),
            "unexpected request: {headers}"
        );
        let length = headers
            .lines()
            .find_map(|line| {
                line.strip_prefix("Content-Length: ")
                    .and_then(|value| value.parse::<usize>().ok())
            })
            .unwrap_or(0);
        let mut body = vec![0_u8; length];
        if length > 0 {
            stream.read_exact(&mut body).unwrap();
        }
        if let Some(expected_body) = expected_body {
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                *expected_body
            );
        }
        let text = response.to_string();
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            text.len(),
            text
        )
        .unwrap();
    }
}
