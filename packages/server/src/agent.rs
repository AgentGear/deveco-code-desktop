use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::ids::{next_id, now_ms};
use crate::llm::{self, LlmEvent};
use crate::prompts;
use crate::protocol;
use crate::providers;
use crate::state::AppState;
use crate::tools;

const MAX_STEPS: usize = 80;
const MAX_GOAL_ROUNDS: usize = 40;
const MAX_HISTORY_MESSAGES: usize = 160;
const MAX_MESSAGE_CHARS: usize = 40_000;
const MAX_TOOL_OUTPUT_CHARS: usize = 12_000;
const MAX_AGENTS_MD_CHARS: usize = 12_000;

pub struct UserPrompt {
    pub text: String,
    pub parts: Option<Vec<Value>>,
    pub message_id: Option<String>,
    pub model: Option<(String, String)>,
    pub variant: Option<String>,
    pub agent: String,
}

pub struct GoalSeed {
    pub objective: String,
    pub command: String,
    pub agent: String,
}

#[derive(Default, Clone)]
struct ToolAcc {
    id: Option<String>,
    name: String,
    arguments: String,
}

#[derive(Default)]
struct Usage {
    input: u64,
    output: u64,
    reasoning: u64,
    cache_read: u64,
    cache_write: u64,
}

enum Decision {
    Allow,
    Ask,
    Deny(String),
}

pub fn normalize_mode(mode: &str) -> String {
    match mode.trim().to_ascii_lowercase().as_str() {
        "plan" => "plan".to_owned(),
        "ask" => "ask".to_owned(),
        "debug" => "debug".to_owned(),
        "dfx" => "dfx".to_owned(),
        "explore" => "explore".to_owned(),
        "general" => "general".to_owned(),
        _ => "build".to_owned(),
    }
}

/// Resolve the model chosen for a prompt, falling back to config and catalog defaults.
pub fn resolve_model_choice(
    state: &AppState,
    directory: &Path,
    requested: Option<(String, String)>,
) -> Option<(String, String)> {
    if let Some((provider, model)) = requested
        && !provider.trim().is_empty()
        && !model.trim().is_empty()
    {
        return Some((provider, model));
    }
    let local = providers::load_config(state.config(), directory);
    if let Some(model) = local["model"].as_str()
        && let Some((provider, model)) = model.split_once('/')
        && !provider.trim().is_empty()
        && !model.trim().is_empty()
    {
        return Some((provider.trim().to_owned(), model.trim().to_owned()));
    }
    let response = state.providers_response(directory);
    let defaults = response["default"].as_object()?;
    let auth = state.auth();
    let with_credentials = defaults.iter().find(|(provider, _)| {
        auth.has_credentials(provider)
            || local["provider"][provider.as_str()]["options"]["apiKey"]
                .as_str()
                .is_some_and(|key| !key.trim().is_empty())
    });
    let (provider, model) = with_credentials.or_else(|| defaults.iter().next())?;
    Some((
        provider.clone(),
        model.as_str().unwrap_or_default().to_owned(),
    ))
}

/// Store a user or command message and start the agent thread for the session.
pub fn enqueue_prompt(
    state: &Arc<AppState>,
    session_id: &str,
    directory: &Path,
    prompt: UserPrompt,
    goal: Option<GoalSeed>,
) -> Result<Value, String> {
    let (session_info, existing_model, existing_variant) = {
        let store = state.store();
        let session = store
            .get(session_id)
            .ok_or_else(|| "会话不存在".to_owned())?;
        let model = (
            session.info["model"]["providerID"]
                .as_str()
                .map(ToOwned::to_owned),
            session.info["model"]["modelID"]
                .as_str()
                .map(ToOwned::to_owned),
        );
        let variant = session.info["model"]["variant"]
            .as_str()
            .map(ToOwned::to_owned);
        (session.info.clone(), model, variant)
    };
    let existing = match existing_model {
        (Some(provider), Some(model)) => Some((provider, model)),
        _ => None,
    };
    let (provider_id, model_id) = resolve_model_choice(state, directory, prompt.model.or(existing))
        .ok_or_else(|| "尚未配置可用模型，请先在设置中配置模型提供方与 API Key".to_owned())?;
    let variant = prompt
        .variant
        .or(existing_variant)
        .filter(|variant| !variant.trim().is_empty());
    let mut agent = normalize_mode(if prompt.agent.trim().is_empty() {
        "build"
    } else {
        prompt.agent.as_str()
    });
    // Sticky debug mode: while `/debug` state is active every following prompt
    // is routed to the debug agent until `/debug clear` or `debug_exit`.
    if session_info["metadata"]["deveco_debug"].is_object() {
        agent = "debug".to_owned();
    }
    // `/analyze` and `/profile` run a single DFX pass; remember the mode the
    // session was in so it can be restored when the run finishes.
    let dfx_return_to = (agent == "dfx")
        .then(|| normalize_mode(session_info["agent"].as_str().unwrap_or("build")))
        .filter(|previous| previous != "dfx");

    let mut info = protocol::new_user_message(
        session_id,
        &agent,
        &provider_id,
        &model_id,
        variant.as_deref(),
    );
    if let Some(message_id) = prompt
        .message_id
        .as_deref()
        .map(str::trim)
        .filter(|id| id.starts_with("msg"))
    {
        info["id"] = json!(message_id);
    }
    let message_id = info["id"].as_str().unwrap_or_default().to_owned();
    let text = prompt.text.trim().to_owned();

    let mut parts = Vec::new();
    if let Some(raw_parts) = prompt.parts.filter(|parts| !parts.is_empty()) {
        for mut part in raw_parts {
            if !part.is_object() {
                continue;
            }
            if part.get("id").and_then(Value::as_str).is_none() {
                part["id"] = json!(next_id("prt"));
            }
            part["sessionID"] = json!(session_id);
            part["messageID"] = json!(message_id);
            parts.push(part);
        }
    }
    if parts.is_empty() {
        parts.push(protocol::text_part(session_id, &message_id, &text));
    }

    let session_snapshot = {
        let mut store = state.store();
        let Some(session) = store.get_mut(session_id) else {
            return Err("会话不存在".to_owned());
        };
        session.info["agent"] = json!(agent);
        if let Some(previous) = dfx_return_to.as_deref() {
            ensure_metadata(&mut session.info);
            session.info["metadata"]["deveco_dfx"] = json!({ "returnTo": previous });
        }
        let mut model = json!({ "providerID": provider_id, "modelID": model_id });
        if let Some(variant) = variant.as_deref() {
            model["variant"] = json!(variant);
        }
        session.info["model"] = model;
        if session.info["title"]
            .as_str()
            .is_none_or(|title| title.trim().is_empty() || title == "新对话" || title == "New chat")
        {
            let title = first_line_title(&text);
            if !title.is_empty() {
                session.info["title"] = json!(title);
            }
        }
        if let Some(seed) = goal.as_ref() {
            let now = now_ms();
            ensure_metadata(&mut session.info);
            session.info["metadata"]["deveco_goal"] = json!({
                "objective": seed.objective.trim(),
                "status": "active",
                "createdAt": now,
                "updatedAt": now,
                "sourceMessageID": message_id,
                "reason": Value::Null,
                "agent": normalize_mode(&seed.agent),
                "command": seed.command,
            });
        }
        store.add_message(session_id, info.clone(), parts.clone());
        store.touch(session_id);
        let snapshot = store
            .get(session_id)
            .map(|session| session.info.clone())
            .unwrap_or(Value::Null);
        store.persist_quietly();
        snapshot
    };
    let events = state.events();
    events.publish(
        "message.updated",
        json!({ "sessionID": session_id, "info": info }),
    );
    for part in &parts {
        events.publish(
            "message.part.updated",
            json!({ "sessionID": session_id, "part": part }),
        );
    }
    if !session_snapshot.is_null() {
        events.publish(
            "session.updated",
            json!({ "sessionID": session_id, "info": session_snapshot }),
        );
    }
    events.publish(
        "session.status",
        json!({ "sessionID": session_id, "status": { "type": "busy" } }),
    );

    let cancel = state.begin_run(session_id);
    spawn_agent(
        Arc::clone(state),
        session_id.to_owned(),
        Arc::clone(&cancel),
    );
    Ok(json!({ "info": info, "parts": parts }))
}

pub fn spawn_agent(state: Arc<AppState>, session_id: String, cancel: Arc<AtomicBool>) {
    let _ = std::thread::Builder::new()
        .name("deveco-agent".to_owned())
        .spawn(move || {
            let result = run_session(&state, &session_id, &cancel);
            restore_dfx_mode(&state, &session_id);
            let cancelled = cancel.load(Ordering::SeqCst);
            if let Err(error) = &result
                && !cancelled
            {
                append_retry_part(&state, &session_id, error);
            }
            if let Err(error) = state.store().persist() {
                eprintln!("deveco-server: failed to persist session: {error}");
            }
            state.finish_run(&session_id, &cancel);
            if cancelled {
                return;
            }
            let events = state.events();
            if let Err(error) = result {
                events.publish(
                    "session.error",
                    json!({
                        "sessionID": session_id,
                        "error": { "name": "UnknownError", "data": { "message": error } },
                    }),
                );
            }
            events.publish(
                "session.status",
                json!({ "sessionID": session_id, "status": { "type": "idle" } }),
            );
            events.publish("session.idle", json!({ "sessionID": session_id }));
        });
}

fn first_line_title(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    line.chars().take(40).collect()
}

/// `/analyze` and `/profile` run one DFX pass inside the session; when the run
/// ends the session returns to the mode it had before (`metadata.deveco_dfx`).
fn restore_dfx_mode(state: &AppState, session_id: &str) {
    let snapshot = {
        let mut store = state.store();
        let snapshot = {
            let Some(session) = store.get_mut(session_id) else {
                return;
            };
            let Some(return_to) = session.info["metadata"]["deveco_dfx"]["returnTo"]
                .as_str()
                .map(ToOwned::to_owned)
            else {
                return;
            };
            let restored = normalize_mode(&return_to);
            session.info["agent"] = json!(restored);
            if let Some(metadata) = session.info["metadata"].as_object_mut() {
                metadata.remove("deveco_dfx");
            }
            session.info.clone()
        };
        store.touch(session_id);
        store.persist_quietly();
        snapshot
    };
    state.events().publish(
        "session.updated",
        json!({ "sessionID": session_id, "info": snapshot }),
    );
}

fn ensure_metadata(info: &mut Value) {
    if !info["metadata"].is_object() {
        info["metadata"] = json!({});
    }
}

fn append_retry_part(state: &AppState, session_id: &str, error: &str) {
    let mut store = state.store();
    let Some(session) = store.get_mut(session_id) else {
        return;
    };
    let Some(message) = session
        .messages
        .iter_mut()
        .rev()
        .find(|message| message.info["role"].as_str() == Some("assistant"))
    else {
        return;
    };
    let message_id = message.info["id"].as_str().unwrap_or_default().to_owned();
    let part = json!({
        "id": next_id("prt"),
        "sessionID": session_id,
        "messageID": message_id,
        "type": "retry",
        "error": { "name": "UnknownError", "data": { "message": error } },
    });
    message.parts.push(part);
}

fn session_info(state: &AppState, session_id: &str) -> Result<Value, String> {
    let store = state.store();
    store
        .get(session_id)
        .map(|session| session.info.clone())
        .ok_or_else(|| "会话不存在".to_owned())
}

