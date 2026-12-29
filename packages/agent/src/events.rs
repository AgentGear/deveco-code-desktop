use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::Value;

use crate::{
    AgentGoalUpdate, AgentQuestion, AgentQuestionOption, AgentSubtask, AgentTodo, AgentTodoStatus,
    AgentTokenUsage, AgentUpdate, is_todo_tool_name, normalize_agent_mode,
    runtime::{extract_error_message, extract_error_reference},
};

const MAX_TRACKED_USER_MESSAGES: usize = 512;
const MAX_TRACKED_PARTS: usize = 1024;
const MAX_TRACKED_SESSIONS: usize = 512;
const MAX_PENDING_DELTA_CHARS: usize = 200_000;
const MAX_TODOS: usize = 200;
const MAX_TODO_CONTENT_CHARS: usize = 500;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PartKind {
    Text,
    Reasoning,
    Ignored,
}

/// Stateful projection across one SSE connection. `deveco-code` replays the user's own message as
/// a text part before the assistant reply, so parts belonging to `user` messages are dropped.
#[derive(Default)]
pub(crate) struct EventFilter {
    user_messages: HashSet<String>,
    summary_messages: HashSet<String>,
    closed_summary_messages: HashSet<String>,
    order: VecDeque<String>,
    part_kinds: HashMap<String, PartKind>,
    part_order: VecDeque<String>,
    pending_deltas: HashMap<String, String>,
    pending_order: VecDeque<String>,
    session_agents: HashMap<String, String>,
}

impl EventFilter {
    pub(crate) fn project(&mut self, data: &str) -> Option<AgentUpdate> {
        let event: Value = serde_json::from_str(data).ok()?;
        let event_type = event["type"].as_str()?;
        let properties = &event["properties"];
        if event_type == "message.updated" {
            let info = &properties["info"];
            if let (Some(id), Some(role)) = (info["id"].as_str(), info["role"].as_str()) {
                if role == "user" {
                    self.remember_user_message(id.to_owned());
                } else if info["summary"].as_bool() == Some(true) {
                    self.user_messages.remove(id);
                    self.closed_summary_messages.remove(id);
                    self.remember_summary_message(id.to_owned());
                    return None;
                } else {
                    self.user_messages.remove(id);
                    self.summary_messages.remove(id);
                    self.closed_summary_messages.remove(id);
                }
            }
            return parse_event_value(&event);
        }
        if event_type == "message.part.updated" {
            let part = &properties["part"];
            let message_id = properties["part"]["messageID"]
                .as_str()
                .or_else(|| properties["messageID"].as_str());
            if message_id.is_some_and(|id| self.summary_messages.contains(id)) {
                if part["type"] != "text" || is_hidden_part(part) {
                    return None;
                }
                return Some(AgentUpdate::CompactionUpdated {
                    session_id: properties["sessionID"].as_str()?.to_owned(),
                    id: message_id.map(ToOwned::to_owned),
                    text: part["text"].as_str().unwrap_or_default().to_owned(),
                    append: false,
                });
            }
            if message_id.is_some_and(|id| self.closed_summary_messages.contains(id)) {
                return None;
            }
            if message_id.is_some_and(|id| self.user_messages.contains(id)) {
                return None;
            }
            if is_hidden_part(part) {
                if let Some(part_id) = part["id"].as_str() {
                    self.remember_part(part_id, PartKind::Ignored);
                    self.take_pending_delta(part_id);
                }
                return None;
            }
            if let (Some(part_id), Some(part_type)) = (part["id"].as_str(), part["type"].as_str()) {
                match part_type {
                    "text" => self.remember_part(part_id, PartKind::Text),
                    "reasoning" => {
                        self.remember_part(part_id, PartKind::Reasoning);
                    }
                    _ => {
                        self.remember_part(part_id, PartKind::Ignored);
                        self.take_pending_delta(part_id);
                    }
                }
                let pending = self.take_pending_delta(part_id);
                let mut update = parse_event_value(&event)?;
                match &mut update {
                    AgentUpdate::TextPart { text, .. }
                    | AgentUpdate::ReasoningPart { text, .. } => {
                        if let Some(pending) = pending {
                            *text = merge_pending_delta(text, &pending);
                        }
                    }
                    _ => {}
                }
                return Some(update);
            }
            return None;
        }
        if event_type == "message.part.delta" {
            let message_id = properties["part"]["messageID"]
                .as_str()
                .or_else(|| properties["messageID"].as_str());
            if message_id.is_some_and(|id| self.summary_messages.contains(id)) {
                return Some(AgentUpdate::CompactionUpdated {
                    session_id: properties["sessionID"].as_str()?.to_owned(),
                    id: message_id.map(ToOwned::to_owned),
                    text: properties["delta"].as_str()?.to_owned(),
                    append: true,
                });
            }
            if message_id.is_some_and(|id| self.closed_summary_messages.contains(id)) {
                return None;
            }
            if message_id.is_some_and(|id| self.user_messages.contains(id)) {
                return None;
            }
            if let Some(part_id) = properties["partID"].as_str() {
                match self.part_kinds.get(part_id).copied() {
                    Some(PartKind::Ignored) => return None,
                    Some(PartKind::Reasoning) => {
                        return Some(AgentUpdate::ReasoningDelta {
                            session_id: properties["sessionID"].as_str()?.to_owned(),
                            part_id: part_id.to_owned(),
                            delta: properties["delta"].as_str()?.to_owned(),
                        });
                    }
                    Some(PartKind::Text) => {}
                    None => {
                        if properties["field"] == "text"
                            && let Some(delta) = properties["delta"].as_str()
                        {
                            self.remember_pending_delta(part_id, delta);
                        }
                        return None;
                    }
                }
            }
        }
        let mut update = parse_event_value(&event)?;
        if matches!(
            event_type,
            "session.compacted" | "session.compaction.ended" | "session.compaction.failed"
        ) {
            self.close_summary_messages();
        }
        if let AgentUpdate::SessionUpdated {
            session_id, agent, ..
        } = &mut update
            && let Some(observed) = agent.clone()
        {
            if self.session_agents.get(session_id) == Some(&observed) {
                *agent = None;
            } else {
                if self.session_agents.len() >= MAX_TRACKED_SESSIONS {
                    self.session_agents.clear();
                }
                self.session_agents.insert(session_id.clone(), observed);
            }
        }
        Some(update)
    }

