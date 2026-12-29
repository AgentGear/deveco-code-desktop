//! Client for the embedded `deveco-code` HTTP/SSE service.
//!
//! The desktop application discovers the bundled `deveco` runtime shipped in
//! `integrations/deveco-code/runtime` (or the app bundle's `Resources/agent`)
//! and manages its `deveco serve` process. It never runs a separate in-process
//! agent loop.

mod client;
mod error;
mod events;
mod history;
mod http;
mod runtime;
mod service;

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub use error::AgentError;
pub use runtime::{AgentRuntime, AgentUpdate};
pub use service::{
    RuntimeInfo, ServiceProbe, discover_runtime, discover_runtime_for, probe_service,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentModel {
    pub provider_id: String,
    pub provider_name: String,
    pub provider_source: String,
    pub model_id: String,
    pub model_name: String,
    pub tool_call: bool,
    pub preferred: bool,
    pub custom: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_limit: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<String>,
}

impl AgentModel {
    pub fn label(&self) -> String {
        format!("{} / {}", self.provider_name, self.model_name)
    }

    pub fn is_official(&self) -> bool {
        self.provider_id == "deveco"
    }

    pub fn same_model(&self, other: &Self) -> bool {
        self.provider_id == other.provider_id && self.model_id == other.model_id
    }

    pub fn supports_variant(&self, variant: &str) -> bool {
        self.variants.iter().any(|candidate| candidate == variant)
    }

    pub fn preferred_initial(models: &[Self]) -> Option<Self> {
        models
            .iter()
            .find(|model| model.is_official() && model.preferred)
            .or_else(|| models.iter().find(|model| model.is_official()))
            .or_else(|| models.iter().find(|model| model.preferred))
            .or_else(|| models.first())
            .cloned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentCustomModelRequest {
    pub provider_id: String,
    pub provider_name: Option<String>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
    pub model_id: String,
    pub model_name: Option<String>,
    pub context_limit: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentCustomModelAction {
    Add,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthKind {
    OAuth,
    Api,
}

impl AgentAuthKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::OAuth => "OAuth",
            Self::Api => "API Key",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthPromptKind {
    Text,
    Select,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentAuthPromptOption {
    pub label: String,
    pub value: String,
    pub hint: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentAuthPromptCondition {
    pub key: String,
    pub equals: bool,
    pub value: String,
}

impl AgentAuthPromptCondition {
    pub fn matches(&self, values: &std::collections::HashMap<String, String>) -> bool {
        let actual = values
            .get(&self.key)
            .map(String::as_str)
            .unwrap_or_default();
        if self.equals {
            actual == self.value
        } else {
            actual != self.value
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentAuthPrompt {
    pub kind: AgentAuthPromptKind,
    pub key: String,
    pub message: String,
    pub placeholder: Option<String>,
    pub options: Vec<AgentAuthPromptOption>,
    pub when: Option<AgentAuthPromptCondition>,
}

impl AgentAuthPrompt {
    pub fn is_active(&self, values: &std::collections::HashMap<String, String>) -> bool {
        self.when
            .as_ref()
            .is_none_or(|condition| condition.matches(values))
    }

    pub fn is_sensitive(&self) -> bool {
        auth_key_is_sensitive(&self.key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentAuthMethod {
    pub index: usize,
    pub kind: AgentAuthKind,
    pub label: String,
    pub prompts: Vec<AgentAuthPrompt>,
}

impl AgentAuthMethod {
    pub fn manual_api_key() -> Self {
        Self {
            index: 0,
            kind: AgentAuthKind::Api,
            label: "手动输入 API Key".to_owned(),
            prompts: Vec::new(),
        }
    }

    pub fn active_prompts(&self, values: &std::collections::HashMap<String, String>) -> Vec<usize> {
        self.prompts
            .iter()
            .enumerate()
            .filter_map(|(index, prompt)| prompt.is_active(values).then_some(index))
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentProviderAuth {
    pub provider_id: String,
    pub methods: Vec<AgentAuthMethod>,
    pub credential: Option<AgentAuthKind>,
}

impl AgentProviderAuth {
    pub fn configured(&self) -> Option<AgentAuthKind> {
        self.credential
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentOAuthMethod {
    Auto,
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentAuthAuthorization {
    pub url: String,
    pub method: AgentOAuthMethod,
    pub instructions: String,
}

fn auth_key_is_sensitive(key: &str) -> bool {
    let normalized = key
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "credential",
        "cookie",
        "authorization",
    ]
    .iter()
    .any(|needle| normalized.contains(needle))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTokenUsage {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub reasoning: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub cache_write: u64,
}

impl AgentTokenUsage {
    /// Matches deveco-code's context accounting: input + output + cache reads/writes.
    pub fn context_tokens(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }

    pub fn is_empty(&self) -> bool {
        self.context_tokens() == 0 && self.reasoning == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentPermissionAction {
    Allow,
    Ask,
    Deny,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentPermissionRule {
    pub permission: String,
    pub pattern: String,
    pub action: AgentPermissionAction,
}

impl AgentPermissionRule {
    fn new(permission: &str, pattern: &str, action: AgentPermissionAction) -> Self {
        Self {
            permission: permission.to_owned(),
            pattern: pattern.to_owned(),
            action,
        }
    }

    pub fn allow(permission: &str, pattern: &str) -> Self {
        Self::new(permission, pattern, AgentPermissionAction::Allow)
    }

    pub fn ask(permission: &str, pattern: &str) -> Self {
        Self::new(permission, pattern, AgentPermissionAction::Ask)
    }

    pub fn deny(permission: &str, pattern: &str) -> Self {
        Self::new(permission, pattern, AgentPermissionAction::Deny)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentPrompt {
    pub text: String,
    pub mentions: Vec<AgentPromptMention>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<AgentPromptFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

impl AgentPrompt {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            mentions: Vec::new(),
            files: Vec::new(),
            message_id: None,
        }
    }

    pub fn assign_fresh_message_id(&mut self) {
        self.message_id = Some(fresh_message_id());
    }

    pub fn mention(
        mut self,
        name: impl Into<String>,
        value: impl Into<String>,
        start: usize,
        end: usize,
    ) -> Self {
        self.mentions.push(AgentPromptMention {
            name: name.into(),
            value: value.into(),
            start,
            end,
        });
        self
    }

    pub fn file(mut self, file: AgentPromptFile) -> Self {
        self.files.push(file);
        self
    }
}

impl From<String> for AgentPrompt {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

impl From<&str> for AgentPrompt {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

static MESSAGE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub fn fresh_message_id() -> String {
    const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64);
    let sequence = MESSAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed) & 0x0fff;
    let value = millis.saturating_mul(0x1000).saturating_add(sequence);
    let mut output = String::with_capacity(30);
    output.push_str("msg_");
    for shift in (0..6).rev() {
        output.push_str(&format!("{:02x}", ((value >> (shift * 8)) & 0xff) as u8));
    }
    let mut random = [0_u8; 14];
    if getrandom::fill(&mut random).is_err() {
        let mut fallback = millis ^ (sequence << 32) ^ u64::from(std::process::id());
        for byte in &mut random {
            fallback ^= fallback << 13;
            fallback ^= fallback >> 7;
            fallback ^= fallback << 17;
            *byte = fallback as u8;
        }
    }
    for byte in random {
        output.push(ALPHABET[usize::from(byte) % ALPHABET.len()] as char);
    }
    output
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPromptMention {
    pub name: String,
    pub value: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPromptFile {
    pub mime: String,
    pub filename: String,
    pub url: String,
}

impl AgentPromptFile {
    pub fn from_bytes(mime: impl Into<String>, filename: impl Into<String>, bytes: &[u8]) -> Self {
        let mime = mime.into();
        let filename = filename.into();
        Self {
            url: format!("data:{mime};base64,{}", base64_encode(bytes)),
            mime,
            filename,
        }
    }
}

pub(crate) fn base64_encode(input: impl AsRef<[u8]>) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let input = input.as_ref();
    let mut output = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        output.push(TABLE[(first >> 2) as usize] as char);
        output.push(TABLE[(((first & 0x03) << 4) | (second >> 4)) as usize] as char);
        output.push(if chunk.len() > 1 {
            TABLE[(((second & 0x0f) << 2) | (third >> 6)) as usize] as char
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            TABLE[(third & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    output
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentSkill {
    pub name: String,
    pub description: String,
    pub location: String,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AgentMcpStatus {
    Connected,
    Disabled,
    Failed { error: String },
    NeedsAuth,
    NeedsClientRegistration { error: String },
    Pending,
}

impl AgentMcpStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Connected => "已连接",
            Self::Disabled => "已停用",
            Self::Failed { .. } => "连接失败",
            Self::NeedsAuth => "需要认证",
            Self::NeedsClientRegistration { .. } => "需要客户端注册",
            Self::Pending => "连接中",
        }
    }

    pub fn is_connected(&self) -> bool {
        matches!(self, Self::Connected)
    }

    pub fn needs_attention(&self) -> bool {
        matches!(
            self,
            Self::Failed { .. } | Self::NeedsAuth | Self::NeedsClientRegistration { .. }
        )
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed { error } | Self::NeedsClientRegistration { error } => {
                (!error.is_empty()).then_some(error.as_str())
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentMcpServer {
    pub name: String,
    pub status: AgentMcpStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentMcpAction {
    Toggle { connected: bool },
    Authenticate,
    Add,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentMcpTransport {
    Local {
        command: Vec<String>,
        environment: Vec<(String, String)>,
    },
    Remote {
        url: String,
        headers: Vec<(String, String)>,
    },
}

impl AgentMcpTransport {
    pub fn local(command: Vec<String>) -> Self {
        Self::Local {
            command,
            environment: Vec::new(),
        }
    }

    pub fn remote(url: impl Into<String>) -> Self {
        Self::Remote {
            url: url.into(),
            headers: Vec::new(),
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Local {
                command,
                environment,
            } => {
                let mut body = serde_json::json!({
                    "type": "local",
                    "command": command,
                });
                if !environment.is_empty() {
                    let map = string_map(environment);
                    body["environment"] = map;
                }
                body
            }
            Self::Remote { url, headers } => {
                let mut body = serde_json::json!({
                    "type": "remote",
                    "url": url,
                });
                if !headers.is_empty() {
                    let map = string_map(headers);
                    body["headers"] = map;
                }
                body
            }
        }
    }
}

fn string_map(values: &[(String, String)]) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for (key, value) in values {
        map.insert(key.clone(), serde_json::Value::String(value.clone()));
    }
    serde_json::Value::Object(map)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentSubagent {
    pub name: String,
    pub description: String,
}

pub const DEFAULT_AGENT_MODE: &str = "build";

pub fn normalize_agent_mode(mode: &str) -> String {
    let trimmed = mode.trim();
    if trimmed.is_empty() {
        DEFAULT_AGENT_MODE.to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentMode {
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSubtask {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default)]
    pub background: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentCommandInfo {
    pub name: String,
    pub description: String,
    pub source: String,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub subtask: bool,
    pub goal_loop: bool,
    pub hints: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AgentCommandRequest {
    pub command: String,
    pub arguments: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

impl AgentCommandRequest {
    pub fn new(command: impl Into<String>, arguments: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            arguments: arguments.into(),
            message_id: None,
        }
    }

    pub fn assign_fresh_message_id(&mut self) {
        self.message_id = Some(fresh_message_id());
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentSessionSummary {
    pub id: String,
    pub title: String,
    pub agent: String,
    pub updated_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<AgentGoal>,
}

pub const MAX_AGENT_GOAL_OBJECTIVE_CHARS: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentGoalStatus {
    Active,
    Paused,
    Complete,
}

impl AgentGoalStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "进行中",
            Self::Paused => "已暂停",
            Self::Complete => "已完成",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Active)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentGoal {
    pub objective: String,
    pub status: AgentGoalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

impl AgentGoal {
    pub fn normalized(mut self) -> Option<Self> {
        self.objective = self
            .objective
            .trim()
            .chars()
            .take(MAX_AGENT_GOAL_OBJECTIVE_CHARS)
            .collect();
        if self.objective.is_empty() {
            return None;
        }
        self.reason = self
            .reason
            .map(|reason| reason.trim().to_owned())
            .filter(|reason| !reason.is_empty());
        self.command = self
            .command
            .map(|command| command.trim().to_owned())
            .filter(|command| !command.is_empty());
        Some(self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentGoalAction {
    Stop,
    Resume,
    Clear,
}

impl AgentGoalAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Resume => "resume",
            Self::Clear => "clear",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AgentGoalUpdate {
    #[default]
    Unchanged,
    Cleared,
    Set(AgentGoal),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProductAgreement {
    pub version: String,
    pub terms_url: String,
    pub privacy_url: String,
    pub accepted: bool,
    pub upload_state: String,
    pub upload_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentQuestionOption {
    pub label: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentQuestion {
    pub header: String,
    pub question: String,
    pub options: Vec<AgentQuestionOption>,
    pub multiple: bool,
    pub custom: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTodoStatus {
    Pending,
    InProgress,
    Completed,
    Cancelled,
}

impl AgentTodoStatus {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTodo {
    pub content: String,
    pub status: AgentTodoStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentHistoryItem {
    User {
        text: String,
        context: Vec<String>,
        message_id: Option<String>,
    },
    Assistant {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part_id: Option<String>,
    },
    Compaction {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<String>,
    },
    Reasoning {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part_id: Option<String>,
    },
    Tool {
        name: String,
        status: String,
        title: String,
        detail: Option<String>,
        command: Option<String>,
        subtask: Option<AgentSubtask>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part_id: Option<String>,
    },
    Error {
        message: String,
        model: Option<String>,
    },
}

pub fn is_todo_tool_name(name: &str) -> bool {
    let normalized = name
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    normalized == "todowrite"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assigns_sortable_message_ids_without_reusing_sequence() {
        let first = fresh_message_id();
        let second = fresh_message_id();
        assert!(first.starts_with("msg_"));
        assert_eq!(first.len(), 30);
        assert_eq!(second.len(), 30);
        assert_ne!(first, second);
        assert!(first < second || first[..16] == second[..16]);

        let mut prompt = AgentPrompt::new("hello");
        assert_eq!(prompt.message_id, None);
        prompt.assign_fresh_message_id();
        assert!(
            prompt
                .message_id
                .as_deref()
                .is_some_and(|id| id.starts_with("msg_"))
        );
    }
}