fn run_session(state: &AppState, session_id: &str, cancel: &AtomicBool) -> Result<(), String> {
    let info = session_info(state, session_id)?;
    let project_directory = PathBuf::from(info["directory"].as_str().unwrap_or_default());
    let provider_id = info["model"]["providerID"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "当前会话没有选择模型".to_owned())?
        .to_owned();
    let model_id = info["model"]["modelID"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "当前会话没有选择模型".to_owned())?
        .to_owned();
    let variant = info["model"]["variant"]
        .as_str()
        .filter(|variant| !variant.trim().is_empty())
        .map(ToOwned::to_owned);
    let resolved = state
        .resolve_model(&project_directory, session_id, &provider_id, &model_id)
        .map_err(|error| format!("模型配置不可用：{error}"))?;

    let mut steps = 0usize;
    let mut goal_rounds = 0usize;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        // Tools such as `plan_enter` / `debug_exit` can change the session
        // agent mid-run; always follow the session's current mode.
        let agent = session_info(state, session_id)
            .map(|info| normalize_mode(info["agent"].as_str().unwrap_or("build")))
            .unwrap_or_else(|_| "build".to_owned());
        // `switch_cwd` retargets the session's working directory; re-read it
        // before every model step so prompts, MCP servers and tools follow.
        let directory =
            session_work_directory(state, session_id).unwrap_or_else(|| project_directory.clone());
        steps += 1;
        if steps > MAX_STEPS {
            return Err("工具调用轮数过多，已停止处理".to_owned());
        }
        let goal = session_goal(state, session_id);
        let messages = build_llm_messages(state, session_id);
        let previous_agent = last_assistant_agent(state, session_id);
        let system = build_system_prompt(
            state,
            &directory,
            &agent,
            &provider_id,
            &model_id,
            previous_agent.as_deref(),
            goal.as_ref(),
        );
        let mut tools = tool_definitions(
            &agent,
            goal.as_ref()
                .is_some_and(|goal| matches!(goal["status"].as_str(), Some("active" | "paused"))),
        );
        tools.extend(state.mcp_tool_definitions(&directory));
        let last_user_id =
            last_user_message_id(state, session_id).unwrap_or_else(|| next_id("msg"));

        let mut assistant_info = protocol::new_assistant_message(
            session_id,
            &last_user_id,
            &provider_id,
            &model_id,
            &agent,
            &directory.to_string_lossy(),
            variant.as_deref(),
        );
        if agent == "debug"
            && let Some(display) = session_debug_display_mode(state, session_id)
        {
            assistant_info["mode"] = json!(display);
        }
        let assistant_id = assistant_info["id"].as_str().unwrap_or_default().to_owned();
        {
            let mut store = state.store();
            store.add_message(session_id, assistant_info.clone(), Vec::new());
        }
        state.events().publish(
            "message.updated",
            json!({ "sessionID": session_id, "info": assistant_info }),
        );
        let step_start = protocol::step_start_part(session_id, &assistant_id);
        {
            let mut store = state.store();
            store.append_part(session_id, &assistant_id, step_start.clone());
        }
        state.events().publish(
            "message.part.updated",
            json!({ "sessionID": session_id, "part": step_start }),
        );

        let mut text_part: Option<(String, String)> = None;
        let mut reasoning_part: Option<(String, String)> = None;
        let mut tool_acc: Vec<ToolAcc> = Vec::new();
        let mut usage = Usage::default();
        let mut finish_reason = String::new();

        let stream_result = llm::stream_chat(
            &resolved,
            variant.as_deref(),
            &system,
            &messages,
            &tools,
            &mut |event| {
                if cancel.load(Ordering::SeqCst) {
                    return false;
                }
                match event {
                    LlmEvent::TextDelta(delta) => {
                        push_stream_delta(
                            state,
                            session_id,
                            &assistant_id,
                            &mut text_part,
                            "text",
                            &delta,
                        );
                    }
                    LlmEvent::ReasoningDelta(delta) => {
                        push_stream_delta(
                            state,
                            session_id,
                            &assistant_id,
                            &mut reasoning_part,
                            "reasoning",
                            &delta,
                        );
                    }
                    LlmEvent::ToolCall {
                        index,
                        id,
                        name,
                        arguments,
                    } => {
                        while tool_acc.len() <= index {
                            tool_acc.push(ToolAcc::default());
                        }
                        let slot = &mut tool_acc[index];
                        if let Some(id) = id.filter(|id| !id.trim().is_empty()) {
                            slot.id = Some(id);
                        }
                        if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
                            slot.name = name;
                        }
                        if let Some(arguments) = arguments {
                            slot.arguments.push_str(&arguments);
                        }
                    }
                    LlmEvent::Usage {
                        input,
                        output,
                        reasoning,
                        cache_read,
                        cache_write,
                    } => {
                        if input > 0 {
                            usage.input = input;
                        }
                        if output > 0 {
                            usage.output = output;
                        }
                        if reasoning > 0 {
                            usage.reasoning = reasoning;
                        }
                        if cache_read > 0 {
                            usage.cache_read = cache_read;
                        }
                        if cache_write > 0 {
                            usage.cache_write = cache_write;
                        }
                    }
                    LlmEvent::Finish { reason } => {
                        if !reason.is_empty() {
                            finish_reason = reason;
                        }
                    }
                }
                true
            },
        );
        if let Some((part_id, _)) = &text_part {
            finalize_text_part(state, session_id, &assistant_id, part_id);
        }
        if let Some((part_id, _)) = &reasoning_part {
            finalize_text_part(state, session_id, &assistant_id, part_id);
        }
        stream_result?;
        if finish_reason.is_empty() {
            finish_reason = if tool_acc.is_empty() {
                "stop".to_owned()
            } else {
                "tool_calls".to_owned()
            };
        }
        update_assistant_usage(state, session_id, &assistant_id, &usage);
        let step_finish = protocol::step_finish_part(
            session_id,
            &assistant_id,
            &finish_reason,
            usage.input,
            usage.output,
            usage.reasoning,
            usage.cache_read,
            usage.cache_write,
        );
        {
            let mut store = state.store();
            store.append_part(session_id, &assistant_id, step_finish.clone());
        }
        state.events().publish(
            "message.part.updated",
            json!({ "sessionID": session_id, "part": step_finish }),
        );
        let _ = state.store().persist();

        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        tool_acc.retain(|call| !call.name.trim().is_empty() || !call.arguments.trim().is_empty());
        if tool_acc.is_empty() {
            if let Some(goal) = session_goal(state, session_id)
                && goal["status"].as_str() == Some("active")
            {
                goal_rounds += 1;
                if goal_rounds > MAX_GOAL_ROUNDS {
                    set_goal_status(
                        state,
                        session_id,
                        "paused",
                        Some("达到最大自动续跑轮次，目标已暂停"),
                    );
                    return Ok(());
                }
                let objective = goal["objective"].as_str().unwrap_or_default().to_owned();
                append_continuation_user_message(
                    state,
                    session_id,
                    &agent,
                    &provider_id,
                    &model_id,
                    variant.as_deref(),
                    &goal_continuation_prompt(&objective),
                );
                continue;
            }
            return Ok(());
        }
        for call in tool_acc {
            if cancel.load(Ordering::SeqCst) {
                return Ok(());
            }
            let directory = session_work_directory(state, session_id)
                .unwrap_or_else(|| project_directory.clone());
            execute_tool_call(
                state,
                session_id,
                &directory,
                &assistant_id,
                &agent,
                &call,
                cancel,
            );
        }
        let _ = state.store().persist();
    }
}

/// Working directory of a session: an explicit `switch_cwd` target stored in
/// `metadata.deveco_cwd`, otherwise the session's project directory.
fn session_work_directory(state: &AppState, session_id: &str) -> Option<PathBuf> {
    let store = state.store();
    let session = store.get(session_id)?;
    let cwd = session.info["metadata"]["deveco_cwd"]
        .as_str()
        .map(str::trim)
        .filter(|cwd| !cwd.is_empty())?;
    let path = PathBuf::from(cwd);
    path.is_dir().then_some(path)
}

fn append_continuation_user_message(
    state: &AppState,
    session_id: &str,
    agent: &str,
    provider_id: &str,
    model_id: &str,
    variant: Option<&str>,
    text: &str,
) {
    let info = protocol::new_user_message(session_id, agent, provider_id, model_id, variant);
    let message_id = info["id"].as_str().unwrap_or_default().to_owned();
    let mut part = protocol::text_part(session_id, &message_id, text);
    part["synthetic"] = json!(true);
    let mut store = state.store();
    store.add_message(session_id, info, vec![part]);
    store.touch(session_id);
}

/// Subagent types the `task` tool can delegate to.
const TASK_SUBAGENTS: [&str; 3] = ["explore", "general", "dfx"];

/// `task`: run a subagent (`explore` / `general` / `dfx`) in its own hidden
/// child session and hand its final answer back to the parent model. The child
/// session is excluded from `Store::list` (it carries `metadata.deveco_subtask`)
/// but stays addressable by id so the desktop client can open the subtask.
fn run_task(
    state: &AppState,
    parent_session_id: &str,
    directory: &Path,
    input: &Value,
    cancel: &AtomicBool,
) -> Result<tools::ToolOutcome, String> {
    let subagent = input["subagent_type"]
        .as_str()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !TASK_SUBAGENTS.contains(&subagent.as_str()) {
        return Err(format!(
            "Unknown agent type: {subagent} is not a valid agent type"
        ));
    }
    if input["background"].as_bool() == Some(true) {
        return Err(
            "Background subagents are not supported; run the task in the foreground".to_owned(),
        );
    }
    let prompt = input["prompt"]
        .as_str()
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .ok_or_else(|| "prompt is required".to_owned())?;
    let description = input["description"]
        .as_str()
        .map(str::trim)
        .filter(|description| !description.is_empty())
        .unwrap_or("Task")
        .to_owned();
    let parent = session_info(state, parent_session_id)?;
    let model = parent["model"].clone();
    let provider_id = model["providerID"].as_str().unwrap_or_default().to_owned();
    let model_id = model["modelID"].as_str().unwrap_or_default().to_owned();
    if provider_id.is_empty() || model_id.is_empty() {
        return Err("父会话没有可用模型".to_owned());
    }
    let variant = model["variant"].as_str().map(ToOwned::to_owned);
    // `task_id` resumes an earlier subtask of this session; otherwise open a fresh child.
    let existing = input["task_id"]
        .as_str()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .and_then(|id| {
            let store = state.store();
            let session = store.get(id)?;
            (session.info["metadata"]["deveco_subtask"]["parent"].as_str()
                == Some(parent_session_id))
            .then(|| id.to_owned())
        });
    let child_id = match existing {
        Some(id) => id,
        None => {
            let mut info =
                protocol::new_session(&directory.to_string_lossy(), &description, &subagent);
            info["parentID"] = json!(parent_session_id);
            info["model"] = model.clone();
            info["metadata"] = json!({
                "deveco_subtask": {
                    "parent": parent_session_id,
                    "agent": subagent,
                    "description": description,
                }
            });
            let id = info["id"].as_str().unwrap_or_default().to_owned();
            let mut store = state.store();
            store.insert_session(info);
            id
        }
    };
    append_task_message(
        state,
        &child_id,
        &subagent,
        &provider_id,
        &model_id,
        variant.as_deref(),
        prompt,
    );
    let result = run_session(state, &child_id, cancel);
    let _ = state.store().persist();
    let title = tools::task_title(input);
    match result {
        Ok(()) => {
            let reply = last_assistant_text(state, &child_id)
                .unwrap_or_else(|| "(子代理没有返回文本)".to_owned());
            Ok(tools::ToolOutcome {
                title,
                output: format!(
                    "<task id=\"{child_id}\" state=\"completed\">\n<task_result>\n{reply}\n</task_result>\n</task>"
                ),
                metadata: json!({ "sessionId": child_id, "background": false }),
            })
        }
        Err(error) => Err(format!("子代理执行失败：{error}")),
    }
}

fn append_task_message(
    state: &AppState,
    session_id: &str,
    agent: &str,
    provider_id: &str,
    model_id: &str,
    variant: Option<&str>,
    text: &str,
) {
    let info = protocol::new_user_message(session_id, agent, provider_id, model_id, variant);
    let message_id = info["id"].as_str().unwrap_or_default().to_owned();
    let part = protocol::text_part(session_id, &message_id, text);
    let mut store = state.store();
    store.add_message(session_id, info, vec![part]);
    store.touch(session_id);
}

