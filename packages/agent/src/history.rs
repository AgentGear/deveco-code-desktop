use serde_json::Value;

use crate::events::{
    completed_todos, is_hidden_part, message_token_usage, tool_command, tool_duration_ms,
    tool_subtask,
};
use crate::{
    AgentError, AgentGoal, AgentHistoryItem, AgentTodo, AgentTokenUsage, is_todo_tool_name,
};

const MAX_HISTORY_ITEMS: usize = 200;
const MAX_HISTORY_TEXT_CHARS: usize = 200_000;
const MAX_TOOL_DETAIL_CHARS: usize = 40_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionHistoryProjection {
    pub(crate) items: Vec<AgentHistoryItem>,
    pub(crate) todos: Vec<AgentTodo>,
    pub(crate) revert_message_id: Option<String>,
    pub(crate) agent: Option<String>,
    pub(crate) usage: Option<AgentTokenUsage>,
    pub(crate) goal: Option<AgentGoal>,
}

#[cfg(test)]
pub(crate) fn parse_session_messages(
    value: &Value,
) -> Result<SessionHistoryProjection, AgentError> {
    parse_session_messages_with_revert(value, None)
}

pub(crate) fn parse_session_messages_with_revert(
    value: &Value,
    revert_message_id: Option<&str>,
) -> Result<SessionHistoryProjection, AgentError> {
    let messages = value
        .as_array()
        .or_else(|| value["data"].as_array())
        .map(Vec::as_slice)
        .ok_or_else(|| {
            AgentError::Protocol("session messages response did not contain an array".to_owned())
        })?;
    let mut items = Vec::new();
    let mut todos = Vec::new();
    let mut usage = None;

    for message in messages {
        let role = message["info"]["role"].as_str().unwrap_or_default();
        let reverted = revert_message_id.is_some_and(|boundary| {
            message["info"]["id"]
                .as_str()
                .is_some_and(|message_id| message_id >= boundary)
        });
        let Some(parts) = message["parts"].as_array() else {
            continue;
        };
        match role {
            "user" => {
                let message_id = message["info"]["id"]
                    .as_str()
                    .filter(|id| id.starts_with("msg"))
                    .map(ToOwned::to_owned);
                let mut text = parts
                    .iter()
                    .filter(|part| part["type"] == "text" && !is_hidden_part(part))
                    .filter_map(|part| part["text"].as_str())
                    .filter(|text| !text.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if text.trim().is_empty()
                    && let Some(command) = parts
                        .iter()
                        .filter(|part| part["type"] == "subtask")
                        .filter_map(|part| part["command"].as_str())
                        .map(str::trim)
                        .find(|command| !command.is_empty())
                {
                    text = format!("/{command}");
                }
                let text = truncate_chars(&text, MAX_HISTORY_TEXT_CHARS);
                if !text.is_empty() {
                    push_history_item(
                        &mut items,
                        AgentHistoryItem::User {
                            text,
                            context: Vec::new(),
                            message_id,
                        },
                    );
                }
            }
            "assistant" => {
                let model = message_model_label(&message["info"]);
                if message["info"]["summary"].as_bool() == Some(true) {
                    let text = parts
                        .iter()
                        .filter(|part| part["type"] == "text" && !is_hidden_part(part))
                        .filter_map(|part| part["text"].as_str())
                        .filter(|text| !text.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    if !reverted && !text.trim().is_empty() {
                        push_history_item(
                            &mut items,
                            AgentHistoryItem::Compaction {
                                text: truncate_chars(&text, MAX_HISTORY_TEXT_CHARS),
                                message_id: message["info"]["id"].as_str().map(ToOwned::to_owned),
                            },
                        );
                    }
                    continue;
                }
                if !reverted && let Some(observed) = message_token_usage(&message["info"]) {
                    usage = Some(observed);
                }
                for part in parts {
                    match part["type"].as_str() {
                        Some("text") if !is_hidden_part(part) => {
                            let text = part["text"].as_str().unwrap_or_default();
                            if !text.trim().is_empty() {
                                push_history_item(
                                    &mut items,
                                    AgentHistoryItem::Assistant {
                                        text: truncate_chars(text, MAX_HISTORY_TEXT_CHARS),
                                        part_id: part["id"].as_str().map(ToOwned::to_owned),
                                    },
                                );
                            }
                        }
                        Some("reasoning") if !is_hidden_part(part) => {
                            let text = part["text"].as_str().unwrap_or_default();
                            if !text.trim().is_empty() {
                                push_history_item(
                                    &mut items,
                                    AgentHistoryItem::Reasoning {
                                        text: truncate_chars(text, MAX_HISTORY_TEXT_CHARS),
                                        part_id: part["id"].as_str().map(ToOwned::to_owned),
                                    },
                                );
                            }
                        }
                        Some("tool") => {
                            let name = part["tool"].as_str().unwrap_or("tool");
                            if !reverted
                                && is_todo_tool_name(name)
                                && let Some(latest) = completed_todos(part)
                            {
                                todos = latest;
                                continue;
                            }
                            if let Some(item) = history_tool_item(part, name) {
                                push_history_item(&mut items, item);
                            }
                        }
                        Some("retry") => {
                            let error = &part["error"];
                            let message = error["data"]["message"]
                                .as_str()
                                .or_else(|| error["message"].as_str())
                                .or_else(|| error["data"].as_str())
                                .unwrap_or("模型请求失败")
                                .to_owned();
                            push_history_item(
                                &mut items,
                                AgentHistoryItem::Error {
                                    message,
                                    model: model.clone(),
                                },
                            );
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    Ok(SessionHistoryProjection {
        items,
        todos,
        revert_message_id: None,
        agent: None,
        usage,
        goal: None,
    })
}

fn push_history_item(items: &mut Vec<AgentHistoryItem>, item: AgentHistoryItem) {
    items.push(item);
    if items.len() > MAX_HISTORY_ITEMS {
        items.remove(0);
    }
}

fn history_tool_item(part: &Value, name: &str) -> Option<AgentHistoryItem> {
    let state = &part["state"];
    let status = state["status"].as_str().unwrap_or("pending").to_owned();
    let title = state["title"]
        .as_str()
        .filter(|title| !title.trim().is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| name.to_owned());
    let detail = match status.as_str() {
        "completed" => state["output"]
            .as_str()
            .filter(|text| !text.trim().is_empty()),
        "error" => state["error"]
            .as_str()
            .filter(|text| !text.trim().is_empty()),
        _ => None,
    }
    .map(|text| truncate_chars(text, MAX_TOOL_DETAIL_CHARS));
    Some(AgentHistoryItem::Tool {
        name: name.to_owned(),
        status,
        title: truncate_chars(&title, 500),
        detail,
        command: tool_command(part),
        subtask: tool_subtask(part),
        duration_ms: tool_duration_ms(part),
        part_id: part["id"].as_str().map(ToOwned::to_owned),
    })
}

fn message_model_label(info: &Value) -> Option<String> {
    let provider = info["providerID"]
        .as_str()
        .or_else(|| info["model"]["providerID"].as_str());
    let model = info["modelID"]
        .as_str()
        .or_else(|| info["model"]["modelID"].as_str())
        .or_else(|| info["model"]["id"].as_str());
    match (provider, model) {
        (Some(provider), Some(model)) => Some(format!("{provider} / {model}")),
        (None, Some(model)) => Some(model.to_owned()),
        _ => None,
    }
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut truncated = text
        .chars()
        .take(limit.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::AgentTodoStatus;

    #[test]
    fn replays_roles_tools_errors_and_latest_plan_in_order() {
        let value = json!([
            {
                "info": { "id": "msg_readme", "role": "user" },
                "parts": [
                    { "type": "text", "text": "检查 README" },
                    { "type": "text", "text": "隐藏上下文", "synthetic": true },
                    { "type": "text", "text": "内部注入", "ignored": true }
                ]
            },
            {
                "info": {
                    "role": "assistant",
                    "providerID": "deveco",
                    "modelID": "GLM-5.3"
                },
                "parts": [
                    { "type": "reasoning", "text": "内部推理" },
                    { "type": "reasoning", "text": "忽略的推理", "ignored": true },
                    { "id": "prt_text", "type": "text", "text": "先读取文件。" },
                    { "id": "prt_ignored", "type": "text", "text": "忽略的回复", "ignored": true },
                    {
                        "id": "prt_plan",
                        "type": "tool",
                        "tool": "todowrite",
                        "state": {
                            "status": "completed",
                            "input": { "todos": [
                                { "content": "读取 README", "status": "completed" },
                                { "content": "修复问题", "status": "in_progress" }
                            ] }
                        }
                    },
                    {
                        "id": "prt_bash",
                        "type": "tool",
                        "tool": "bash",
                        "state": {
                            "status": "completed",
                            "title": "运行测试",
                            "input": { "command": "cargo test" },
                            "output": "ok"
                        }
                    },
                    {
                        "id": "prt_read",
                        "type": "tool",
                        "tool": "read",
                        "state": {
                            "status": "error",
                            "title": "读取文件",
                            "input": {},
                            "error": "not found"
                        }
                    },
                    {
                        "type": "retry",
                        "error": { "data": { "message": "上游超时" } }
                    }
                ]
            }
        ]);

        let history = parse_session_messages(&value).unwrap();
        assert_eq!(
            history.items,
            vec![
                AgentHistoryItem::User {
                    text: "检查 README".to_owned(),
                    context: Vec::new(),
                    message_id: Some("msg_readme".to_owned()),
                },
                AgentHistoryItem::Reasoning {
                    text: "内部推理".to_owned(),
                    part_id: None,
                },
                AgentHistoryItem::Assistant {
                    text: "先读取文件。".to_owned(),
                    part_id: Some("prt_text".to_owned()),
                },
                AgentHistoryItem::Tool {
                    name: "bash".to_owned(),
                    status: "completed".to_owned(),
                    title: "运行测试".to_owned(),
                    detail: Some("ok".to_owned()),
                    command: Some("cargo test".to_owned()),
                    subtask: None,
                    duration_ms: None,
                    part_id: Some("prt_bash".to_owned()),
                },
                AgentHistoryItem::Tool {
                    name: "read".to_owned(),
                    status: "error".to_owned(),
                    title: "读取文件".to_owned(),
                    detail: Some("not found".to_owned()),
                    command: None,
                    subtask: None,
                    duration_ms: None,
                    part_id: Some("prt_read".to_owned()),
                },
                AgentHistoryItem::Error {
                    message: "上游超时".to_owned(),
                    model: Some("deveco / GLM-5.3".to_owned()),
                },
            ]
        );
        assert_eq!(
            history.todos,
            vec![
                AgentTodo {
                    content: "读取 README".to_owned(),
                    status: AgentTodoStatus::Completed,
                },
                AgentTodo {
                    content: "修复问题".to_owned(),
                    status: AgentTodoStatus::InProgress,
                },
            ]
        );
    }

    #[test]
    fn projects_summary_assistant_messages_as_compactions() {
        let value = json!([
            {
                "info": {"id": "msg_user", "role": "user"},
                "parts": [{"type": "text", "text": "继续实现"}]
            },
            {
                "info": {
                    "id": "msg_summary",
                    "role": "assistant",
                    "summary": true,
                    "tokens": {"input": 9000, "output": 500}
                },
                "parts": [
                    {"id": "prt_summary", "type": "text", "text": "已完成的改动与后续计划。"}
                ]
            }
        ]);

        let history = parse_session_messages(&value).unwrap();
        assert_eq!(history.items.len(), 2);
        assert_eq!(
            history.items[1],
            AgentHistoryItem::Compaction {
                text: "已完成的改动与后续计划。".to_owned(),
                message_id: Some("msg_summary".to_owned()),
            }
        );
        assert!(history.usage.is_none());
    }

    #[test]
    fn projects_latest_non_reverted_assistant_token_usage() {
        let value = json!([
            {
                "info": { "id": "msg_1", "role": "user" },
                "parts": [{ "type": "text", "text": "hi" }]
            },
            {
                "info": {
                    "id": "msg_2",
                    "role": "assistant",
                    "tokens": {
                        "input": 100,
                        "output": 20,
                        "reasoning": 5,
                        "cache": { "read": 50, "write": 10 }
                    }
                },
                "parts": [{ "type": "text", "text": "first" }]
            },
            {
                "info": {
                    "id": "msg_3",
                    "role": "assistant",
                    "tokens": {
                        "input": 300,
                        "output": 40,
                        "reasoning": 7,
                        "cache": { "read": 150, "write": 20 }
                    }
                },
                "parts": [{ "type": "text", "text": "second" }]
            }
        ]);

        let history = parse_session_messages(&value).unwrap();
        let usage = history.usage.expect("latest assistant usage");
        assert_eq!(usage.input, 300);
        assert_eq!(usage.output, 40);
        assert_eq!(usage.reasoning, 7);
        assert_eq!(usage.cache_read, 150);
        assert_eq!(usage.cache_write, 20);
        assert_eq!(usage.context_tokens(), 510);

        let reverted = parse_session_messages_with_revert(&value, Some("msg_3")).unwrap();
        assert_eq!(
            reverted.usage.map(|usage| usage.context_tokens()),
            Some(180)
        );
    }

    #[test]
    fn rejects_non_array_payloads_and_bounds_large_histories() {
        assert!(parse_session_messages(&json!({ "messages": [] })).is_err());
        assert!(
            parse_session_messages(&json!({ "data": [] }))
                .unwrap()
                .items
                .is_empty()
        );

        let messages = (0..250)
            .map(|index| {
                json!({
                    "info": { "role": "user" },
                    "parts": [{ "type": "text", "text": format!("消息 {index}") }]
                })
            })
            .collect::<Vec<_>>();
        let history = parse_session_messages(&json!(messages)).unwrap();
        assert_eq!(history.items.len(), MAX_HISTORY_ITEMS);
        assert!(matches!(
            history.items.first(),
            Some(AgentHistoryItem::User { text, .. }) if text == "消息 50"
        ));
    }

    #[test]
    fn plan_tools_from_reverted_messages_do_not_replace_the_visible_plan() {
        let value = json!([
            {
                "info": { "id": "msg_1", "role": "user" },
                "parts": [{ "type": "text", "text": "保留的提问" }]
            },
            {
                "info": { "id": "msg_2", "role": "assistant" },
                "parts": [{
                    "type": "tool",
                    "tool": "todowrite",
                    "state": {
                        "status": "completed",
                        "input": { "todos": [
                            { "content": "保留的计划", "status": "in_progress" }
                        ] }
                    }
                }]
            },
            {
                "info": { "id": "msg_3", "role": "user" },
                "parts": [{ "type": "text", "text": "已回退的提问" }]
            },
            {
                "info": { "id": "msg_4", "role": "assistant" },
                "parts": [{
                    "type": "tool",
                    "tool": "todowrite",
                    "state": {
                        "status": "completed",
                        "input": { "todos": [
                            { "content": "已回退的计划", "status": "completed" }
                        ] }
                    }
                }]
            }
        ]);

        let history = parse_session_messages_with_revert(&value, Some("msg_3")).unwrap();
        assert_eq!(history.revert_message_id, None);
        assert_eq!(
            history
                .items
                .iter()
                .filter(|item| matches!(item, AgentHistoryItem::User { .. }))
                .count(),
            2
        );
        assert_eq!(
            history.todos,
            vec![AgentTodo {
                content: "保留的计划".to_owned(),
                status: AgentTodoStatus::InProgress,
            }]
        );
    }

    #[test]
    fn subtask_command_messages_surface_as_slash_invocations() {
        let value = json!([
            {
                "info": { "id": "msg_1", "role": "user" },
                "parts": [{
                    "type": "subtask",
                    "agent": "build",
                    "description": "review changes",
                    "command": "review",
                    "prompt": "Review the uncommitted changes"
                }]
            },
            {
                "info": { "id": "msg_2", "role": "assistant" },
                "parts": [{ "type": "text", "text": "审阅完成" }]
            }
        ]);
        let history = parse_session_messages(&value).unwrap();
        assert_eq!(history.items.len(), 2);
        assert!(matches!(
            &history.items[0],
            AgentHistoryItem::User { text, message_id, .. }
                if text == "/review" && message_id.as_deref() == Some("msg_1")
        ));
    }

    #[test]
    fn replays_tool_execution_duration_from_state_time() {
        let value = json!([{
            "info": { "role": "assistant" },
            "parts": [{
                "id": "prt_bash",
                "type": "tool",
                "tool": "bash",
                "state": {
                    "status": "completed",
                    "title": "Build",
                    "time": { "start": 1_700_000_000_000u64, "end": 1_700_000_012_000u64 },
                    "input": { "command": "cargo build" },
                    "output": "ok"
                }
            }]
        }]);
        let history = parse_session_messages(&value).unwrap();
        assert_eq!(
            history.items,
            vec![AgentHistoryItem::Tool {
                name: "bash".to_owned(),
                status: "completed".to_owned(),
                title: "Build".to_owned(),
                detail: Some("ok".to_owned()),
                command: Some("cargo build".to_owned()),
                subtask: None,
                duration_ms: Some(12_000),
                part_id: Some("prt_bash".to_owned()),
            }]
        );
    }
}