    fn remember_user_message(&mut self, id: String) {
        if !self.user_messages.insert(id.clone()) {
            return;
        }
        self.order.push_back(id);
        while self.order.len() > MAX_TRACKED_USER_MESSAGES {
            if let Some(old) = self.order.pop_front() {
                self.user_messages.remove(&old);
            }
        }
    }

    fn remember_summary_message(&mut self, id: String) {
        if self.summary_messages.len() >= MAX_TRACKED_USER_MESSAGES {
            self.summary_messages.clear();
        }
        self.summary_messages.insert(id);
    }

    fn close_summary_messages(&mut self) {
        if self.closed_summary_messages.len() + self.summary_messages.len()
            >= MAX_TRACKED_USER_MESSAGES
        {
            self.closed_summary_messages.clear();
        }
        self.closed_summary_messages
            .extend(self.summary_messages.drain());
    }

    fn remember_part(&mut self, id: &str, kind: PartKind) {
        if let Some(slot) = self.part_kinds.get_mut(id) {
            *slot = kind;
            return;
        }
        self.part_kinds.insert(id.to_owned(), kind);
        self.part_order.push_back(id.to_owned());
        while self.part_order.len() > MAX_TRACKED_PARTS {
            if let Some(old) = self.part_order.pop_front() {
                self.part_kinds.remove(&old);
            }
        }
    }

    fn remember_pending_delta(&mut self, part_id: &str, delta: &str) {
        if !self.pending_deltas.contains_key(part_id) {
            self.pending_order.push_back(part_id.to_owned());
            while self.pending_order.len() > MAX_TRACKED_PARTS {
                if let Some(old) = self.pending_order.pop_front() {
                    self.pending_deltas.remove(&old);
                }
            }
        }
        let pending = self.pending_deltas.entry(part_id.to_owned()).or_default();
        pending.push_str(delta);
        let count = pending.chars().count();
        if count > MAX_PENDING_DELTA_CHARS {
            let skip = count - MAX_PENDING_DELTA_CHARS;
            let byte = pending
                .char_indices()
                .nth(skip)
                .map_or(pending.len(), |(index, _)| index);
            pending.drain(..byte);
        }
    }

    fn take_pending_delta(&mut self, part_id: &str) -> Option<String> {
        let pending = self.pending_deltas.remove(part_id)?;
        self.pending_order.retain(|id| id != part_id);
        Some(pending)
    }
}

fn merge_pending_delta(snapshot: &str, pending: &str) -> String {
    if snapshot.is_empty() {
        return pending.to_owned();
    }
    if pending.is_empty() || snapshot.ends_with(pending) || snapshot.contains(pending) {
        return snapshot.to_owned();
    }
    if pending.starts_with(snapshot) {
        return pending.to_owned();
    }
    let overlap = pending
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(pending.len()))
        .filter(|index| snapshot.ends_with(&pending[..*index]))
        .max()
        .unwrap_or(0);
    if overlap == 0 {
        format!("{snapshot}{pending}")
    } else {
        format!("{snapshot}{}", &pending[overlap..])
    }
}

pub(crate) fn parse_sse_line(line: &str) -> Option<&str> {
    line.strip_prefix("data:")
        .map(str::trim_start)
        .filter(|data| !data.is_empty())
}

#[cfg(test)]
pub(crate) fn parse_event(data: &str) -> Option<AgentUpdate> {
    let event: Value = serde_json::from_str(data).ok()?;
    parse_event_value(&event)
}