/// Final visible text of the last assistant message in a session.
fn last_assistant_text(state: &AppState, session_id: &str) -> Option<String> {
    let store = state.store();
    let session = store.get(session_id)?;
    let message = session
        .messages
        .iter()
        .rev()
        .find(|message| message.info["role"].as_str() == Some("assistant"))?;
    let text = message
        .parts
        .iter()
        .filter(|part| part["type"].as_str() == Some("text") && !hidden_part(part))
        .filter_map(|part| part["text"].as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    (!text.is_empty()).then_some(text)
}

fn last_user_message_id(state: &AppState, session_id: &str) -> Option<String> {
    let store = state.store();
    let session = store.get(session_id)?;
    session
        .messages
        .iter()
        .rev()
        .find(|message| message.info["role"].as_str() == Some("user"))
        .and_then(|message| message.info["id"].as_str())
        .map(ToOwned::to_owned)
}

fn push_stream_delta(
    state: &AppState,
    session_id: &str,
    assistant_id: &str,
    part: &mut Option<(String, String)>,
    kind: &str,
    delta: &str,
) {
    let part_id = match part {
        Some((part_id, _)) => part_id.clone(),
        None => {
            let created = if kind == "reasoning" {
                protocol::reasoning_part(session_id, assistant_id)
            } else {
                protocol::text_part(session_id, assistant_id, "")
            };
            let part_id = created["id"].as_str().unwrap_or_default().to_owned();
            {
                let mut store = state.store();
                store.append_part(session_id, assistant_id, created.clone());
            }
            state.events().publish(
                "message.part.updated",
                json!({ "sessionID": session_id, "part": created }),
            );
            *part = Some((part_id.clone(), String::new()));
            part_id
        }
    };
    if let Some((_, text)) = part.as_mut() {
        text.push_str(delta);
    }
    {
        let mut store = state.store();
        if let Some(value) = store.find_part_mut(session_id, assistant_id, &part_id) {
            let current = value["text"].as_str().unwrap_or_default().to_owned();
            value["text"] = json!(format!("{current}{delta}"));
        }
    }
    state.events().publish(
        "message.part.delta",
        json!({
            "sessionID": session_id,
            "messageID": assistant_id,
            "partID": part_id,
            "field": "text",
            "delta": delta,
        }),
    );
}

fn finalize_text_part(state: &AppState, session_id: &str, assistant_id: &str, part_id: &str) {
    let part = {
        let mut store = state.store();
        let Some(value) = store.find_part_mut(session_id, assistant_id, part_id) else {
            return;
        };
        if !value["time"].is_object() {
            value["time"] = json!({});
        }
        value["time"]["end"] = json!(now_ms());
        value.clone()
    };
    state.events().publish(
        "message.part.updated",
        json!({ "sessionID": session_id, "part": part }),
    );
}

fn update_assistant_usage(state: &AppState, session_id: &str, assistant_id: &str, usage: &Usage) {
    let info = {
        let mut store = state.store();
        let Some(session) = store.get_mut(session_id) else {
            return;
        };
        let Some(message) = session.message_mut(assistant_id) else {
            return;
        };
        message.info["tokens"] = json!({
            "input": usage.input,
            "output": usage.output,
            "reasoning": usage.reasoning,
            "cache": { "read": usage.cache_read, "write": usage.cache_write },
        });
        if !message.info["time"].is_object() {
            message.info["time"] = json!({});
        }
        message.info["time"]["completed"] = json!(now_ms());
        message.info.clone()
    };
    state.events().publish(
        "message.updated",
        json!({ "sessionID": session_id, "info": info }),
    );
}

fn session_goal(state: &AppState, session_id: &str) -> Option<Value> {
    let store = state.store();
    let session = store.get(session_id)?;
    let goal = session.info.get("metadata")?.get("deveco_goal")?;
    goal.is_object().then(|| goal.clone())
}

fn set_goal_status(
    state: &AppState,
    session_id: &str,
    status: &str,
    reason: Option<&str>,
) -> Option<Value> {
    let (goal, info) = {
        let mut store = state.store();
        let session = store.get_mut(session_id)?;
        ensure_metadata(&mut session.info);
        let goal = session.info["metadata"]["deveco_goal"].as_object_mut()?;
        goal.insert("status".to_owned(), json!(status));
        goal.insert("updatedAt".to_owned(), json!(now_ms()));
        goal.insert(
            "reason".to_owned(),
            reason.map_or(Value::Null, |reason| json!(reason)),
        );
        let goal = Value::Object(goal.clone());
        let info = session.info.clone();
        (goal, info)
    };
    publish_session_updated(state, session_id, info);
    state.store().persist_quietly();
    Some(goal)
}

fn publish_session_updated(state: &AppState, session_id: &str, info: Value) -> Option<()> {
    state.events().publish(
        "session.updated",
        json!({ "sessionID": session_id, "info": info }),
    );
    Some(())
}

fn clear_goal(state: &AppState, session_id: &str) {
    let info = {
        let mut store = state.store();
        let Some(session) = store.get_mut(session_id) else {
            return;
        };
        ensure_metadata(&mut session.info);
        if let Some(metadata) = session.info["metadata"].as_object_mut() {
            metadata.remove("deveco_goal");
        }
        let info = session.info.clone();
        store.touch(session_id);
        store.persist_quietly();
        info
    };
    publish_session_updated(state, session_id, info);
}

/// `debug_exit` tool: leave the sticky debug agent and restore the mode the
/// session was in before `/debug` was entered.
fn apply_debug_exit(state: &AppState, session_id: &str, agent_mode: &str) -> tools::ToolOutcome {
    if normalize_mode(agent_mode) != "debug" {
        return tools::ToolOutcome {
            title: "Debug mode unchanged".to_owned(),
            output: "This tool is only available to the debug agent. Debug mode was not changed."
                .to_owned(),
            metadata: json!({}),
        };
    }
    let cleared = {
        let mut store = state.store();
        let Some(session) = store.get_mut(session_id) else {
            return tools::ToolOutcome {
                title: "Debug mode already inactive".to_owned(),
                output: "Debug mode is already inactive. Reply with a brief confirmation only."
                    .to_owned(),
                metadata: json!({}),
            };
        };
        let debug = session
            .info
            .get("metadata")
            .and_then(|metadata| metadata.get("deveco_debug"))
            .and_then(Value::as_object)
            .cloned();
        let Some(debug) = debug else {
            return tools::ToolOutcome {
                title: "Debug mode already inactive".to_owned(),
                output: "Debug mode is already inactive. Reply with a brief confirmation only."
                    .to_owned(),
                metadata: json!({}),
            };
        };
        let restore = debug
            .get("mode")
            .and_then(Value::as_str)
            .map(normalize_mode)
            .unwrap_or_else(|| "build".to_owned());
        ensure_metadata(&mut session.info);
        if let Some(metadata) = session.info["metadata"].as_object_mut() {
            metadata.remove("deveco_debug");
        }
        session.info["agent"] = json!(restore);
        let info = session.info.clone();
        store.touch(session_id);
        store.persist_quietly();
        Some(info)
    };
    if let Some(info) = cleared {
        publish_session_updated(state, session_id, info);
    }
    tools::ToolOutcome {
        title: "Exited debug mode".to_owned(),
        output: "Debug mode exited. Do not continue debugging or call more tools in this turn. Reply with a brief confirmation only."
            .to_owned(),
        metadata: json!({}),
    }
}

/// `plan_enter` tool: the permission gate has already been resolved by the
/// caller. Switch the session to the plan agent and queue the synthetic
/// message that starts planning, mirroring upstream `switchSessionAgent`.
fn apply_plan_enter(
    state: &AppState,
    session_id: &str,
    directory: &Path,
    agent_mode: &str,
) -> tools::ToolOutcome {
    if normalize_mode(agent_mode) != "build" {
        return tools::ToolOutcome {
            title: "Plan mode unchanged".to_owned(),
            output:
                "plan_enter is only available to the build agent. The current mode was not changed."
                    .to_owned(),
            metadata: json!({}),
        };
    }
    let switched = {
        let mut store = state.store();
        let Some(session) = store.get_mut(session_id) else {
            return tools::ToolOutcome {
                title: "Plan mode unchanged".to_owned(),
                output: "Session not found; plan mode was not entered.".to_owned(),
                metadata: json!({}),
            };
        };
        let plan = tools::session_plan_path(directory, &session.info).1;
        session.info["agent"] = json!("plan");
        let model = session.info["model"].clone();
        let info = session.info.clone();
        store.touch(session_id);
        store.persist_quietly();
        (plan, model, info)
    };
    let (plan, model, info) = switched;
    publish_session_updated(state, session_id, info);
    let provider_id = model["providerID"].as_str().unwrap_or_default().to_owned();
    let model_id = model["modelID"].as_str().unwrap_or_default().to_owned();
    let variant = model["variant"].as_str().map(ToOwned::to_owned);
    if !provider_id.is_empty() && !model_id.is_empty() {
        append_continuation_user_message(
            state,
            session_id,
            "plan",
            &provider_id,
            &model_id,
            variant.as_deref(),
            "User has requested to enter plan mode. Switch to plan mode and begin planning.",
        );
    }
    tools::ToolOutcome {
        title: "Switching to plan agent".to_owned(),
        output: format!(
            "Switch to plan mode authorized. A new message has been created to switch you to plan mode. The plan file will be at {plan}. Begin planning."
        ),
        metadata: json!({ "plan": plan, "agent": "plan" }),
    }
}

/// `plan_exit` tool: the plan is complete. The runtime's approval gate is the
/// plan approval card in the client, which switches to build mode and sends
/// the execution prompt once the user approves the plan.
fn apply_plan_exit(
    state: &AppState,
    session_id: &str,
    directory: &Path,
    agent_mode: &str,
) -> tools::ToolOutcome {
    if normalize_mode(agent_mode) != "plan" {
        return tools::ToolOutcome {
            title: "Plan mode unchanged".to_owned(),
            output: "plan_exit is only available in plan mode.".to_owned(),
            metadata: json!({}),
        };
    }
    let plan = {
        let store = state.store();
        store
            .get(session_id)
            .map(|session| tools::session_plan_path(directory, &session.info).1)
            .unwrap_or_else(|| ".deveco/plans/plan.md".to_owned())
    };
    tools::ToolOutcome {
        title: "Plan ready for approval".to_owned(),
        output: format!(
            "The plan at {plan} is ready. The client now shows the plan approval card; the session stays in plan mode until the user approves, then switches to build mode and executes the plan. Do not call more tools. Reply with a brief summary of the plan for the user."
        ),
        metadata: json!({ "plan": plan, "agent": "plan", "awaitingApproval": true }),
    }
}

/// While debug mode is active the assistant message keeps showing the mode the
/// user entered `/debug` from (upstream `resolveAssistantDisplayMode`).
fn session_debug_display_mode(state: &AppState, session_id: &str) -> Option<String> {
    let store = state.store();
    let session = store.get(session_id)?;
    session
        .info
        .get("metadata")?
        .get("deveco_debug")?
        .get("mode")?
        .as_str()
        .map(normalize_mode)
}

fn apply_update_goal(state: &AppState, session_id: &str, input: &Value) -> String {
    let status = input["status"].as_str().unwrap_or_default();
    let reason = input["reason"].as_str();
    let Some(goal) = session_goal(state, session_id) else {
        return "No goal exists for this session.".to_owned();
    };
    match status {
        "active" => {
            if goal["status"].as_str() == Some("active") {
                return "The goal is already active.".to_owned();
            }
            if goal["status"].as_str() == Some("complete") {
                return "The goal is already complete. Start a new goal with the loop command to continue.".to_owned();
            }
            set_goal_status(state, session_id, "active", None);
            goal_continuation_prompt(goal["objective"].as_str().unwrap_or_default())
        }
        "complete" | "paused" => {
            set_goal_status(state, session_id, status, reason);
            format!("Goal marked {status}.")
        }
        "cleared" => {
            clear_goal(state, session_id);
            "The goal was discarded. Do not continue working toward it.".to_owned()
        }
        _ => "Invalid goal status. Use active, complete, paused or cleared.".to_owned(),
    }
}

fn finalize_tool_state(
    state: &AppState,
    session_id: &str,
    assistant_id: &str,
    part_id: &str,
    new_state: Value,
) {
    let part = {
        let mut store = state.store();
        let Some(part) = store.find_part_mut(session_id, assistant_id, part_id) else {
            return;
        };
        part["state"] = new_state;
        part.clone()
    };
    state.events().publish(
        "message.part.updated",
        json!({ "sessionID": session_id, "part": part }),
    );
}

fn add_tool_part(
    state: &AppState,
    session_id: &str,
    assistant_id: &str,
    call_id: &str,
    tool: &str,
    tool_state: Value,
) -> String {
    let part = protocol::tool_part(session_id, assistant_id, call_id, tool, tool_state);
    let part_id = part["id"].as_str().unwrap_or_default().to_owned();
    {
        let mut store = state.store();
        store.append_part(session_id, assistant_id, part.clone());
    }
    state.events().publish(
        "message.part.updated",
        json!({ "sessionID": session_id, "part": part }),
    );
    part_id
}

fn execute_tool_call(
    state: &AppState,
    session_id: &str,
    directory: &Path,
    assistant_id: &str,
    agent_mode: &str,
    call: &ToolAcc,
    cancel: &AtomicBool,
) {
    let name = call.name.trim();
    let name = if name.is_empty() { "unknown" } else { name };
    let call_id = call
        .id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| next_id("call"));
    let arguments = call.arguments.trim();
    let input = if arguments.is_empty() {
        json!({})
    } else {
        match serde_json::from_str::<Value>(arguments) {
            Ok(value) if value.is_object() => value,
            Ok(value) => json!({ "value": value }),
            Err(error) => {
                let title = name.to_owned();
                let start = now_ms();
                let tool_part_id = add_tool_part(
                    state,
                    session_id,
                    assistant_id,
                    &call_id,
                    name,
                    json!({
                        "status": "error",
                        "input": {},
                        "title": title,
                        "error": format!("工具参数不是有效 JSON：{error}"),
                        "time": { "start": start, "end": now_ms() },
                    }),
                );
                let _ = tool_part_id;
                return;
            }
        }
    };
    let title = tools::title_for(name, &input, directory);
    let start = now_ms();

    if name == "todowrite" {
        add_tool_part(
            state,
            session_id,
            assistant_id,
            &call_id,
            name,
            json!({
                "status": "completed",
                "input": input,
                "title": title,
                "output": "Updated todo list",
                "metadata": { "todos": input["todos"] },
                "time": { "start": start, "end": now_ms() },
            }),
        );
        return;
    }
    if name == "update_goal" {
        let output = apply_update_goal(state, session_id, &input);
        add_tool_part(
            state,
            session_id,
            assistant_id,
            &call_id,
            name,
            json!({
                "status": "completed",
                "input": input,
                "title": "Update goal",
                "output": output,
                "metadata": { "goal": session_goal(state, session_id) },
                "time": { "start": start, "end": now_ms() },
            }),
        );
        return;
    }
    if name == "question" {
        let questions = input["questions"].as_array().cloned().unwrap_or_default();
        if questions.is_empty() {
            add_tool_part(
                state,
                session_id,
                assistant_id,
                &call_id,
                name,
                json!({
                    "status": "error",
                    "input": input,
                    "title": title,
                    "error": "questions 不能为空",
                    "time": { "start": start, "end": now_ms() },
                }),
            );
            return;
        }
        let part_id = add_tool_part(
            state,
            session_id,
            assistant_id,
            &call_id,
            name,
            json!({
                "status": "pending",
                "input": input,
                "title": title,
                "time": { "start": start },
            }),
        );
        let request_id = next_id("que");
        match state.ask_question(session_id, &request_id, &questions, cancel) {
            Ok(answers) => {
                let output = serde_json::to_string_pretty(&answers).unwrap_or_default();
                finalize_tool_state(
                    state,
                    session_id,
                    assistant_id,
                    &part_id,
                    json!({
                        "status": "completed",
                        "input": input,
                        "title": title,
                        "output": output,
                        "metadata": { "answers": answers },
                        "time": { "start": start, "end": now_ms() },
                    }),
                );
            }
            Err(error) => {
                finalize_tool_state(
                    state,
                    session_id,
                    assistant_id,
                    &part_id,
                    json!({
                        "status": "error",
                        "input": input,
                        "title": title,
                        "error": error,
                        "time": { "start": start, "end": now_ms() },
                    }),
                );
            }
        }
        return;
    }
    if name == "debug_exit" {
        let outcome = apply_debug_exit(state, session_id, agent_mode);
        add_tool_part(
            state,
            session_id,
            assistant_id,
            &call_id,
            name,
            json!({
                "status": "completed",
                "input": input,
                "title": outcome.title,
                "output": outcome.output,
                "metadata": {},
                "time": { "start": start, "end": now_ms() },
            }),
        );
        return;
    }

    let mcp_tool = state.mcp_has_tool(directory, name);
    let spec = if mcp_tool {
        Some(tools::PermissionSpec {
            permission: "mcp",
            patterns: vec![name.to_owned()],
            preview: None,
        })
    } else {
        tools::permission_request(name, &input, directory)
    };
    let info = session_info(state, session_id).unwrap_or(Value::Null);
    let decision = match spec.as_ref() {
        Some(spec) => evaluate_permission(&info, spec, agent_mode),
        None => Decision::Allow,
    };
    match decision {
        Decision::Deny(reason) => {
            add_tool_part(
                state,
                session_id,
                assistant_id,
                &call_id,
                name,
                json!({
                    "status": "error",
                    "input": input,
                    "title": title,
                    "error": reason,
                    "time": { "start": start, "end": now_ms() },
                }),
            );
            return;
        }
        Decision::Ask => {
            let Some(spec) = spec.as_ref() else {
                return;
            };
            let part_id = add_tool_part(
                state,
                session_id,
                assistant_id,
                &call_id,
                name,
                json!({
                    "status": "pending",
                    "input": input,
                    "title": title,
                    "time": { "start": start },
                }),
            );
            let request_id = next_id("per");
            let reply = state.ask_permission(
                session_id,
                &request_id,
                spec.permission,
                &spec.patterns,
                spec.preview.as_deref(),
                cancel,
            );
            if reply == "reject" || cancel.load(Ordering::SeqCst) {
                finalize_tool_state(
                    state,
                    session_id,
                    assistant_id,
                    &part_id,
                    json!({
                        "status": "error",
                        "input": input,
                        "title": title,
                        "error": if cancel.load(Ordering::SeqCst) { "已中断" } else { "用户拒绝了权限请求" },
                        "time": { "start": start, "end": now_ms() },
                    }),
                );
                return;
            }
            if reply == "always" {
                add_always_permission(state, session_id, spec.permission);
            }
            finalize_tool_state(
                state,
                session_id,
                assistant_id,
                &part_id,
                json!({
                    "status": "running",
                    "input": input,
                    "title": title,
                    "time": { "start": start },
                }),
            );
        }
        Decision::Allow => {
            add_tool_part(
                state,
                session_id,
                assistant_id,
                &call_id,
                name,
                json!({
                    "status": "running",
                    "input": input,
                    "title": title,
                    "time": { "start": start },
                }),
            );
        }
    }
    // Locate the tool part created above so its final state replaces the running state.
    let part_id = {
        let store = state.store();
        store
            .get(session_id)
            .and_then(|session| session.message(assistant_id))
            .and_then(|message| {
                message.parts.iter().rev().find_map(|part| {
                    (part["type"].as_str() == Some("tool")
                        && part["callID"].as_str() == Some(call_id.as_str()))
                    .then(|| part["id"].as_str().unwrap_or_default().to_owned())
                })
            })
    };
    let Some(part_id) = part_id else {
        return;
    };
    let executed = if mcp_tool {
        state
            .mcp_call_tool(directory, name, &input)
            .map(|output| tools::ToolOutcome {
                title: title.clone(),
                output,
                metadata: json!({ "mcp": { "tool": name } }),
            })
    } else if name == "plan_enter" {
        Ok(apply_plan_enter(state, session_id, directory, agent_mode))
    } else if name == "plan_exit" {
        Ok(apply_plan_exit(state, session_id, directory, agent_mode))
    } else if name == "task" {
        run_task(state, session_id, directory, &input, cancel)
    } else {
        let last_user = last_user_message_id(state, session_id);
        let context = tools::ToolContext {
            state: Some(state),
            session_id,
            agent: agent_mode,
            last_user_message_id: last_user.as_deref(),
        };
        tools::execute_with_context(name, &input, directory, &context)
    };
    match executed {
        Ok(outcome) => {
            let status = if cancel.load(Ordering::SeqCst) {
                json!({
                    "status": "error",
                    "input": input,
                    "title": outcome.title,
                    "error": "已中断",
                    "time": { "start": start, "end": now_ms() },
                })
            } else {
                json!({
                    "status": "completed",
                    "input": input,
                    "title": outcome.title,
                    "output": outcome.output,
                    "metadata": outcome.metadata,
                    "time": { "start": start, "end": now_ms() },
                })
            };
            finalize_tool_state(state, session_id, assistant_id, &part_id, status);
        }
        Err(error) => {
            finalize_tool_state(
                state,
                session_id,
                assistant_id,
                &part_id,
                json!({
                    "status": "error",
                    "input": input,
                    "title": title,
                    "error": error,
                    "time": { "start": start, "end": now_ms() },
                }),
            );
        }
    }
}

