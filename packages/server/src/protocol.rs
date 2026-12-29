//! JSON projections for sessions, messages, parts and SSE events.
//!
//! Shapes mirror the upstream `deveco-code` HTTP API so the desktop client's
//! replay and SSE projection keep working unchanged.

use serde_json::{Map, Value, json};

use crate::ids::{next_id, now_ms};

pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn project_id(directory: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in directory.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("prj_{hash:016x}")
}

pub fn slug(title: &str) -> String {
    let mut slug = String::new();
    for character in title.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if character.is_alphanumeric() {
            slug.push(character);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.chars().count() >= 40 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_owned();
    if slug.is_empty() {
        next_id("s").replace('_', "-")
    } else {
        slug
    }
}

pub fn new_session(directory: &str, title: &str, agent: &str) -> Value {
    let now = now_ms();
    json!({
        "id": next_id("ses"),
        "slug": slug(title),
        "projectID": project_id(directory),
        "directory": directory,
        "title": title,
        "agent": agent,
        "version": SERVER_VERSION,
        "time": { "created": now, "updated": now },
    })
}

pub fn new_user_message(
    session_id: &str,
    agent: &str,
    provider_id: &str,
    model_id: &str,
    variant: Option<&str>,
) -> Value {
    let now = now_ms();
    let mut model = json!({ "providerID": provider_id, "modelID": model_id });
    if let Some(variant) = variant {
        model["variant"] = json!(variant);
    }
    json!({
        "id": next_id("msg"),
        "sessionID": session_id,
        "role": "user",
        "time": { "created": now },
        "agent": agent,
        "model": model,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn new_assistant_message(
    session_id: &str,
    parent_id: &str,
    provider_id: &str,
    model_id: &str,
    agent: &str,
    directory: &str,
    variant: Option<&str>,
) -> Value {
    let now = now_ms();
    let mut info = json!({
        "id": next_id("msg"),
        "sessionID": session_id,
        "role": "assistant",
        "time": { "created": now },
        "parentID": parent_id,
        "modelID": model_id,
        "providerID": provider_id,
        "mode": agent,
        "agent": agent,
        "path": { "cwd": directory, "root": directory },
        "cost": 0,
        "tokens": {
            "input": 0,
            "output": 0,
            "reasoning": 0,
            "cache": { "read": 0, "write": 0 },
        },
    });
    if let Some(variant) = variant {
        info["variant"] = json!(variant);
    }
    info
}

pub fn text_part(session_id: &str, message_id: &str, text: &str) -> Value {
    let now = now_ms();
    json!({
        "id": next_id("prt"),
        "sessionID": session_id,
        "messageID": message_id,
        "type": "text",
        "text": text,
        "time": { "start": now },
    })
}

pub fn reasoning_part(session_id: &str, message_id: &str) -> Value {
    let now = now_ms();
    json!({
        "id": next_id("prt"),
        "sessionID": session_id,
        "messageID": message_id,
        "type": "reasoning",
        "text": "",
        "time": { "start": now },
    })
}

pub fn step_start_part(session_id: &str, message_id: &str) -> Value {
    json!({
        "id": next_id("prt"),
        "sessionID": session_id,
        "messageID": message_id,
        "type": "step-start",
    })
}

#[allow(clippy::too_many_arguments)]
pub fn step_finish_part(
    session_id: &str,
    message_id: &str,
    reason: &str,
    input: u64,
    output: u64,
    reasoning: u64,
    cache_read: u64,
    cache_write: u64,
) -> Value {
    json!({
        "id": next_id("prt"),
        "sessionID": session_id,
        "messageID": message_id,
        "type": "step-finish",
        "reason": reason,
        "cost": 0,
        "tokens": {
            "input": input,
            "output": output,
            "reasoning": reasoning,
            "cache": { "read": cache_read, "write": cache_write },
        },
    })
}

pub fn tool_part(
    session_id: &str,
    message_id: &str,
    call_id: &str,
    tool: &str,
    state: Value,
) -> Value {
    json!({
        "id": next_id("prt"),
        "sessionID": session_id,
        "messageID": message_id,
        "type": "tool",
        "callID": call_id,
        "tool": tool,
        "state": state,
    })
}

pub fn tool_state_running(input: &Value, title: &str) -> Value {
    json!({
        "status": "running",
        "input": input,
        "title": title,
        "time": { "start": now_ms() },
    })
}

pub fn tool_state_completed(input: &Value, output: &str, title: &str, metadata: Value) -> Value {
    json!({
        "status": "completed",
        "input": input,
        "output": output,
        "title": title,
        "metadata": metadata,
        "time": { "start": now_ms(), "end": now_ms() },
    })
}

pub fn tool_state_error(input: &Value, error: &str, title: &str) -> Value {
    json!({
        "status": "error",
        "input": input,
        "error": error,
        "title": title,
        "time": { "start": now_ms(), "end": now_ms() },
    })
}

pub fn object(entries: impl IntoIterator<Item = (String, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key, value);
    }
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_projection_keeps_camel_case_ids() {
        let session = new_session("/tmp/demo", "Fix the build", "build");
        assert!(session["id"].as_str().unwrap().starts_with("ses_"));
        assert_eq!(session["directory"], "/tmp/demo");
        assert_eq!(session["agent"], "build");
        assert_eq!(session["version"], SERVER_VERSION);
        assert!(session["projectID"].as_str().unwrap().starts_with("prj_"));
        assert!(session["time"]["updated"].as_u64().unwrap() > 0);
    }

    #[test]
    fn assistant_message_starts_with_zero_usage() {
        let message = new_assistant_message(
            "ses_1",
            "msg_1",
            "deepseek",
            "deepseek-v4",
            "build",
            "/tmp/demo",
            Some("max"),
        );
        assert_eq!(message["role"], "assistant");
        assert_eq!(message["parentID"], "msg_1");
        assert_eq!(message["providerID"], "deepseek");
        assert_eq!(message["modelID"], "deepseek-v4");
        assert_eq!(message["variant"], "max");
        assert_eq!(message["tokens"]["input"], 0);
        assert_eq!(message["path"]["cwd"], "/tmp/demo");
    }
}