fn parse_event_value(event: &Value) -> Option<AgentUpdate> {
    let event_type = event["type"].as_str()?;
    let properties = &event["properties"];

    match event_type {
        "server.connected" => Some(AgentUpdate::Log("HTTP 事件流已连接".to_owned())),
        "message.updated" => {
            let info = &properties["info"];
            if info["role"].as_str() != Some("assistant") {
                return None;
            }
            if info["summary"].as_bool() == Some(true) {
                return None;
            }
            let session_id = info["sessionID"]
                .as_str()
                .or_else(|| properties["sessionID"].as_str())?
                .to_owned();
            Some(AgentUpdate::UsageUpdated {
                session_id,
                usage: message_token_usage(info)?,
            })
        }
        "message.part.delta" if properties["field"] == "text" => Some(AgentUpdate::TextDelta {
            session_id: properties["sessionID"].as_str()?.to_owned(),
            part_id: properties["partID"].as_str()?.to_owned(),
            delta: properties["delta"].as_str()?.to_owned(),
        }),
        "message.part.updated" => {
            let part = &properties["part"];
            if part["type"] == "tool" {
                let state = &part["state"];
                let name = part["tool"].as_str().unwrap_or("tool").to_owned();
                if is_todo_tool_name(&name)
                    && let Some(todos) = completed_todos(part)
                {
                    return Some(AgentUpdate::TodoUpdated {
                        session_id: properties["sessionID"].as_str()?.to_owned(),
                        part_id: part["id"].as_str()?.to_owned(),
                        todos,
                    });
                }
                let status = state["status"].as_str().unwrap_or("pending").to_owned();
                let title = state["title"]
                    .as_str()
                    .filter(|title| !title.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| name.clone());
                let detail = match status.as_str() {
                    "completed" => state["output"]
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                        .map(ToOwned::to_owned),
                    "error" => state["error"]
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                        .map(ToOwned::to_owned),
                    _ => None,
                };
                return Some(AgentUpdate::ToolUpdate {
                    session_id: properties["sessionID"].as_str()?.to_owned(),
                    part_id: part["id"].as_str()?.to_owned(),
                    name,
                    status,
                    title,
                    detail,
                    command: tool_command(part),
                    subtask: tool_subtask(part),
                    duration_ms: tool_duration_ms(part),
                });
            }
            if is_hidden_part(part) {
                return None;
            }
            match part["type"].as_str()? {
                "text" => Some(AgentUpdate::TextPart {
                    session_id: properties["sessionID"].as_str()?.to_owned(),
                    part_id: part["id"].as_str()?.to_owned(),
                    text: part["text"].as_str().unwrap_or_default().to_owned(),
                }),
                "reasoning" => Some(AgentUpdate::ReasoningPart {
                    session_id: properties["sessionID"].as_str()?.to_owned(),
                    part_id: part["id"].as_str()?.to_owned(),
                    text: part["text"].as_str().unwrap_or_default().to_owned(),
                }),
                _ => None,
            }
        }
        "session.status" => {
            let session_id = properties["sessionID"].as_str()?.to_owned();
            match properties["status"]["type"].as_str()? {
                "busy" => Some(AgentUpdate::SessionBusy { session_id }),
                "idle" => Some(AgentUpdate::SessionIdle { session_id }),
                "retry" => Some(AgentUpdate::Attention {
                    session_id,
                    message: properties["status"]["message"]
                        .as_str()
                        .unwrap_or("模型请求重试中")
                        .to_owned(),
                }),
                _ => None,
            }
        }
        "session.updated" => {
            let info = &properties["info"];
            let session_id = properties["sessionID"]
                .as_str()
                .or_else(|| info["id"].as_str())?
                .to_owned();
            let goal = match info.get("metadata") {
                Some(metadata) if metadata.is_object() => {
                    match crate::client::parse_session_goal(info) {
                        Some(goal) => AgentGoalUpdate::Set(goal),
                        None => AgentGoalUpdate::Cleared,
                    }
                }
                _ => AgentGoalUpdate::Unchanged,
            };
            Some(AgentUpdate::SessionUpdated {
                session_id,
                revert_message_id: crate::client::parse_session_revert_message_id(info),
                agent: info["agent"].as_str().map(normalize_agent_mode),
                compacting_since: info["time"]["compacting"].as_u64(),
                goal,
            })
        }
        "session.compacted" => Some(AgentUpdate::CompactionSettled {
            session_id: compaction_session_id(properties)?,
            id: None,
            completed: true,
            manual: properties["reason"].as_str() == Some("manual"),
            summary: None,
            error: None,
        }),
        "session.compaction.started" => Some(AgentUpdate::CompactionStarted {
            session_id: compaction_session_id(properties)?,
            id: compaction_id(properties),
            manual: compaction_manual(properties),
        }),
        "session.compaction.delta" => Some(AgentUpdate::CompactionUpdated {
            session_id: compaction_session_id(properties)?,
            id: compaction_id(properties),
            text: properties["text"]
                .as_str()
                .or_else(|| properties["delta"].as_str())?
                .to_owned(),
            append: true,
        }),
        "session.compaction.ended" => Some(AgentUpdate::CompactionSettled {
            session_id: compaction_session_id(properties)?,
            id: compaction_id(properties),
            completed: true,
            manual: compaction_manual(properties),
            summary: properties["text"]
                .as_str()
                .or_else(|| properties["summary"].as_str())
                .map(ToOwned::to_owned),
            error: None,
        }),
        "session.compaction.failed" => Some(AgentUpdate::CompactionSettled {
            session_id: compaction_session_id(properties)?,
            id: compaction_id(properties),
            completed: false,
            manual: compaction_manual(properties),
            summary: None,
            error: Some(
                properties["error"]["message"]
                    .as_str()
                    .or_else(|| properties["error"].as_str())
                    .unwrap_or("上下文压缩失败")
                    .to_owned(),
            ),
        }),
        "session.idle" => Some(AgentUpdate::SessionIdle {
            session_id: properties["sessionID"].as_str()?.to_owned(),
        }),
        "session.error" => Some(AgentUpdate::SessionError {
            session_id: properties["sessionID"].as_str().map(ToOwned::to_owned),
            message: extract_error_message(properties),
            reference: extract_error_reference(properties),
        }),
        "mcp.tools.changed" => Some(AgentUpdate::McpChanged {
            server: properties["server"].as_str().map(ToOwned::to_owned),
        }),
        "permission.asked" | "permission.v2.asked" => {
            let permission = properties["permission"]
                .as_str()
                .or_else(|| properties["action"].as_str())
                .unwrap_or("tool")
                .to_owned();
            let patterns = properties["patterns"]
                .as_array()
                .or_else(|| properties["resources"].as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            Some(AgentUpdate::PermissionAsked {
                session_id: properties["sessionID"].as_str()?.to_owned(),
                request_id: properties["id"].as_str()?.to_owned(),
                permission,
                patterns,
                preview: properties["preview"]
                    .as_str()
                    .filter(|preview| !preview.trim().is_empty())
                    .map(ToOwned::to_owned),
            })
        }
        "question.asked" | "question.v2.asked" => {
            let questions = properties["questions"]
                .as_array()?
                .iter()
                .map(|question| {
                    Some(AgentQuestion {
                        header: question["header"].as_str()?.to_owned(),
                        question: question["question"].as_str()?.to_owned(),
                        options: question["options"]
                            .as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(|option| {
                                        Some(AgentQuestionOption {
                                            label: option["label"].as_str()?.to_owned(),
                                            description: option["description"]
                                                .as_str()
                                                .unwrap_or_default()
                                                .to_owned(),
                                        })
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                        multiple: question["multiple"].as_bool().unwrap_or(false),
                        custom: question["custom"].as_bool().unwrap_or(true),
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            Some(AgentUpdate::QuestionAsked {
                session_id: properties["sessionID"].as_str()?.to_owned(),
                request_id: properties["id"].as_str()?.to_owned(),
                questions,
            })
        }
        "permission.replied"
        | "permission.v2.replied"
        | "question.replied"
        | "question.v2.replied"
        | "question.rejected"
        | "question.v2.rejected" => Some(AgentUpdate::RequestResolved {
            session_id: properties["sessionID"].as_str()?.to_owned(),
            request_id: properties["requestID"]
                .as_str()
                .or_else(|| properties["id"].as_str())?
                .to_owned(),
        }),
        _ => None,
    }
}

fn compaction_session_id(properties: &Value) -> Option<String> {
    properties["sessionID"]
        .as_str()
        .or_else(|| properties["sessionId"].as_str())
        .map(ToOwned::to_owned)
}

fn compaction_id(properties: &Value) -> Option<String> {
    properties["id"]
        .as_str()
        .or_else(|| properties["messageID"].as_str())
        .or_else(|| properties["inputID"].as_str())
        .filter(|id| !id.trim().is_empty())
        .map(ToOwned::to_owned)
}

fn compaction_manual(properties: &Value) -> bool {
    properties["reason"].as_str() == Some("manual") || properties["manual"].as_bool() == Some(true)
}

pub(crate) fn is_hidden_part(part: &Value) -> bool {
    part["synthetic"].as_bool() == Some(true) || part["ignored"].as_bool() == Some(true)
}

pub(crate) fn tool_command(part: &Value) -> Option<String> {
    let input = &part["state"]["input"];
    let command = input["command"]
        .as_str()
        .or_else(|| input["cmd"].as_str())?
        .trim();
    (!command.is_empty()).then(|| command.to_owned())
}

pub(crate) fn tool_duration_ms(part: &Value) -> Option<u64> {
    let time = &part["state"]["time"];
    let start = time["start"].as_u64()?;
    let end = time["end"].as_u64()?;
    end.checked_sub(start)
}

pub(crate) fn message_token_usage(info: &Value) -> Option<AgentTokenUsage> {
    let tokens = info.get("tokens")?;
    if !tokens.is_object() {
        return None;
    }
    let value = |field: &str| tokens[field].as_u64().unwrap_or(0);
    let cache = &tokens["cache"];
    let usage = AgentTokenUsage {
        input: value("input"),
        output: value("output"),
        reasoning: value("reasoning"),
        cache_read: cache["read"].as_u64().unwrap_or(0),
        cache_write: cache["write"].as_u64().unwrap_or(0),
    };
    (!usage.is_empty()).then_some(usage)
}

pub(crate) fn tool_subtask(part: &Value) -> Option<AgentSubtask> {
    let name = part["tool"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    if name != "task" && name != "subtask" {
        return None;
    }

    let state = &part["state"];
    let input = state
        .get("input")
        .filter(|value| value.is_object())
        .or_else(|| part.get("input").filter(|value| value.is_object()))
        .unwrap_or(&Value::Null);
    let metadata = state
        .get("metadata")
        .filter(|value| value.is_object())
        .or_else(|| part.get("metadata").filter(|value| value.is_object()))
        .unwrap_or(&Value::Null);
    let text = |value: &Value, keys: &[&str]| {
        keys.iter().find_map(|key| {
            value[*key]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(ToOwned::to_owned)
        })
    };

    let subtask = AgentSubtask {
        session_id: text(
            metadata,
            &["sessionId", "sessionID", "session_id", "taskId", "task_id"],
        )
        .or_else(|| text(input, &["task_id", "taskId", "sessionId", "sessionID"])),
        agent: text(
            input,
            &["subagent_type", "subagentType", "agent", "agentType"],
        ),
        description: text(input, &["description"]),
        prompt: text(input, &["prompt"]).map(|prompt| truncate_chars(&prompt, 16_000)),
        background: metadata["background"].as_bool().unwrap_or(false)
            || input["background"].as_bool().unwrap_or(false),
    };
    (subtask.session_id.is_some()
        || subtask.agent.is_some()
        || subtask.description.is_some()
        || subtask.prompt.is_some()
        || subtask.background)
        .then_some(subtask)
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    text.chars()
        .take(limit.saturating_sub(1))
        .collect::<String>()
        + "…"
}

pub(crate) fn completed_todos(part: &Value) -> Option<Vec<AgentTodo>> {
    let state = &part["state"];
    if state["status"] != "completed" {
        return None;
    }
    let input = state
        .get("input")
        .filter(|value| !value.is_null())
        .or_else(|| part.get("input").filter(|value| !value.is_null()))?;
    let items = input["todos"].as_array()?;
    let mut todos = Vec::with_capacity(items.len().min(MAX_TODOS));
    for item in items.iter().take(MAX_TODOS) {
        let Some(content) = item["content"]
            .as_str()
            .or_else(|| item["title"].as_str())
            .map(str::trim)
            .filter(|content| !content.is_empty())
        else {
            continue;
        };
        let content = content.chars().take(MAX_TODO_CONTENT_CHARS).collect();
        let status = match item["status"].as_str() {
            Some("in_progress") => AgentTodoStatus::InProgress,
            Some("completed") => AgentTodoStatus::Completed,
            Some("cancelled") => AgentTodoStatus::Cancelled,
            _ => AgentTodoStatus::Pending,
        };
        todos.push(AgentTodo { content, status });
    }
    Some(todos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_sse_data_lines() {
        assert_eq!(
            parse_sse_line("data: {\"type\":\"x\"}"),
            Some("{\"type\":\"x\"}")
        );
        assert_eq!(parse_sse_line("event: ping"), None);
        assert_eq!(parse_sse_line("data: "), None);
    }

    #[test]
    fn parses_streamed_text_delta() {
        let update = parse_event(
            r#"{"id":"evt_1","type":"message.part.delta","properties":{"sessionID":"ses_1","messageID":"msg_1","partID":"prt_1","field":"text","delta":"你好"}}"#,
        )
        .unwrap();
        assert!(matches!(
            update,
            AgentUpdate::TextDelta {
                session_id,
                part_id,
                delta
            } if session_id == "ses_1" && part_id == "prt_1" && delta == "你好"
        ));
    }

    #[test]
    fn maps_busy_and_idle_status() {
        let busy = parse_event(
            r#"{"type":"session.status","properties":{"sessionID":"ses_1","status":{"type":"busy"}}}"#,
        )
        .unwrap();
        assert!(matches!(busy, AgentUpdate::SessionBusy { .. }));
        let idle = parse_event(
            r#"{"type":"session.status","properties":{"sessionID":"ses_1","status":{"type":"idle"}}}"#,
        )
        .unwrap();
        assert!(matches!(idle, AgentUpdate::SessionIdle { .. }));
    }

    #[test]
    fn preserves_real_task_metadata_and_child_session() {
        let update = parse_event(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_parent","part":{"id":"prt_task","type":"tool","tool":"task","state":{"status":"completed","title":"检查渲染","input":{"description":"检查 Markdown 渲染","prompt":"读取组件并列出问题","subagent_type":"explore"},"metadata":{"sessionId":"ses_child","background":true},"output":"完成"}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            update,
            AgentUpdate::ToolUpdate {
                subtask: Some(subtask),
                ..
            } if subtask.session_id.as_deref() == Some("ses_child")
                && subtask.agent.as_deref() == Some("explore")
                && subtask.description.as_deref() == Some("检查 Markdown 渲染")
                && subtask.prompt.as_deref() == Some("读取组件并列出问题")
                && subtask.background
        ));
    }

    #[test]
    fn filter_drops_replayed_user_text_but_keeps_assistant_text() {
        let mut filter = EventFilter::default();
        assert!(
            filter
                .project(
                    r#"{"type":"message.updated","properties":{"sessionID":"ses_1","info":{"id":"msg_user","role":"user"}}}"#
                )
                .is_none()
        );
        assert!(
            filter
                .project(
                    r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_user","type":"text","messageID":"msg_user","text":"hello"}}}"#
                )
                .is_none()
        );
        assert!(
            filter
                .project(
                    r#"{"type":"message.updated","properties":{"sessionID":"ses_1","info":{"id":"msg_assistant","role":"assistant"}}}"#
                )
                .is_none()
        );
        let assistant = filter.project(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_assistant","type":"text","messageID":"msg_assistant","text":"hi"}}}"#,
        );
        assert!(matches!(
            assistant,
            Some(AgentUpdate::TextPart {
                session_id,
                part_id,
                text,
            }) if session_id == "ses_1" && part_id == "prt_assistant" && text == "hi"
        ));
    }

    #[test]
    fn filter_drops_ignored_text_and_its_deltas() {
        let mut filter = EventFilter::default();
        assert!(
            filter
                .project(
                    r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_ignored","type":"text","messageID":"msg_a","text":"内部提示","ignored":true}}}"#,
                )
                .is_none()
        );
        assert!(
            filter
                .project(
                    r#"{"type":"message.part.delta","properties":{"sessionID":"ses_1","messageID":"msg_a","partID":"prt_ignored","field":"text","delta":"不应显示"}}"#,
                )
                .is_none()
        );
        let visible = filter.project(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_visible","type":"text","messageID":"msg_a","text":"正常回复"}}}"#,
        );
        assert!(matches!(
            visible,
            Some(AgentUpdate::TextPart { part_id, text, .. })
                if part_id == "prt_visible" && text == "正常回复"
        ));
    }

    #[test]
    fn projects_assistant_token_usage_from_message_updates_and_ignores_user_updates() {
        let mut filter = EventFilter::default();
        let user = filter.project(
            r#"{"type":"message.updated","properties":{"sessionID":"ses_1","info":{"id":"msg_user","role":"user","tokens":{"input":10}}}}"#,
        );
        assert!(user.is_none());

        let assistant = filter
            .project(
                r#"{"type":"message.updated","properties":{"sessionID":"ses_1","info":{"id":"msg_a","sessionID":"ses_1","role":"assistant","tokens":{"input":1200,"output":300,"reasoning":50,"cache":{"read":800,"write":100}}}}}"#,
            )
            .unwrap();
        assert!(matches!(
            assistant,
            AgentUpdate::UsageUpdated { session_id, usage }
                if session_id == "ses_1"
                    && usage.input == 1200
                    && usage.output == 300
                    && usage.reasoning == 50
                    && usage.cache_read == 800
                    && usage.cache_write == 100
                    && usage.context_tokens() == 2400
        ));

        let zero = filter.project(
            r#"{"type":"message.updated","properties":{"sessionID":"ses_1","info":{"id":"msg_a","sessionID":"ses_1","role":"assistant","tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}}}}"#,
        );
        assert!(zero.is_none());
    }

    #[test]
    fn parses_reasoning_snapshots_and_filters_other_part_deltas() {
        let part = parse_event(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_reason","type":"reasoning","messageID":"msg_assistant","text":"先检查布局"}}}"#,
        )
        .unwrap();
        assert!(matches!(
            part,
            AgentUpdate::ReasoningPart {
                session_id,
                part_id,
                text,
            } if session_id == "ses_1"
                && part_id == "prt_reason"
                && text == "先检查布局"
        ));

        let mut filter = EventFilter::default();
        let snapshot = filter
            .project(
                r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_reason","type":"reasoning","messageID":"msg_assistant","text":""}}}"#,
            )
            .unwrap();
        assert!(matches!(
            snapshot,
            AgentUpdate::ReasoningPart { text, .. } if text.is_empty()
        ));
        let reasoning = filter
            .project(
                r#"{"type":"message.part.delta","properties":{"sessionID":"ses_1","messageID":"msg_assistant","partID":"prt_reason","field":"text","delta":"thinking"}}"#,
            )
            .unwrap();
        assert!(matches!(
            reasoning,
            AgentUpdate::ReasoningDelta {
                session_id,
                part_id,
                delta,
            } if session_id == "ses_1" && part_id == "prt_reason" && delta == "thinking"
        ));

        assert!(
            filter
                .project(
                    r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_step","type":"step-start","messageID":"msg_assistant"}}}"#,
                )
                .is_none()
        );
        assert!(
            filter
                .project(
                    r#"{"type":"message.part.delta","properties":{"sessionID":"ses_1","messageID":"msg_assistant","partID":"prt_step","field":"text","delta":"ignored"}}"#,
                )
                .is_none()
        );

        filter
            .project(
                r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_text","type":"text","messageID":"msg_assistant","text":""}}}"#,
            )
            .unwrap();
        let text = filter.project(
            r#"{"type":"message.part.delta","properties":{"sessionID":"ses_1","messageID":"msg_assistant","partID":"prt_text","field":"text","delta":"你好"}}"#,
        );
        assert!(matches!(
            text,
            Some(AgentUpdate::TextDelta {
                session_id,
                part_id,
                delta,
            }) if session_id == "ses_1" && part_id == "prt_text" && delta == "你好"
        ));
    }

    #[test]
    fn buffers_delta_until_reasoning_part_metadata_arrives() {
        let mut filter = EventFilter::default();
        assert!(
            filter
                .project(
                    r#"{"type":"message.part.delta","properties":{"sessionID":"ses_1","messageID":"msg_a","partID":"prt_reason","field":"text","delta":"先"}}"#,
                )
                .is_none()
        );
        assert!(
            filter
                .project(
                    r#"{"type":"message.part.delta","properties":{"sessionID":"ses_1","messageID":"msg_a","partID":"prt_reason","field":"text","delta":"分析"}}"#,
                )
                .is_none()
        );
        let resolved = filter
            .project(
                r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_reason","type":"reasoning","messageID":"msg_a","text":"先"}}}"#,
            )
            .unwrap();
        assert!(matches!(
            resolved,
            AgentUpdate::ReasoningPart {
                part_id,
                ref text,
                ..
            } if part_id == "prt_reason" && text == "先分析"
        ));
        let next = filter
            .project(
                r#"{"type":"message.part.delta","properties":{"sessionID":"ses_1","messageID":"msg_a","partID":"prt_reason","field":"text","delta":"完成"}}"#,
            )
            .unwrap();
        assert!(matches!(
            next,
            AgentUpdate::ReasoningDelta { delta, .. } if delta == "完成"
        ));
    }

    #[test]
    fn merges_pending_deltas_on_unicode_boundaries() {
        assert_eq!(merge_pending_delta("", "思考"), "思考");
        assert_eq!(merge_pending_delta("已经", "经分析"), "已经分析");
        assert_eq!(merge_pending_delta("完成分析", "分析"), "完成分析");
        assert_eq!(merge_pending_delta("a", "bc"), "abc");
    }

    #[test]
    fn projects_tool_cards_and_explicit_user_decisions() {
        let tool = parse_event(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_1","type":"tool","tool":"edit","state":{"status":"completed","title":"Update src/app.ts","output":"Saved"}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            tool,
            AgentUpdate::ToolUpdate {
                name,
                status,
                title,
                detail: Some(detail),
                ..
            } if name == "edit" && status == "completed" && title == "Update src/app.ts" && detail == "Saved"
        ));

        let permission = parse_event(
            r#"{"type":"permission.asked","properties":{"id":"per_1","sessionID":"ses_1","permission":"write_file","patterns":["src/app.ts"],"preview":"--- a/src/app.ts\n+++ b/src/app.ts\n-old\n+new"}}"#,
        )
        .unwrap();
        assert!(matches!(
            permission,
            AgentUpdate::PermissionAsked {
                request_id,
                permission,
                ref patterns,
                ref preview,
                ..
            } if request_id == "per_1"
                && permission == "write_file"
                && patterns == &["src/app.ts"]
                && preview.as_deref().is_some_and(|preview| preview.contains("+new"))
        ));

        let question = parse_event(
            r#"{"type":"question.asked","properties":{"id":"que_1","sessionID":"ses_1","questions":[{"header":"运行目标","question":"选择运行目标","options":[{"label":"Web","description":"浏览器预览"},{"label":"Desktop","description":"桌面应用"}],"multiple":true,"custom":true},{"header":"构建模式","question":"选择模式","options":[{"label":"Debug","description":"调试构建"}],"custom":true}]}}"#,
        )
        .unwrap();
        assert!(matches!(
            question,
            AgentUpdate::QuestionAsked {
                request_id,
                ref questions,
                ..
            } if request_id == "que_1"
                && questions.len() == 2
                && questions[0].multiple
                && questions[0].custom
                && questions[0].options[1].label == "Desktop"
                && questions[1].custom
        ));
    }

    #[test]
    fn projects_completed_todowrite_calls_as_a_plan() {
        let update = parse_event(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_plan","type":"tool","tool":"todowrite","state":{"status":"completed","title":"Update todos","input":{"todos":[{"content":"检查协议","status":"completed"},{"content":"实现面板","status":"in_progress"},{"content":"运行测试","status":"pending"},{"content":"旧方案","status":"cancelled"}]}}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            update,
            AgentUpdate::TodoUpdated {
                session_id,
                part_id,
                todos,
            } if session_id == "ses_1"
                && part_id == "prt_plan"
                && todos.len() == 4
                && todos[0].status == AgentTodoStatus::Completed
                && todos[1].status == AgentTodoStatus::InProgress
                && todos[2].status == AgentTodoStatus::Pending
                && todos[3].status == AgentTodoStatus::Cancelled
        ));
    }

    #[test]
    fn plan_updates_require_a_successful_call_and_are_bounded() {
        let running = parse_event(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_plan","type":"tool","tool":"TodoWrite","state":{"status":"running","title":"Update todos","input":{"todos":[{"content":"尚未提交","status":"pending"}]}}}}}"#,
        )
        .unwrap();
        assert!(matches!(running, AgentUpdate::ToolUpdate { .. }));

        let long = "长".repeat(MAX_TODO_CONTENT_CHARS + 50);
        let items = (0..(MAX_TODOS + 10))
            .map(|index| {
                serde_json::json!({
                    "content": if index == 0 { long.clone() } else { format!("任务 {index}") },
                    "status": if index == 0 { "in_progress" } else { "pending" },
                })
            })
            .collect::<Vec<_>>();
        let event = serde_json::json!({
            "type": "message.part.updated",
            "properties": {
                "sessionID": "ses_1",
                "part": {
                    "id": "prt_plan",
                    "type": "tool",
                    "tool": "todowrite",
                    "state": {
                        "status": "completed",
                        "input": { "todos": items }
                    }
                }
            }
        });
        let update = parse_event(&event.to_string()).unwrap();
        let AgentUpdate::TodoUpdated { todos, .. } = update else {
            panic!("completed todowrite must produce a plan update");
        };
        assert_eq!(todos.len(), MAX_TODOS);
        assert_eq!(todos[0].content.chars().count(), MAX_TODO_CONTENT_CHARS);
    }

    #[test]
    fn recognizes_todowrite_name_variants() {
        assert!(is_todo_tool_name("todowrite"));
        assert!(is_todo_tool_name("TodoWrite"));
        assert!(is_todo_tool_name("todo_write"));
        assert!(is_todo_tool_name("todo-write"));
        assert!(!is_todo_tool_name("edit"));
        assert!(!is_todo_tool_name("todowrite_file"));
    }

    #[test]
    fn projects_shell_command_from_tool_input() {
        let running = parse_event(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_bash","type":"tool","tool":"bash","state":{"status":"running","title":"cargo test","input":{"command":"  cargo test --workspace  ","description":"Run tests"}}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            running,
            AgentUpdate::ToolUpdate {
                command: Some(command),
                ..
            } if command == "cargo test --workspace"
        ));

        let completed = parse_event(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_edit","type":"tool","tool":"edit","state":{"status":"completed","title":"Update src/app.ts","output":"Saved","input":{"filePath":"src/app.ts"}}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            completed,
            AgentUpdate::ToolUpdate {
                command: None,
                detail: Some(detail),
                ..
            } if detail == "Saved"
        ));
    }

    #[test]
    fn projects_session_revert_boundaries_from_session_updates() {
        let reverted = parse_event(
            r#"{"type":"session.updated","properties":{"sessionID":"ses_1","info":{"id":"ses_1","agent":"plan","revert":{"messageID":"msg_2"}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            reverted,
            AgentUpdate::SessionUpdated {
                session_id,
                revert_message_id: Some(message_id),
                agent: Some(agent),
                ..
            } if session_id == "ses_1" && message_id == "msg_2"
                && agent == "plan"
        ));

        let restored = parse_event(
            r#"{"type":"session.updated","properties":{"sessionID":"ses_1","info":{"id":"ses_1","revert":null}}}"#,
        )
        .unwrap();
        assert!(matches!(
            restored,
            AgentUpdate::SessionUpdated {
                revert_message_id: None,
                agent: None,
                ..
            }
        ));
    }

    #[test]
    fn projects_goal_metadata_from_session_updates() {
        let active = parse_event(
            r#"{"type":"session.updated","properties":{"sessionID":"ses_1","info":{"id":"ses_1","metadata":{"deveco_goal":{"objective":"完成迁移","status":"active","createdAt":1,"updatedAt":2,"sourceMessageID":null,"reason":null,"agent":"build"}}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            active,
            AgentUpdate::SessionUpdated {
                goal: AgentGoalUpdate::Set(goal),
                ..
            } if goal.objective == "完成迁移"
                && goal.status == crate::AgentGoalStatus::Active
        ));

        let cleared = parse_event(
            r#"{"type":"session.updated","properties":{"sessionID":"ses_1","info":{"id":"ses_1","metadata":{}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            cleared,
            AgentUpdate::SessionUpdated {
                goal: AgentGoalUpdate::Cleared,
                ..
            }
        ));

        let legacy = parse_event(
            r#"{"type":"session.updated","properties":{"sessionID":"ses_1","info":{"id":"ses_1"}}}"#,
        )
        .unwrap();
        assert!(matches!(
            legacy,
            AgentUpdate::SessionUpdated {
                goal: AgentGoalUpdate::Unchanged,
                ..
            }
        ));
    }

    #[test]
    fn emits_session_agent_only_when_the_service_agent_changes() {
        let mut filter = EventFilter::default();
        let first = filter
            .project(
                r#"{"type":"session.updated","properties":{"sessionID":"ses_1","info":{"id":"ses_1","agent":"plan"}}}"#,
            )
            .unwrap();
        assert!(matches!(
            first,
            AgentUpdate::SessionUpdated {
                agent: Some(agent),
                ..
            } if agent == "plan"
        ));

        let repeated = filter
            .project(
                r#"{"type":"session.updated","properties":{"sessionID":"ses_1","info":{"id":"ses_1","agent":"plan"}}}"#,
            )
            .unwrap();
        assert!(matches!(
            repeated,
            AgentUpdate::SessionUpdated { agent: None, .. }
        ));

        let changed = filter
            .project(
                r#"{"type":"session.updated","properties":{"sessionID":"ses_1","info":{"id":"ses_1","agent":"build"}}}"#,
            )
            .unwrap();
        assert!(matches!(
            changed,
            AgentUpdate::SessionUpdated {
                agent: Some(agent),
                ..
            } if agent == "build"
        ));
    }

    #[test]
    fn projects_legacy_compaction_stream_and_completion() {
        let mut filter = EventFilter::default();
        assert!(
            filter
                .project(
                    r#"{"type":"session.updated","properties":{"sessionID":"ses_1","info":{"id":"ses_1","time":{"compacting":1700000000000}}}}"#,
                )
                .is_some_and(|update| matches!(
                    update,
                    AgentUpdate::SessionUpdated {
                        compacting_since: Some(1700000000000),
                        ..
                    }
                ))
        );
        assert!(
            filter
                .project(
                    r#"{"type":"message.updated","properties":{"info":{"id":"msg_summary","sessionID":"ses_1","role":"assistant","summary":true,"tokens":{"input":0,"output":0,"reasoning":0,"cache":{"read":0,"write":0}}}}}"#,
                )
                .is_none()
        );
        let part = filter
            .project(
                r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_summary","messageID":"msg_summary","type":"text","text":"已完成摘要"}}}"#,
            )
            .unwrap();
        assert!(matches!(
            part,
            AgentUpdate::CompactionUpdated {
                ref session_id,
                ref id,
                ref text,
                append: false,
            } if session_id == "ses_1"
                && id.as_deref() == Some("msg_summary")
                && text == "已完成摘要"
        ));
        let delta = filter
            .project(
                r#"{"type":"message.part.delta","properties":{"sessionID":"ses_1","messageID":"msg_summary","partID":"prt_summary","field":"text","delta":"。"}}"#,
            )
            .unwrap();
        assert!(matches!(
            delta,
            AgentUpdate::CompactionUpdated {
                ref id,
                ref text,
                append: true,
                ..
            } if id.as_deref() == Some("msg_summary") && text == "。"
        ));
        let completed = filter
            .project(r#"{"type":"session.compacted","properties":{"sessionID":"ses_1"}}"#)
            .unwrap();
        assert!(matches!(
            completed,
            AgentUpdate::CompactionSettled {
                ref session_id,
                completed: true,
                ..
            } if session_id == "ses_1"
        ));
        assert!(
            filter
                .project(
                    r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_summary","messageID":"msg_summary","type":"text","text":"迟到的快照"}}}"#,
                )
                .is_none()
        );
    }

    #[test]
    fn projects_v2_compaction_events() {
        let started = parse_event(
            r#"{"type":"session.compaction.started","properties":{"sessionID":"ses_1","inputID":"cmp_1","reason":"manual"}}"#,
        )
        .unwrap();
        assert!(matches!(
            started,
            AgentUpdate::CompactionStarted {
                ref session_id,
                ref id,
                manual: true,
            } if session_id == "ses_1" && id.as_deref() == Some("cmp_1")
        ));
        let delta = parse_event(
            r#"{"type":"session.compaction.delta","properties":{"sessionID":"ses_1","text":"摘要片段"}}"#,
        )
        .unwrap();
        assert!(matches!(
            delta,
            AgentUpdate::CompactionUpdated {
                ref text,
                append: true,
                ..
            } if text == "摘要片段"
        ));
        let ended = parse_event(
            r#"{"type":"session.compaction.ended","properties":{"sessionID":"ses_1","text":"完整摘要","reason":"manual"}}"#,
        )
        .unwrap();
        assert!(matches!(
            ended,
            AgentUpdate::CompactionSettled {
                completed: true,
                manual: true,
                summary: Some(ref summary),
                ..
            } if summary == "完整摘要"
        ));
        let failed = parse_event(
            r#"{"type":"session.compaction.failed","properties":{"sessionID":"ses_1","reason":"manual","error":{"message":"额度不足"}}}"#,
        )
        .unwrap();
        assert!(matches!(
            failed,
            AgentUpdate::CompactionSettled {
                completed: false,
                error: Some(ref error),
                ..
            } if error == "额度不足"
        ));
    }

    #[test]
    fn projects_tool_duration_from_state_time() {
        let completed = parse_event(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_bash","type":"tool","tool":"bash","state":{"status":"completed","title":"Build","time":{"start":1700000000000,"end":1700000001200},"input":{"command":"cargo build"},"output":"ok"}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            completed,
            AgentUpdate::ToolUpdate {
                duration_ms: Some(1_200),
                command: Some(command),
                ..
            } if command == "cargo build"
        ));

        let running = parse_event(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_bash","type":"tool","tool":"bash","state":{"status":"running","title":"Build","time":{"start":1700000000000},"input":{"command":"cargo build"}}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            running,
            AgentUpdate::ToolUpdate {
                duration_ms: None,
                ..
            }
        ));

        let reversed = parse_event(
            r#"{"type":"message.part.updated","properties":{"sessionID":"ses_1","part":{"id":"prt_bash","type":"tool","tool":"bash","state":{"status":"completed","title":"Build","time":{"start":1700000002000,"end":1700000001000},"input":{"command":"cargo build"}}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            reversed,
            AgentUpdate::ToolUpdate {
                duration_ms: None,
                ..
            }
        ));
    }

    #[test]
    fn projects_mcp_tools_changed_events() {
        let changed =
            parse_event(r#"{"type":"mcp.tools.changed","properties":{"server":"homegraph"}}"#)
                .unwrap();
        assert!(matches!(
            changed,
            AgentUpdate::McpChanged { server: Some(ref server) } if server == "homegraph"
        ));
        let anonymous = parse_event(r#"{"type":"mcp.tools.changed","properties":{}}"#).unwrap();
        assert!(matches!(
            anonymous,
            AgentUpdate::McpChanged { server: None }
        ));
    }

    #[test]
    fn carries_the_service_error_reference_for_localization() {
        let referenced = parse_event(
            r#"{"type":"session.error","properties":{"sessionID":"ses_1","error":{"name":"UnknownError","data":{"message":"Request failed. Check the logs for details.","ref":"prompt_async_failed"}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            referenced,
            AgentUpdate::SessionError {
                ref session_id,
                ref message,
                ref reference,
            } if session_id.as_deref() == Some("ses_1")
                && message == "Request failed. Check the logs for details."
                && reference.as_deref() == Some("prompt_async_failed")
        ));

        let plain = parse_event(
            r#"{"type":"session.error","properties":{"sessionID":"ses_1","error":{"name":"UnknownError","data":{"message":"额度不足"}}}}"#,
        )
        .unwrap();
        assert!(matches!(
            plain,
            AgentUpdate::SessionError {
                ref message,
                reference: None,
                ..
            } if message == "额度不足"
        ));
    }

    #[test]
    fn server_task_tool_parts_expose_the_child_session_as_subtask() {
        let part = serde_json::json!({
            "type": "tool",
            "tool": "task",
            "state": {
                "status": "completed",
                "input": {
                    "description": "扫描入口",
                    "prompt": "找出项目的入口文件",
                    "subagent_type": "explore"
                },
                "metadata": { "sessionId": "ses_child", "background": false },
                "title": "扫描入口 (@explore subagent)"
            }
        });
        let subtask = tool_subtask(&part).expect("subtask");
        assert_eq!(subtask.session_id.as_deref(), Some("ses_child"));
        assert_eq!(subtask.agent.as_deref(), Some("explore"));
        assert_eq!(subtask.description.as_deref(), Some("扫描入口"));
        assert_eq!(subtask.prompt.as_deref(), Some("找出项目的入口文件"));
        assert!(!subtask.background);
        assert!(tool_subtask(&serde_json::json!({ "tool": "read", "state": {} })).is_none());
    }
}