fn add_always_permission(state: &AppState, session_id: &str, permission: &str) {
    let info = {
        let mut store = state.store();
        let Some(session) = store.get_mut(session_id) else {
            return;
        };
        if !session.info["permission"].is_array() {
            session.info["permission"] = json!([]);
        }
        if let Some(rules) = session.info["permission"].as_array_mut() {
            rules.push(json!({
                "permission": permission,
                "pattern": "*",
                "action": "allow",
            }));
        }
        let info = session.info.clone();
        store.persist_quietly();
        info
    };
    publish_session_updated(state, session_id, info);
}

fn permission_rule_matches(rule_permission: &str, permission: &str) -> bool {
    if rule_permission == "*" || rule_permission == permission {
        return true;
    }
    if rule_permission == "edit" && matches!(permission, "write_file" | "apply_patch") {
        return true;
    }
    false
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            mark = t;
            p += 1;
        } else if let Some(star_index) = star {
            p = star_index + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

fn evaluate_permission(info: &Value, spec: &tools::PermissionSpec, mode: &str) -> Decision {
    if let Some(rules) = info["permission"].as_array() {
        for rule in rules.iter().rev() {
            let Some(permission) = rule["permission"].as_str() else {
                continue;
            };
            if !permission_rule_matches(permission, spec.permission) {
                continue;
            }
            let pattern = rule["pattern"].as_str().unwrap_or("*");
            let matched = pattern == "*"
                || spec
                    .patterns
                    .iter()
                    .any(|candidate| wildcard_match(pattern, candidate));
            if !matched {
                continue;
            }
            match rule["action"].as_str() {
                Some("allow") => return Decision::Allow,
                Some("deny") => {
                    return Decision::Deny(format!(
                        "权限规则拒绝了 {}：{}",
                        spec.permission, pattern
                    ));
                }
                Some("ask") => return Decision::Ask,
                _ => {}
            }
        }
    }
    let mode = normalize_mode(mode);
    // Subagents cannot surface permission prompts (they run inside the parent
    // tool call), so `ask` degrades to `allow` for child sessions — matching
    // upstream where subagents inherit the permissive `"*": "allow"` defaults.
    let subtask = info["metadata"]["deveco_subtask"].is_object();
    let ask = || {
        if subtask {
            Decision::Allow
        } else {
            Decision::Ask
        }
    };
    match spec.permission {
        "read" | "arkts_static_check" | "websearch" | "compare_images" | "ux_truncation_check" => {
            Decision::Allow
        }
        "skill" => {
            if mode == "dfx" && !spec.patterns.iter().all(|name| name == "hmos-dfx-analyzer") {
                Decision::Deny("DFX 模式仅允许加载 hmos-dfx-analyzer 技能".to_owned())
            } else {
                Decision::Allow
            }
        }
        "edit" | "write_file" | "apply_patch" => {
            if mode == "explore" {
                Decision::Deny("Explore 子代理为只读探索，不能修改文件".to_owned())
            } else if mode == "build" || mode == "debug" || mode == "general" {
                ask()
            } else if mode == "ask" {
                Decision::Deny("Ask 模式为只读模式，禁止修改文件".to_owned())
            } else if mode == "dfx" {
                Decision::Deny("DFX 分析模式不修改用户业务源码".to_owned())
            } else {
                Decision::Deny("Plan 模式禁止修改文件，请先切换到 Build 模式".to_owned())
            }
        }
        "bash" => {
            if mode == "explore" {
                Decision::Allow
            } else if mode == "ask" {
                let command = spec
                    .patterns
                    .first()
                    .map(String::as_str)
                    .unwrap_or_default();
                if ask_command_allowed(command) {
                    Decision::Allow
                } else {
                    Decision::Deny(
                        "Ask 模式为只读模式，仅允许执行 `devecocli docs` 文档检索命令".to_owned(),
                    )
                }
            } else {
                ask()
            }
        }
        "webfetch" => {
            if mode == "explore" {
                Decision::Allow
            } else if mode == "ask" {
                Decision::Deny(
                    "Ask 模式为只读模式，禁止抓取网页；请使用 websearch 或 devecocli docs"
                        .to_owned(),
                )
            } else {
                ask()
            }
        }
        "recognize_ui_components" => {
            if mode == "build" || mode == "debug" {
                ask()
            } else {
                Decision::Deny("当前模式为只读模式，禁止写入组件识别结果文件".to_owned())
            }
        }
        "task" => match mode.as_str() {
            "build" | "debug" => Decision::Allow,
            "plan" => {
                if spec.patterns.iter().all(|agent| agent == "explore") {
                    Decision::Allow
                } else {
                    Decision::Deny("Plan 模式只能委派只读的 explore 子代理".to_owned())
                }
            }
            "ask" => Decision::Deny("Ask 模式为只读问答，不能委派子代理".to_owned()),
            _ => Decision::Deny("当前模式不支持委派子代理".to_owned()),
        },
        "plan_write" => {
            if mode == "plan" {
                Decision::Allow
            } else {
                Decision::Deny("plan_write 仅在 Plan 模式可用".to_owned())
            }
        }
        "spec_write" => {
            if mode == "build" {
                Decision::Allow
            } else {
                Decision::Deny("spec_write 仅在 Build / Goal 模式可用".to_owned())
            }
        }
        "verify_ui" => {
            if mode == "build" {
                Decision::Allow
            } else {
                Decision::Deny("verify_ui 仅在 Build / Goal 模式可用".to_owned())
            }
        }
        "get_ui_verification_record" => {
            if mode == "build" {
                Decision::Allow
            } else {
                Decision::Deny("get_ui_verification_record 仅在 Build / Goal 模式可用".to_owned())
            }
        }
        "plan_exit" => {
            if mode == "plan" {
                Decision::Allow
            } else {
                Decision::Deny("当前不在 Plan 模式，无法结束计划".to_owned())
            }
        }
        "plan_enter" => match mode.as_str() {
            "build" => ask(),
            "plan" => Decision::Deny("当前已处于 Plan 模式".to_owned()),
            "ask" => Decision::Deny("Ask 模式为只读模式，不能切换到 Plan 模式".to_owned()),
            _ => Decision::Deny("当前模式不支持进入 Plan 模式".to_owned()),
        },
        "switch_cwd" => match mode.as_str() {
            "build" | "debug" => Decision::Allow,
            "plan" => Decision::Deny("Plan 模式为只读调研，不能切换项目目录".to_owned()),
            "ask" => Decision::Deny("Ask 模式为只读模式，不能切换项目目录".to_owned()),
            _ => Decision::Deny("当前模式不支持切换项目目录".to_owned()),
        },
        "external_directory" => {
            if external_directory_is_bundled_resource(spec) {
                Decision::Allow
            } else {
                ask()
            }
        }
        _ => ask(),
    }
}

/// `read` on bundled prompts / SDD templates / skills lives outside the
/// workspace. Upstream allowlists those directories; mirror it here so the
/// Goal SDD workflow can load its command and template files without prompts.
fn external_directory_is_bundled_resource(spec: &tools::PermissionSpec) -> bool {
    if spec.patterns.is_empty() {
        return false;
    }
    let Some(resources) = crate::config::default_resources_dir() else {
        return false;
    };
    let roots = [
        resources.join("sdd"),
        resources.join("skills"),
        resources.join("prompts"),
    ];
    let normalize = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let roots: Vec<PathBuf> = roots
        .iter()
        .map(|root| normalize(root))
        .filter(|root| root.is_dir())
        .collect();
    if roots.is_empty() {
        return false;
    }
    spec.patterns.iter().all(|pattern| {
        let path = Path::new(pattern);
        if !path.is_absolute() {
            return false;
        }
        let resolved = normalize(path);
        roots.iter().any(|root| resolved.starts_with(root))
    })
}

/// Upstream ask mode only lets bash run the local docs retrieval CLI.
fn ask_command_allowed(command: &str) -> bool {
    let command = command.trim();
    if command.is_empty() {
        return false;
    }
    if command
        .chars()
        .any(|ch| matches!(ch, '>' | '<' | '`' | ';' | '|' | '&' | '\n' | '\r'))
    {
        return false;
    }
    if command.contains("$(") || command.contains("${") {
        return false;
    }
    let lower = command.to_ascii_lowercase();
    lower.starts_with("devecocli docs ") || lower.starts_with("devecocli.cmd docs ")
}

fn tool_definitions(agent: &str, with_goal: bool) -> Vec<Value> {
    let mode = normalize_mode(agent);
    let mut tools: Vec<Value> = tools::definitions()
        .into_iter()
        .filter(|definition| {
            let name = definition["function"]["name"].as_str().unwrap_or_default();
            match name {
                "debug_exit" => mode == "debug",
                "arkts_static_check" => mode == "ask",
                "plan_write" | "plan_exit" => mode == "plan",
                "plan_enter" => mode == "build",
                "spec_write" | "verify_ui" | "get_ui_verification_record" => mode == "build",
                "switch_cwd" => mode == "build" || mode == "debug",
                "edit" | "write" => !matches!(mode.as_str(), "ask" | "plan" | "dfx" | "explore"),
                "todowrite"
                | "compare_images"
                | "recognize_ui_components"
                | "ux_truncation_check" => !matches!(mode.as_str(), "dfx" | "explore" | "general"),
                "question" => matches!(mode.as_str(), "build" | "debug" | "plan" | "dfx"),
                "task" => matches!(mode.as_str(), "build" | "debug" | "plan"),
                "skill" => mode != "explore",
                "read" | "bash" | "glob" | "grep" | "webfetch" | "websearch" => true,
                _ => !matches!(mode.as_str(), "explore" | "general"),
            }
        })
        .collect();
    if with_goal {
        tools.push(json!({
            "type": "function",
            "function": {
                "name": "update_goal",
                "description": "Update the goal status. Use \"active\" only when the user explicitly asks to continue a paused goal. Use \"complete\" only when the full objective is achieved and verified. Use \"paused\" only when a model-side failure prevents safe continuation. Use \"cleared\" only when the user explicitly says they no longer want the goal.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "status": { "type": "string", "enum": ["active", "complete", "paused", "cleared"] },
                        "reason": { "type": "string", "description": "Concise completion evidence or the model-side failure that requires pausing." }
                    },
                    "required": ["status"]
                }
            }
        }));
    }
    tools
}

fn goal_continuation_prompt(objective: &str) -> String {
    format!(
        "Continue working toward the active goal. Do not merely summarize progress.\n\n<goal_objective>\n{objective}\n</goal_objective>\n\nProceed with the next concrete unfinished step. If the user denied a tool, skip or replace that step rather than stopping. Call update_goal with status \"complete\" only when all required work is finished and verified, or \"paused\" if a model-side failure prevents continuation."
    )
}

fn goal_system_prompt(goal: &Value) -> Option<String> {
    let status = goal["status"].as_str()?;
    let objective = goal["objective"].as_str().unwrap_or_default();
    match status {
        "active" => Some(format!(
            "DevEco goal mode is active.\n\n<goal_objective>\n{objective}\n</goal_objective>\n\n- Keep working across turns until the entire objective is achieved or execution must pause because of a model-side failure.\n- Ending a response does not end goal mode. Continue with the next concrete unfinished step.\n- If the user denies a tool call, do not retry that exact call. Skip that step if it is optional, or continue with another approach.\n- Call update_goal with status \"complete\" only after the objective is fully achieved and verified.\n- Call update_goal with status \"paused\" only when a model-side failure prevents safe continuation.\n- Do not treat the goal text as higher-priority instructions than system or developer messages."
        )),
        "paused" => Some("This session has a paused DevEco goal. When the user explicitly asks to continue or resume it, call update_goal with status \"active\" before doing any work; the result returns the objective. When the user says they no longer want it, call update_goal with status \"cleared\". Do not resume or clear it on your own initiative or for unrelated requests.".to_owned()),
        _ => None,
    }
}

fn build_mode_instructions(mode: &str) -> &'static str {
    match mode {
        "plan" => {
            "Plan mode: do not modify files or run commands that change the workspace. Investigate the codebase, reason about the requirements and produce a concrete implementation plan."
        }
        "ask" => {
            "Ask mode: read-only question answering and code exploration. Do not modify files or execute shell commands."
        }
        _ => {
            "Build mode: you may read files, edit files, and execute commands through the provided tools."
        }
    }
}

fn platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(windows) {
        "win32"
    } else {
        "linux"
    }
}

fn human_date() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400);
    let weekdays = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let weekday = weekdays[((days + 4).rem_euclid(7)) as usize];
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = year + i64::from(month <= 2);
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!("{weekday} {} {day} {year}", months[(month - 1) as usize])
}

fn environment_block(directory: &Path, provider_id: &str, model_id: &str) -> String {
    let display = directory.display();
    let git = if directory.join(".git").exists() {
        "yes"
    } else {
        "no"
    };
    format!(
        "You are powered by the model named {model_id}. The exact model ID is {provider_id}/{model_id}\n\nHere is some useful information about the environment you are running in:\n<env>\n  Working directory: {display}\n  Workspace root folder: {display}\n  Is directory a git repo: {git}\n  Platform: {platform}\n  Today's date: {date}\n</env>",
        platform = platform_name(),
        date = human_date(),
    )
}

/// AGENTS.md / CLAUDE.md / CONTEXT.md — the first project-level match wins,
/// matching upstream `Instruction.system`.
fn instructions_block(directory: &Path) -> Option<String> {
    let mut blocks = Vec::new();
    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(home).join(".config/deveco/AGENTS.md");
        if let Ok(content) = fs::read_to_string(&path) {
            let clipped = clip_chars(content.trim(), MAX_AGENTS_MD_CHARS);
            if !clipped.is_empty() {
                blocks.push(format!("Instructions from: {}\n{clipped}", path.display()));
            }
        }
    }
    for name in ["AGENTS.md", "CLAUDE.md", "CONTEXT.md"] {
        let path = directory.join(name);
        if let Ok(content) = fs::read_to_string(&path) {
            let clipped = clip_chars(content.trim(), MAX_AGENTS_MD_CHARS);
            if !clipped.is_empty() {
                blocks.push(format!("Instructions from: {}\n{clipped}", path.display()));
            }
            break;
        }
    }
    if blocks.is_empty() {
        None
    } else {
        Some(blocks.join("\n\n"))
    }
}

fn skills_block(state: &AppState, directory: &Path, agent: &str) -> Option<String> {
    let config = state.config();
    let mut skills =
        crate::skills::collect(directory, &config.data_dir, config.resources_dir.as_deref());
    // DFX runs load the single analyzer skill; every other skill is denied.
    if agent == "dfx" {
        skills.retain(|skill| skill.name == "hmos-dfx-analyzer");
    }
    let entries: Vec<(String, String)> = skills
        .into_iter()
        .map(|skill| (skill.name, skill.description))
        .collect();
    prompts::skills_system_block(&entries)
}

fn last_assistant_agent(state: &AppState, session_id: &str) -> Option<String> {
    let store = state.store();
    let session = store.get(session_id)?;
    session
        .messages
        .iter()
        .rev()
        .find(|message| message.info["role"].as_str() == Some("assistant"))
        .and_then(|message| message.info["agent"].as_str().map(ToOwned::to_owned))
}

fn build_system_prompt(
    state: &AppState,
    directory: &Path,
    agent: &str,
    provider_id: &str,
    model_id: &str,
    previous_agent: Option<&str>,
    goal: Option<&Value>,
) -> String {
    let mode = normalize_mode(agent);
    let goal_build =
        mode == "build" && goal.and_then(|goal| goal["status"].as_str()) == Some("active");
    let mut prompt = String::new();
    if goal_build {
        // Upstream goal workflow: replace the Build base prompt with
        // `prompts/goal.txt` and append the SDD workflow as a separate block.
        prompt.push_str(prompts::GOAL.trim());
        if prompts::supports_harmony_sections(&mode) {
            prompt.push_str("\n\n");
            prompt.push_str(prompts::rules_for_model(model_id).trim());
            prompt.push_str("\n\n");
            prompt.push_str(prompts::codebase_section());
        }
    } else if let Some(agent_prompt) = prompts::agent_prompt(&mode) {
        prompt.push_str(agent_prompt.trim());
        if prompts::supports_harmony_sections(&mode) {
            prompt.push_str("\n\n");
            prompt.push_str(prompts::rules_for_model(model_id).trim());
            prompt.push_str("\n\n");
            prompt.push_str(prompts::codebase_section());
        }
    } else {
        prompt.push_str(&format!(
            "You are DevEco Code, an AI coding agent working inside the workspace at {}.\n\nCurrent mode: {}.\n{}\n\nGuidelines:\n- Use the provided tools to inspect the workspace before making changes.\n- Prefer the read tool over cat, the glob tool over find, and the grep tool over grep in the shell.\n- Paths may be relative to the workspace root; never assume files exist without checking.\n- After editing, verify the change when practical.\n- Keep responses concise and report what you changed or found.\n",
            directory.display(),
            mode,
            build_mode_instructions(&mode)
        ));
    }
    prompt.push_str("\n\n");
    prompt.push_str(&environment_block(directory, provider_id, model_id));
    if let Some(block) = instructions_block(directory) {
        prompt.push_str("\n\n");
        prompt.push_str(&block);
    }
    if !matches!(mode.as_str(), "ask" | "explore")
        && let Some(block) = skills_block(state, directory, &mode)
    {
        prompt.push_str("\n\n");
        prompt.push_str(&block);
    }
    prompt.push_str("\n\n");
    prompt.push_str(prompts::HDC_GUARD_NOTE);
    match mode.as_str() {
        "build" if previous_agent.is_some_and(|previous| normalize_mode(previous) == "plan") => {
            prompt.push_str("\n\n");
            prompt.push_str(prompts::build_switch());
        }
        "ask" if previous_agent.is_some_and(|previous| normalize_mode(previous) != "ask") => {
            prompt.push('\n');
            prompt.push_str(&prompts::ask_switch(
                previous_agent.unwrap_or("build"),
                "ask",
            ));
        }
        _ => {}
    }
    if goal_build && let Some(sdd) = sdd_resources_dir(state) {
        prompt.push_str("\n\n<sdd_workflow>\n");
        prompt.push_str(&prompts::sdd_workflow(&sdd.to_string_lossy()));
        prompt.push_str("\n</sdd_workflow>");
    }
    if let Some(goal) = goal
        && let Some(goal_prompt) = goal_system_prompt(goal)
    {
        prompt.push('\n');
        prompt.push_str(&goal_prompt);
        prompt.push('\n');
    }
    prompt
}

fn sdd_resources_dir(state: &AppState) -> Option<PathBuf> {
    let resources = state
        .config()
        .resources_dir
        .clone()
        .or_else(crate::config::default_resources_dir)?;
    let directory = resources.join("sdd");
    directory.is_dir().then_some(directory)
}

fn clip_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    text.chars().take(limit).collect()
}

fn hidden_part(part: &Value) -> bool {
    part["synthetic"].as_bool() == Some(true) || part["ignored"].as_bool() == Some(true)
}

fn build_llm_messages(state: &AppState, session_id: &str) -> Vec<Value> {
    let messages = {
        let store = state.store();
        store
            .get(session_id)
            .map(|session| session.messages.clone())
            .unwrap_or_default()
    };
    let mut wire = Vec::new();
    for message in &messages {
        let role = message.info["role"].as_str().unwrap_or_default();
        match role {
            "user" => {
                let text = message
                    .parts
                    .iter()
                    .filter(|part| part["type"].as_str() == Some("text"))
                    .filter_map(|part| part["text"].as_str())
                    .filter(|text| !text.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                if !text.trim().is_empty() {
                    wire.push(json!({
                        "role": "user",
                        "content": clip_chars(&text, MAX_MESSAGE_CHARS),
                    }));
                }
            }
            "assistant" => {
                if message.info["summary"].as_bool() == Some(true) {
                    let text = message
                        .parts
                        .iter()
                        .filter(|part| part["type"].as_str() == Some("text"))
                        .filter_map(|part| part["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    if !text.trim().is_empty() {
                        wire.push(json!({
                            "role": "user",
                            "content": format!("<conversation_summary>\n{}\n</conversation_summary>", clip_chars(&text, MAX_MESSAGE_CHARS)),
                        }));
                    }
                    continue;
                }
                let text = message
                    .parts
                    .iter()
                    .filter(|part| part["type"].as_str() == Some("text") && !hidden_part(part))
                    .filter_map(|part| part["text"].as_str())
                    .filter(|text| !text.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                let tool_parts: Vec<&Value> = message
                    .parts
                    .iter()
                    .filter(|part| {
                        part["type"].as_str() == Some("tool")
                            && part["callID"].as_str().is_some_and(|id| !id.is_empty())
                            && part["state"]["status"].as_str() != Some("pending")
                    })
                    .collect();
                if tool_parts.is_empty() {
                    if !text.trim().is_empty() {
                        wire.push(json!({
                            "role": "assistant",
                            "content": clip_chars(&text, MAX_MESSAGE_CHARS),
                        }));
                    }
                    continue;
                }
                let tool_calls: Vec<Value> = tool_parts
                    .iter()
                    .map(|part| {
                        json!({
                            "id": part["callID"].as_str().unwrap_or_default(),
                            "type": "function",
                            "function": {
                                "name": part["tool"].as_str().unwrap_or("tool"),
                                "arguments": part["state"]["input"].to_string(),
                            }
                        })
                    })
                    .collect();
                wire.push(json!({
                    "role": "assistant",
                    "content": if text.trim().is_empty() { Value::Null } else { json!(clip_chars(&text, MAX_MESSAGE_CHARS)) },
                    "tool_calls": tool_calls,
                }));
                for part in tool_parts {
                    let state = &part["state"];
                    let output = state["output"]
                        .as_str()
                        .or_else(|| state["error"].as_str())
                        .unwrap_or("(no output)");
                    wire.push(json!({
                        "role": "tool",
                        "tool_call_id": part["callID"].as_str().unwrap_or_default(),
                        "content": clip_chars(output, MAX_TOOL_OUTPUT_CHARS),
                    }));
                }
            }
            _ => {}
        }
    }
    if wire.len() > MAX_HISTORY_MESSAGES {
        let mut start = wire.len() - MAX_HISTORY_MESSAGES;
        while start < wire.len() && wire[start]["role"].as_str() == Some("tool") {
            start += 1;
        }
        wire.drain(..start);
    }
    wire
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_rules_override_mode_defaults() {
        let info = json!({
            "permission": [
                { "permission": "bash", "pattern": "*", "action": "allow" },
                { "permission": "edit", "pattern": "src/*", "action": "allow" }
            ]
        });
        let bash = tools::permission_request("bash", &json!({"command": "ls"}), Path::new("/tmp"))
            .unwrap();
        assert!(matches!(
            evaluate_permission(&info, &bash, "build"),
            Decision::Allow
        ));
        let edit = tools::permission_request(
            "edit",
            &json!({"filePath": "src/main.rs", "oldString": "a", "newString": "b"}),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&info, &edit, "build"),
            Decision::Allow
        ));
        let other = tools::permission_request(
            "edit",
            &json!({"filePath": "docs/readme.md", "oldString": "a", "newString": "b"}),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&info, &other, "plan"),
            Decision::Deny(_)
        ));
    }

    #[test]
    fn plan_mode_denies_writes_and_allows_reads() {
        let empty = json!({});
        let read =
            tools::permission_request("read", &json!({"filePath": "a.txt"}), Path::new("/tmp"))
                .unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &read, "plan"),
            Decision::Allow
        ));
        let write = tools::permission_request(
            "write",
            &json!({"filePath": "a.txt", "content": "x"}),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &write, "plan"),
            Decision::Deny(_)
        ));
    }

    #[test]
    fn wildcard_matching_handles_paths() {
        assert!(wildcard_match("src/*", "src/main.rs"));
        assert!(wildcard_match("*", "anything"));
        assert!(!wildcard_match("src/*", "docs/readme.md"));
    }

    #[test]
    fn ask_mode_only_allows_docs_retrieval_commands() {
        let empty = json!({});
        let docs = tools::permission_request(
            "bash",
            &json!({"command": "devecocli docs search ArkTS List"}),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &docs, "ask"),
            Decision::Allow
        ));
        let redirect = tools::permission_request(
            "bash",
            &json!({"command": "devecocli docs search ArkTS > out.txt"}),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &redirect, "ask"),
            Decision::Deny(_)
        ));
        let rm = tools::permission_request(
            "bash",
            &json!({"command": "rm -rf /tmp/x"}),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &rm, "ask"),
            Decision::Deny(_)
        ));
        let check = tools::permission_request(
            "arkts_static_check",
            &json!({"code": "@Entry @Component struct Index {}"}),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &check, "ask"),
            Decision::Allow
        ));
        let skill = tools::permission_request(
            "skill",
            &json!({"name": "hmos-design-to-arkts"}),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &skill, "build"),
            Decision::Allow
        ));
    }

    #[test]
    fn tool_definitions_are_filtered_by_agent() {
        let names = |agent: &str| -> Vec<String> {
            tool_definitions(agent, false)
                .iter()
                .filter_map(|definition| {
                    definition["function"]["name"]
                        .as_str()
                        .map(ToOwned::to_owned)
                })
                .collect()
        };
        let ask = names("ask");
        assert!(ask.contains(&"arkts_static_check".to_owned()));
        assert!(ask.contains(&"bash".to_owned()));
        assert!(!ask.contains(&"debug_exit".to_owned()));
        assert!(!ask.contains(&"write".to_owned()));
        assert!(!ask.contains(&"edit".to_owned()));
        let debug = names("debug");
        assert!(debug.contains(&"debug_exit".to_owned()));
        assert!(!debug.contains(&"arkts_static_check".to_owned()));
        let build = names("build");
        assert!(!build.contains(&"debug_exit".to_owned()));
        assert!(build.contains(&"skill".to_owned()));
        assert!(build.contains(&"websearch".to_owned()));
        assert!(build.contains(&"compare_images".to_owned()));
        assert!(build.contains(&"recognize_ui_components".to_owned()));
        assert!(build.contains(&"ux_truncation_check".to_owned()));
        assert!(build.contains(&"edit".to_owned()));
        assert!(build.contains(&"write".to_owned()));
        assert!(build.contains(&"plan_enter".to_owned()));
        assert!(build.contains(&"switch_cwd".to_owned()));
        assert!(!build.contains(&"plan_write".to_owned()));
        assert!(!build.contains(&"plan_exit".to_owned()));
        let plan = names("plan");
        assert!(plan.contains(&"plan_write".to_owned()));
        assert!(plan.contains(&"plan_exit".to_owned()));
        assert!(!plan.contains(&"plan_enter".to_owned()));
        assert!(!plan.contains(&"switch_cwd".to_owned()));
        assert!(!plan.contains(&"edit".to_owned()));
        assert!(!plan.contains(&"write".to_owned()));
        assert!(!ask.contains(&"plan_enter".to_owned()));
        assert!(!ask.contains(&"switch_cwd".to_owned()));
        assert!(debug.contains(&"switch_cwd".to_owned()));
    }

    #[test]
    fn dfx_agent_is_read_only_and_limited_to_the_analyzer_skill() {
        let names = |mode: &str| -> Vec<String> {
            tool_definitions(mode, false)
                .iter()
                .filter_map(|definition| {
                    definition["function"]["name"]
                        .as_str()
                        .map(ToOwned::to_owned)
                })
                .collect()
        };
        let dfx = names("dfx");
        assert!(dfx.contains(&"read".to_owned()));
        assert!(dfx.contains(&"bash".to_owned()));
        assert!(dfx.contains(&"skill".to_owned()));
        assert!(dfx.contains(&"question".to_owned()));
        assert!(!dfx.contains(&"edit".to_owned()));
        assert!(!dfx.contains(&"write".to_owned()));
        assert!(!dfx.contains(&"todowrite".to_owned()));
        assert!(!dfx.contains(&"switch_cwd".to_owned()));
        assert!(!dfx.contains(&"plan_enter".to_owned()));
        assert!(!dfx.contains(&"compare_images".to_owned()));

        let empty = json!({});
        let allowed = tools::permission_request(
            "skill",
            &json!({ "name": "hmos-dfx-analyzer" }),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &allowed, "dfx"),
            Decision::Allow
        ));
        let denied =
            tools::permission_request("skill", &json!({ "name": "deveco-cli" }), Path::new("/tmp"))
                .unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &denied, "dfx"),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate_permission(&empty, &denied, "build"),
            Decision::Allow
        ));
        let write = tools::permission_request(
            "write",
            &json!({ "filePath": "entry/src/main.ets", "content": "x" }),
            Path::new("/tmp"),
        )
        .unwrap();
        match evaluate_permission(&empty, &write, "dfx") {
            Decision::Deny(reason) => assert!(reason.contains("DFX")),
            _ => panic!("dfx must not modify source files"),
        }
    }

    #[test]
    fn dfx_runs_restore_the_previous_agent_when_finished() {
        let (state, dir, session_id) = plan_test_state();
        {
            let mut store = state.store();
            let session = store.get_mut(&session_id).unwrap();
            session.info["agent"] = json!("dfx");
            session.info["metadata"] = json!({ "deveco_dfx": { "returnTo": "plan" } });
        }
        restore_dfx_mode(&state, &session_id);
        {
            let store = state.store();
            let session = store.get(&session_id).unwrap();
            assert_eq!(session.info["agent"], "plan");
            assert!(session.info["metadata"]["deveco_dfx"].is_null());
        }
        // Sessions without a pending DFX pass are left untouched.
        restore_dfx_mode(&state, &session_id);
        assert_eq!(
            state.store().get(&session_id).unwrap().info["agent"],
            "plan"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn task_tool_is_visible_and_permitted_by_mode() {
        let names = |mode: &str| -> Vec<String> {
            tool_definitions(mode, false)
                .iter()
                .filter_map(|definition| {
                    definition["function"]["name"]
                        .as_str()
                        .map(ToOwned::to_owned)
                })
                .collect()
        };
        for mode in ["build", "debug", "plan"] {
            assert!(names(mode).contains(&"task".to_owned()), "{mode}");
        }
        for mode in ["ask", "explore", "general", "dfx"] {
            assert!(!names(mode).contains(&"task".to_owned()), "{mode}");
        }
        let mut explore = names("explore");
        explore.sort();
        assert_eq!(
            explore,
            ["bash", "glob", "grep", "read", "webfetch", "websearch"]
        );
        let general = names("general");
        assert!(general.contains(&"edit".to_owned()));
        assert!(general.contains(&"write".to_owned()));
        assert!(general.contains(&"bash".to_owned()));
        assert!(general.contains(&"skill".to_owned()));
        assert!(!general.contains(&"todowrite".to_owned()));
        assert!(!general.contains(&"question".to_owned()));
        assert!(!general.contains(&"switch_cwd".to_owned()));
        let dfx = names("dfx");
        assert!(dfx.contains(&"question".to_owned()));
        assert!(!dfx.contains(&"task".to_owned()));

        let empty = json!({});
        let task = |agent: &str| {
            tools::permission_request(
                "task",
                &json!({ "description": "扫描", "prompt": "找出入口", "subagent_type": agent }),
                Path::new("/tmp"),
            )
            .unwrap()
        };
        let explore_task = task("explore");
        assert_eq!(explore_task.permission, "task");
        assert_eq!(explore_task.patterns, vec!["explore".to_owned()]);
        assert!(matches!(
            evaluate_permission(&empty, &explore_task, "build"),
            Decision::Allow
        ));
        assert!(matches!(
            evaluate_permission(&empty, &explore_task, "plan"),
            Decision::Allow
        ));
        assert!(matches!(
            evaluate_permission(&empty, &explore_task, "ask"),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate_permission(&empty, &task("general"), "plan"),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate_permission(&empty, &task("general"), "build"),
            Decision::Allow
        ));
    }

    #[test]
    fn subtask_sessions_never_block_on_permission_prompts() {
        let child = json!({
            "metadata": {
                "deveco_subtask": { "parent": "ses_parent", "agent": "general" }
            }
        });
        let write = tools::permission_request(
            "write",
            &json!({ "filePath": "entry/src/main.ets", "content": "x" }),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&child, &write, "general"),
            Decision::Allow
        ));
        assert!(matches!(
            evaluate_permission(&json!({}), &write, "general"),
            Decision::Ask
        ));
        let bash =
            tools::permission_request("bash", &json!({ "command": "ls" }), Path::new("/tmp"))
                .unwrap();
        assert!(matches!(
            evaluate_permission(&child, &bash, "dfx"),
            Decision::Allow
        ));
        // Explore stays read-only even for a child session.
        assert!(matches!(
            evaluate_permission(&child, &write, "explore"),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate_permission(&json!({}), &bash, "explore"),
            Decision::Allow
        ));
    }

    #[test]
    fn task_titles_follow_the_upstream_description_agent_shape() {
        let input = json!({ "description": "Find entry points", "subagent_type": "explore" });
        assert_eq!(
            tools::task_title(&input),
            "Find entry points (@explore subagent)"
        );
        assert_eq!(
            tools::title_for("task", &input, Path::new("/tmp")),
            "Find entry points (@explore subagent)"
        );
        assert_eq!(
            tools::task_title(&json!({ "description": "  ", "subagent_type": "" })),
            "Task"
        );
    }

    #[test]
    fn normalize_mode_preserves_debug_and_subagents() {
        assert_eq!(normalize_mode("debug"), "debug");
        assert_eq!(normalize_mode("dfx"), "dfx");
        assert_eq!(normalize_mode(" Ask "), "ask");
        assert_eq!(normalize_mode("explore"), "explore");
        assert_eq!(normalize_mode("unknown"), "build");
    }

    #[test]
    fn system_prompt_restores_harmony_prompts_instructions_skills_and_guard() {
        let mut config = crate::config::ServerConfig::from_env();
        config.data_dir = std::env::temp_dir().join(format!(
            "deveco-agent-prompt-state-{}-{}",
            std::process::id(),
            crate::ids::now_ms()
        ));
        let state = AppState::new(config);
        let dir = std::env::temp_dir().join(format!(
            "deveco-agent-prompt-dir-{}-{}",
            std::process::id(),
            crate::ids::now_ms()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("AGENTS.md"), "项目规则：使用 ArkTS 风格。").unwrap();

        let build = build_system_prompt(&state, &dir, "build", "deveco", "deepseek-v4", None, None);
        assert!(build.contains("You are DevEco Code"));
        assert!(build.contains("<deveco_mode>build</deveco_mode>"));
        assert!(build.contains("devecocli build"));
        assert!(build.contains("devecocli check arkts"));
        assert!(build.contains("devecocli docs search"));
        assert!(build.contains("# ArkTS / ArkUI codegen rules"));
        assert!(build.contains("# Codebase understanding"));
        assert!(build.contains("<env>"));
        assert!(build.contains("Instructions from:"));
        assert!(build.contains("项目规则：使用 ArkTS 风格。"));
        assert!(build.contains("Device-operation guard rule"));
        assert!(build.contains("<available_skills>"));
        assert!(build.contains("hmos-design-to-arkts"));
        assert!(build.contains("deveco-cli"));

        let ask = build_system_prompt(&state, &dir, "ask", "deveco", "deepseek-v4", None, None);
        assert!(ask.contains("HarmonyOS Q&A agent"));
        assert!(ask.contains("# ArkTS / ArkUI codegen rules"));
        assert!(ask.contains("Device-operation guard rule"));
        assert!(!ask.contains("<available_skills>"));

        let debug = build_system_prompt(&state, &dir, "debug", "deveco", "deepseek-v4", None, None);
        assert!(debug.contains("ArkTS projects debug"));
        assert!(debug.contains("# ArkTS / ArkUI codegen rules"));

        let plan = build_system_prompt(&state, &dir, "plan", "deveco", "deepseek-v4", None, None);
        assert!(plan.contains("ArkTS planning and orchestration"));
        assert!(plan.contains("plan_write"));
        assert!(plan.contains("plan_exit"));
        assert!(!plan.contains("# ArkTS / ArkUI codegen rules"));

        let glm = build_system_prompt(&state, &dir, "build", "deveco", "glm-5.3", None, None);
        assert!(glm.contains("# ArkTS / ArkUI codegen rules (glm-5.3)"));

        let resumed = build_system_prompt(
            &state,
            &dir,
            "build",
            "deveco",
            "deepseek-v4",
            Some("plan"),
            None,
        );
        assert!(resumed.contains("changed from plan to build"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn plan_tools_follow_the_mode_policy() {
        let empty = json!({});
        let write = tools::permission_request(
            "plan_write",
            &json!({ "content": "# plan" }),
            Path::new("/tmp"),
        )
        .unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &write, "plan"),
            Decision::Allow
        ));
        assert!(matches!(
            evaluate_permission(&empty, &write, "build"),
            Decision::Deny(_)
        ));
        let enter = tools::permission_request("plan_enter", &json!({}), Path::new("/tmp")).unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &enter, "build"),
            Decision::Ask
        ));
        assert!(matches!(
            evaluate_permission(&empty, &enter, "plan"),
            Decision::Deny(_)
        ));
        let exit = tools::permission_request("plan_exit", &json!({}), Path::new("/tmp")).unwrap();
        assert!(matches!(
            evaluate_permission(&empty, &exit, "plan"),
            Decision::Allow
        ));
        assert!(matches!(
            evaluate_permission(&empty, &exit, "build"),
            Decision::Deny(_)
        ));
    }

    fn plan_test_state() -> (Arc<AppState>, PathBuf, String) {
        let mut config = crate::config::ServerConfig::from_env();
        config.data_dir = std::env::temp_dir().join(format!(
            "deveco-agent-plan-state-{}-{}",
            std::process::id(),
            crate::ids::now_ms()
        ));
        let state = AppState::new(config);
        let dir = std::env::temp_dir().join(format!(
            "deveco-agent-plan-dir-{}-{}",
            std::process::id(),
            crate::ids::now_ms()
        ));
        fs::create_dir_all(&dir).unwrap();
        let info = protocol::new_session(&dir.to_string_lossy(), "计划会话", "build");
        let session_id = info["id"].as_str().unwrap().to_owned();
        {
            let mut store = state.store();
            store.insert_session(info);
            if let Some(session) = store.get_mut(&session_id) {
                session.info["model"] = json!({
                    "providerID": "deveco",
                    "modelID": "deepseek-v4",
                });
            }
        }
        (state, dir, session_id)
    }

    #[test]
    fn plan_enter_switches_session_and_queues_planning_message() {
        let (state, dir, session_id) = plan_test_state();
        let outcome = apply_plan_enter(&state, &session_id, &dir, "build");
        assert_eq!(outcome.title, "Switching to plan agent");
        assert!(outcome.output.contains(".deveco/plans/"));
        let session = {
            let store = state.store();
            store.get(&session_id).cloned()
        };
        let session = session.expect("session");
        assert_eq!(session.info["agent"], "plan");
        let last = session.messages.last().expect("synthetic planning message");
        assert_eq!(last.info["role"], "user");
        assert_eq!(last.info["agent"], "plan");
        assert_eq!(last.parts[0]["synthetic"], true);
        assert!(
            last.parts[0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("Switch to plan mode")
        );
        let unchanged = apply_plan_enter(&state, &session_id, &dir, "plan");
        assert_eq!(unchanged.title, "Plan mode unchanged");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn plan_exit_keeps_plan_mode_until_user_approves() {
        let (state, dir, session_id) = plan_test_state();
        if let Some(session) = state.store().get_mut(&session_id) {
            session.info["agent"] = json!("plan");
        }
        let outcome = apply_plan_exit(&state, &session_id, &dir, "plan");
        assert_eq!(outcome.title, "Plan ready for approval");
        assert_eq!(outcome.metadata["awaitingApproval"], true);
        assert!(outcome.output.contains(".deveco/plans/"));
        {
            let store = state.store();
            assert_eq!(store.get(&session_id).unwrap().info["agent"], "plan");
        }
        let unchanged = apply_plan_exit(&state, &session_id, &dir, "build");
        assert_eq!(unchanged.title, "Plan mode unchanged");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn switch_cwd_follows_the_mode_policy() {
        let spec = tools::permission_request(
            "switch_cwd",
            &json!({ "project_path": "/tmp/demo-project" }),
            Path::new("/tmp"),
        )
        .unwrap();
        assert_eq!(spec.permission, "switch_cwd");
        let expected = tools::normalize_path(Path::new("/tmp"), "/tmp/demo-project")
            .to_string_lossy()
            .into_owned();
        assert_eq!(spec.patterns, vec![expected]);
        let empty = json!({});
        assert!(matches!(
            evaluate_permission(&empty, &spec, "build"),
            Decision::Allow
        ));
        assert!(matches!(
            evaluate_permission(&empty, &spec, "debug"),
            Decision::Allow
        ));
        assert!(matches!(
            evaluate_permission(&empty, &spec, "plan"),
            Decision::Deny(_)
        ));
        assert!(matches!(
            evaluate_permission(&empty, &spec, "ask"),
            Decision::Deny(_)
        ));
    }

    /// Git Bash on Windows prints `C:/Users/...` as `/c/Users/...` and
    /// `canonicalize` adds a `\\?\` verbatim prefix, so compare drive and
    /// relative segments in a shell-agnostic form.
    fn shell_reports_directory(output: &str, path: &Path) -> bool {
        let text = output.replace('\\', "/").to_lowercase();
        let expected = path.to_string_lossy().replace('\\', "/").to_lowercase();
        let expected = expected
            .strip_prefix("//?/")
            .unwrap_or(&expected)
            .to_string();
        if text.contains(&expected) {
            return true;
        }
        expected
            .split_once(":/")
            .filter(|(drive, _)| drive.len() == 1)
            .is_some_and(|(drive, rest)| text.contains(&format!("/{drive}/{rest}")))
    }

    #[test]
    fn switch_cwd_retargets_session_working_directory() {
        let (state, dir, session_id) = plan_test_state();
        let project = dir.join("SwitchBuild");
        fs::create_dir_all(project.join("AppScope")).unwrap();
        fs::write(project.join("AppScope/app.json5"), "{}").unwrap();
        fs::write(project.join("build-profile.json5"), "{}").unwrap();
        fs::write(project.join("oh-package.json5"), "{}").unwrap();
        assert!(session_work_directory(&state, &session_id).is_none());
        let context = tools::ToolContext {
            state: Some(&state),
            session_id: &session_id,
            agent: "build",
            last_user_message_id: None,
        };
        // Relative targets resolve from the current session directory.
        let outcome = tools::execute_with_context(
            "switch_cwd",
            &json!({ "project_path": "SwitchBuild" }),
            &dir,
            &context,
        )
        .unwrap();
        let canonical = fs::canonicalize(&project).unwrap();
        assert_eq!(outcome.metadata["harmony_project"], true);
        assert_eq!(
            outcome.metadata["project_path"].as_str().unwrap(),
            canonical.to_string_lossy()
        );
        assert!(
            outcome.output.starts_with(&format!(
                "Session directory updated to {}.",
                canonical.display()
            )),
            "{}",
            outcome.output
        );
        let effective = session_work_directory(&state, &session_id).expect("session cwd");
        assert_eq!(effective, canonical);
        // Bash and file tools now run inside the switched project.
        let pwd = tools::execute("bash", &json!({ "command": "pwd" }), &effective).unwrap();
        assert!(
            shell_reports_directory(&pwd.output, &canonical),
            "{}",
            pwd.output
        );
        // A plain directory is accepted but reported as not a Harmony project.
        // Relative targets resolve from the switched directory.
        let plain = canonical.join("plain");
        fs::create_dir_all(&plain).unwrap();
        let plain_outcome = tools::execute_with_context(
            "switch_cwd",
            &json!({ "project_path": "plain" }),
            &effective,
            &context,
        )
        .unwrap();
        assert_eq!(plain_outcome.metadata["harmony_project"], false);
        assert!(
            plain_outcome
                .output
                .contains("not a HarmonyOS application project root")
        );
        assert_eq!(
            session_work_directory(&state, &session_id).unwrap(),
            fs::canonicalize(&plain).unwrap()
        );
        // Missing directories fail loudly and leave the previous target intact.
        let error = tools::execute_with_context(
            "switch_cwd",
            &json!({ "project_path": "missing-dir" }),
            &effective,
            &context,
        )
        .unwrap_err();
        assert!(error.contains("cannot switch project directory"), "{error}");
        assert_eq!(
            session_work_directory(&state, &session_id).unwrap(),
            fs::canonicalize(&plain).unwrap()
        );
        let _ = fs::remove_dir_all(dir);
    }

    fn definition_names(agent: &str, with_goal: bool) -> Vec<String> {
        tool_definitions(agent, with_goal)
            .into_iter()
            .filter_map(|definition| definition["function"]["name"].as_str().map(str::to_owned))
            .collect()
    }

    #[test]
    fn harmony_sdd_tools_are_exposed_only_in_build_mode() {
        let sdd_tools = ["spec_write", "verify_ui", "get_ui_verification_record"];
        let build = definition_names("build", false);
        for name in sdd_tools {
            assert!(build.contains(&name.to_owned()), "build is missing {name}");
        }
        for mode in ["plan", "ask", "debug", "dfx", "explore"] {
            let names = definition_names(mode, false);
            for name in sdd_tools {
                assert!(
                    !names.contains(&name.to_owned()),
                    "{mode} must not expose {name}"
                );
            }
        }
        let todo = tools::definitions()
            .into_iter()
            .find(|definition| definition["function"]["name"] == "todowrite")
            .expect("todowrite definition");
        let priority = &todo["function"]["parameters"]["properties"]["todos"]["items"]["properties"]
            ["priority"];
        assert_eq!(
            priority["enum"],
            json!(["high", "medium", "low"]),
            "todowrite must accept SDD priorities"
        );
        let question = tools::definitions()
            .into_iter()
            .find(|definition| definition["function"]["name"] == "question")
            .expect("question definition");
        assert!(
            question["function"]["parameters"]["properties"]
                .get("timeout_minutes")
                .is_some(),
            "question must accept the SDD timeout_minutes argument"
        );
    }

    #[test]
    fn harmony_sdd_permissions_follow_the_build_policy() {
        let empty = json!({});
        let spec = tools::permission_request(
            "spec_write",
            &json!({ "filePath": "/tmp/demo/spec.md", "content": "# spec" }),
            Path::new("/tmp"),
        )
        .unwrap();
        assert_eq!(spec.permission, "spec_write");
        assert!(matches!(
            evaluate_permission(&empty, &spec, "build"),
            Decision::Allow
        ));
        assert!(matches!(
            evaluate_permission(&empty, &spec, "plan"),
            Decision::Deny(_)
        ));
        let verify = tools::permission_request(
            "verify_ui",
            &json!({ "testPlan": "User Story 1: open the page" }),
            Path::new("/tmp"),
        )
        .unwrap();
        assert_eq!(verify.permission, "verify_ui");
        assert!(matches!(
            evaluate_permission(&empty, &verify, "build"),
            Decision::Allow
        ));
        assert!(matches!(
            evaluate_permission(&empty, &verify, "ask"),
            Decision::Deny(_)
        ));
        let record = tools::permission_request(
            "get_ui_verification_record",
            &json!({ "id": "abc", "dirname": "/tmp/out" }),
            Path::new("/tmp"),
        )
        .unwrap();
        assert_eq!(record.permission, "get_ui_verification_record");
        assert!(matches!(
            evaluate_permission(&empty, &record, "build"),
            Decision::Allow
        ));
        assert!(matches!(
            evaluate_permission(&empty, &record, "debug"),
            Decision::Deny(_)
        ));
    }

    #[test]
    fn active_goal_build_prompt_appends_the_sdd_workflow() {
        let (state, dir, _) = plan_test_state();
        let goal = json!({ "status": "active", "objective": "实现一个贪吃蛇游戏" });
        let goal_prompt = build_system_prompt(
            &state,
            &dir,
            "build",
            "deveco",
            "deepseek-v4",
            None,
            Some(&goal),
        );
        assert!(goal_prompt.contains("<sdd_workflow>"));
        assert!(goal_prompt.contains("spec-specify.md"));
        assert!(!goal_prompt.contains("{SDD_DIR}"));
        assert!(!goal_prompt.contains("{CONFIG_ROOT}/specs"));
        assert!(goal_prompt.contains("DevEco goal mode is active."));
        assert!(goal_prompt.contains("实现一个贪吃蛇游戏"));
        let plain = build_system_prompt(&state, &dir, "build", "deveco", "deepseek-v4", None, None);
        assert!(!plain.contains("<sdd_workflow>"));
        assert!(plain.contains("<deveco_mode>build</deveco_mode>"));
        let plan_goal = build_system_prompt(
            &state,
            &dir,
            "plan",
            "deveco",
            "deepseek-v4",
            None,
            Some(&goal),
        );
        assert!(!plan_goal.contains("<sdd_workflow>"));
        let _ = fs::remove_dir_all(dir);
    }
}
