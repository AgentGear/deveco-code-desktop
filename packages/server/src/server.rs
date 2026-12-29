use std::collections::HashMap;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use base64::Engine as _;
use futures_util::StreamExt as _;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::agent::{self, GoalSeed, UserPrompt};
use crate::deveco;
use crate::ids::{next_id, now_ms};
use crate::llm;
use crate::protocol;
use crate::providers;
use crate::state::AppState;

const TERMS_URL: &str = "https://legal.cloud.huawei.com/terms/scope/huawei/deveco-code/terms.htm?code=CN&language=zh-CN&branchid=0&contenttag=default";
const PRIVACY_URL: &str = "https://legal.cloud.huawei.com/terms/scope/huawei/deveco-code/privacy-statement.htm?code=CN&language=zh-CN&branchid=0&contenttag=default";
const AGREEMENT_VERSION: &str = "1";
const GOAL_COMMAND_DESCRIPTION: &str =
    "多轮推进目标：Goal 循环会持续推进并验证结果，直到调用 update_goal 标记完成";
const DEBUG_COMMAND_DESCRIPTION: &str = "debug ArkTS issues with runtime evidence [clear|status]";
const ANALYZE_COMMAND_DESCRIPTION: &str =
    "analyze and locate HarmonyOS app freeze and CPP/ArkTS crash FaultLogs";
const PROFILE_COMMAND_DESCRIPTION: &str =
    "analyze app cold-start performance: record, report, or compare runs";

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/event", get(event_stream))
        .route("/session", get(list_sessions).post(create_session))
        .route(
            "/session/{id}",
            get(get_session).delete(delete_session).patch(patch_session),
        )
        .route("/session/{id}/message", get(session_messages))
        .route("/session/{id}/prompt_async", post(prompt_async))
        .route("/session/{id}/command", post(run_command))
        .route("/session/{id}/abort", post(abort_session))
        .route("/session/{id}/summarize", post(summarize_session))
        .route("/session/{id}/revert", post(revert_session))
        .route("/session/{id}/unrevert", post(unrevert_session))
        .route("/session/{id}/fork", post(fork_session))
        .route("/session/{id}/goal", post(goal_command))
        .route("/permission/{id}/reply", post(permission_reply))
        .route("/question/{id}/reply", post(question_reply))
        .route("/config/providers", get(config_providers))
        .route("/provider/auth", get(provider_auth))
        .route("/provider/{id}/oauth/authorize", post(oauth_authorize))
        .route("/provider/{id}/oauth/callback", post(oauth_callback))
        .route("/provider/{id}/oauth/cancel", post(oauth_cancel))
        .route("/auth", get(auth_list))
        .route("/auth/{id}", put(auth_put).delete(auth_delete))
        .route("/provider-config/{id}", put(put_provider_config))
        .route(
            "/provider-config/{id}/model/{model_id}",
            delete(delete_provider_config_model),
        )
        .route(
            "/global/product-agreement",
            get(get_agreement).post(accept_agreement),
        )
        .route("/skill", get(list_skills))
        .route("/agent", get(list_agents))
        .route("/command", get(list_commands))
        .route("/mcp", get(list_mcp).post(add_mcp))
        .route("/mcp/{name}/connect", post(mcp_connect))
        .route("/mcp/{name}/disconnect", post(mcp_disconnect))
        .route("/mcp/{name}/auth/authenticate", post(mcp_authenticate))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            auth_middleware,
        ))
        .with_state(state)
}

fn ok(value: Value) -> Response {
    Json(value).into_response()
}

fn fail(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

#[allow(clippy::result_large_err)]
fn parse_body(bytes: &Bytes) -> Result<Value, Response> {
    if bytes.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice::<Value>(bytes).map_err(|error| {
        fail(
            StatusCode::BAD_REQUEST,
            format!("请求体不是有效 JSON：{error}"),
        )
    })
}

fn directory_from(
    query: &HashMap<String, String>,
    state: &AppState,
    session: Option<&Value>,
) -> PathBuf {
    if let Some(directory) = query
        .get("directory")
        .filter(|value| !value.trim().is_empty())
    {
        return PathBuf::from(directory);
    }
    if let Some(session) = session
        && let Some(directory) = session["directory"]
            .as_str()
            .filter(|value| !value.is_empty())
    {
        return PathBuf::from(directory);
    }
    state.config().directory_or_default(None)
}

fn secure_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0_u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Basic realm=\"deveco-server\"")],
        Json(json!({ "error": "unauthorized" })),
    )
        .into_response()
}

async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    if state.config().auth_required() {
        let authorization = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        let Some(encoded) = authorization.strip_prefix("Basic ") else {
            return unauthorized();
        };
        let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(encoded.trim()) else {
            return unauthorized();
        };
        let decoded = String::from_utf8_lossy(&decoded);
        let Some((username, password)) = decoded.split_once(':') else {
            return unauthorized();
        };
        let expected_password = state.config().password.as_deref().unwrap_or_default();
        if !secure_eq(username.as_bytes(), state.config().username.as_bytes())
            || !secure_eq(password.as_bytes(), expected_password.as_bytes())
        {
            return unauthorized();
        }
    }
    next.run(request).await
}

async fn health() -> Response {
    ok(json!({ "healthy": true }))
}

async fn event_stream(
    State(state): State<Arc<AppState>>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let receiver = state.events().subscribe();
    let connected = futures_util::stream::once(async {
        Ok::<Event, Infallible>(
            Event::default()
                .data(json!({ "type": "server.connected", "properties": {} }).to_string()),
        )
    });
    let updates = futures_util::stream::unfold(receiver, |mut receiver| async move {
        loop {
            match receiver.recv().await {
                Ok(value) => {
                    return Some((
                        Ok::<Event, Infallible>(Event::default().data(value.to_string())),
                        receiver,
                    ));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(connected.chain(updates)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(10))
            .text("ping"),
    )
}

async fn list_sessions(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let directory = directory_from(&query, &state, None);
    let directory = directory.to_string_lossy().into_owned();
    let sessions = state.store().list(Some(&directory));
    ok(Value::Array(sessions))
}

async fn create_session(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let directory = directory_from(&query, &state, None);
    let directory = directory.to_string_lossy().into_owned();
    let title = body["title"]
        .as_str()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("新对话");
    let agent = body["agent"]
        .as_str()
        .map(agent::normalize_mode)
        .unwrap_or_else(|| "build".to_owned());
    let info = protocol::new_session(&directory, title, &agent);
    {
        let mut store = state.store();
        store.insert_session(info.clone());
        store.persist_quietly();
    }
    ok(info)
}

async fn get_session(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let info = state.store().get(&id).map(|session| session.info.clone());
    match info {
        Some(info) => ok(info),
        None => fail(StatusCode::NOT_FOUND, "会话不存在"),
    }
}

async fn session_messages(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match state.store().messages_json(&id) {
        Some(messages) => ok(Value::Array(messages)),
        None => fail(StatusCode::NOT_FOUND, "会话不存在"),
    }
}

async fn delete_session(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let resolved = state.cancel_session(&id);
    publish_cancel_events(&state, &id, &resolved);
    let removed = {
        let mut store = state.store();
        let removed = store.remove(&id).is_some();
        if removed {
            store.persist_quietly();
        }
        removed
    };
    if removed {
        ok(json!(true))
    } else {
        fail(StatusCode::NOT_FOUND, "会话不存在")
    }
}

fn publish_cancel_events(state: &AppState, session_id: &str, resolved: &[(String, bool)]) {
    for (request_id, is_question) in resolved {
        if *is_question {
            state.events().publish(
                "question.rejected",
                json!({ "sessionID": session_id, "requestID": request_id }),
            );
        } else {
            state.events().publish(
                "permission.replied",
                json!({ "sessionID": session_id, "requestID": request_id, "reply": "reject" }),
            );
        }
    }
}

async fn patch_session(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let info = {
        let mut store = state.store();
        let Some(session) = store.get_mut(&id) else {
            return fail(StatusCode::NOT_FOUND, "会话不存在");
        };
        if let Some(title) = body["title"]
            .as_str()
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            session.info["title"] = json!(title);
        }
        if let Some(agent) = body["agent"]
            .as_str()
            .filter(|agent| !agent.trim().is_empty())
        {
            session.info["agent"] = json!(agent::normalize_mode(agent));
        }
        if let Some(permission) = body.get("permission").filter(|value| value.is_array()) {
            session.info["permission"] = permission.clone();
        }
        if let Some(time) = body["time"].as_object() {
            if !session.info["time"].is_object() {
                session.info["time"] = json!({});
            }
            for (key, value) in time {
                session.info["time"][key.as_str()] = value.clone();
            }
        }
        if let Some(metadata) = body["metadata"].as_object() {
            if !session.info["metadata"].is_object() {
                session.info["metadata"] = json!({});
            }
            for (key, value) in metadata {
                session.info["metadata"][key.as_str()] = value.clone();
            }
        }
        session.info["time"]["updated"] = json!(now_ms());
        let info = session.info.clone();
        store.persist_quietly();
        info
    };
    state.events().publish(
        "session.updated",
        json!({ "sessionID": id, "info": info.clone() }),
    );
    ok(info)
}

async fn prompt_async(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let session = state.store().get(&id).map(|session| session.info.clone());
    let Some(session) = session else {
        return fail(StatusCode::NOT_FOUND, "会话不存在");
    };
    let directory = directory_from(&query, &state, Some(&session));
    let parts = body["parts"].as_array().cloned();
    let text = parts
        .as_ref()
        .map(|parts| {
            parts
                .iter()
                .filter(|part| part["type"].as_str() == Some("text"))
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .unwrap_or_default();
    if text.trim().is_empty() && parts.as_ref().is_none_or(|parts| parts.is_empty()) {
        return fail(StatusCode::BAD_REQUEST, "消息内容不能为空");
    }
    let model = body["model"]["providerID"]
        .as_str()
        .zip(body["model"]["modelID"].as_str())
        .map(|(provider, model)| (provider.to_owned(), model.to_owned()));
    let variant = body["variant"].as_str().map(ToOwned::to_owned);
    let agent = body["agent"]
        .as_str()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| session["agent"].as_str().unwrap_or("build").to_owned());
    let prompt = UserPrompt {
        text,
        parts,
        message_id: body["messageID"].as_str().map(ToOwned::to_owned),
        model,
        variant,
        agent,
    };
    match agent::enqueue_prompt(&state, &id, &directory, prompt, None) {
        Ok(message) => ok(message),
        Err(error) => fail(StatusCode::BAD_REQUEST, error),
    }
}

async fn run_command(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let session = state.store().get(&id).map(|session| session.info.clone());
    let Some(session) = session else {
        return fail(StatusCode::NOT_FOUND, "会话不存在");
    };
    let directory = directory_from(&query, &state, Some(&session));
    let name = body["command"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    if name.is_empty() {
        return fail(StatusCode::BAD_REQUEST, "缺少 command");
    }
    let arguments = body["arguments"].as_str().unwrap_or_default();
    let local = providers::load_config(state.config(), &directory);
    let mut definition = local["command"][name.as_str()].clone();
    if !definition.is_object() && name == "goal" {
        definition = json!({
            "description": GOAL_COMMAND_DESCRIPTION,
            "template": "$ARGUMENTS",
            "loop": true,
        });
    }
    if !definition.is_object() && name == "debug" {
        definition = json!({
            "description": DEBUG_COMMAND_DESCRIPTION,
            "template": crate::prompts::debug_command("$ARGUMENTS"),
            "agent": "debug",
        });
    }
    if !definition.is_object() && name == "analyze" {
        definition = json!({
            "description": ANALYZE_COMMAND_DESCRIPTION,
            "template": crate::prompts::analyze_command("$ARGUMENTS"),
            "agent": "dfx",
            "subtask": true,
        });
    }
    if !definition.is_object() && name == "profile" {
        definition = json!({
            "description": PROFILE_COMMAND_DESCRIPTION,
            "template": crate::prompts::profile_command("$ARGUMENTS"),
            "agent": "dfx",
            "subtask": true,
        });
    }
    if !definition.is_object() {
        return fail(StatusCode::NOT_FOUND, format!("未知命令：/{name}"));
    }
    if name == "debug"
        && let Some(response) = debug_command_response(&state, &id, &session, arguments)
    {
        return response;
    }
    let template = definition["template"].as_str().unwrap_or("$ARGUMENTS");
    let text = if template.trim().is_empty() {
        arguments.to_owned()
    } else {
        template.replace("$ARGUMENTS", arguments)
    };
    let loop_mode = definition["loop"].as_bool().unwrap_or(false);
    let agent = definition["agent"]
        .as_str()
        .map(agent::normalize_mode)
        .unwrap_or_else(|| agent::normalize_mode(session["agent"].as_str().unwrap_or("build")));
    let model = match &body["model"] {
        Value::String(model) => model
            .split_once('/')
            .map(|(provider, model)| (provider.to_owned(), model.to_owned())),
        Value::Object(map) => map["providerID"]
            .as_str()
            .zip(map["modelID"].as_str())
            .map(|(provider, model)| (provider.to_owned(), model.to_owned())),
        _ => None,
    };
    let variant = body["variant"].as_str().map(ToOwned::to_owned);
    let goal = loop_mode.then(|| GoalSeed {
        objective: if arguments.trim().is_empty() {
            text.clone()
        } else {
            arguments.trim().to_owned()
        },
        command: name.clone(),
        agent: agent.clone(),
    });
    let prompt = UserPrompt {
        text,
        parts: None,
        message_id: body["messageID"].as_str().map(ToOwned::to_owned),
        model,
        variant,
        agent,
    };
    match agent::enqueue_prompt(&state, &id, &directory, prompt, goal) {
        Ok(message) => ok(message),
        Err(error) => fail(StatusCode::BAD_REQUEST, error),
    }
}

async fn abort_session(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let resolved = state.cancel_session(&id);
    publish_cancel_events(&state, &id, &resolved);
    interrupt_pending_parts(&state, &id);
    let events = state.events();
    events.publish(
        "session.status",
        json!({ "sessionID": id, "status": { "type": "idle" } }),
    );
    events.publish("session.idle", json!({ "sessionID": id }));
    ok(json!({ "aborted": true }))
}

fn mode_display_name(mode: &str) -> &'static str {
    match agent::normalize_mode(mode).as_str() {
        "plan" => "Plan",
        "ask" => "Ask",
        "debug" => "Debug",
        "dfx" => "DFX",
        _ => "Build",
    }
}

/// `/debug status` and `/debug clear` reply inline: write a short assistant
/// message to the session and stream it, so the transcript shows the outcome.
fn debug_reply(state: &Arc<AppState>, session_id: &str, session: &Value, text: String) -> Response {
    let now = now_ms();
    let provider_id = session["model"]["providerID"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let model_id = session["model"]["modelID"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let directory = session["directory"].as_str().unwrap_or_default().to_owned();
    let agent = agent::normalize_mode(session["agent"].as_str().unwrap_or("build"));
    let display_mode = session["metadata"]["deveco_debug"]["mode"]
        .as_str()
        .map(agent::normalize_mode)
        .unwrap_or_else(|| agent.clone());
    let info = json!({
        "id": next_id("msg"),
        "sessionID": session_id,
        "role": "assistant",
        "time": { "created": now, "completed": now },
        "mode": display_mode,
        "agent": agent,
        "modelID": model_id,
        "providerID": provider_id,
        "path": { "cwd": directory, "root": directory },
        "cost": 0,
        "tokens": { "input": 0, "output": 0, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
    });
    let message_id = info["id"].as_str().unwrap_or_default().to_owned();
    let mut part = protocol::text_part(session_id, &message_id, &text);
    part["time"] = json!({ "start": now, "end": now });
    {
        let mut store = state.store();
        store.add_message(session_id, info.clone(), vec![part.clone()]);
        store.touch(session_id);
        store.persist_quietly();
    }
    let events = state.events();
    events.publish(
        "message.updated",
        json!({ "sessionID": session_id, "info": info }),
    );
    events.publish(
        "message.part.updated",
        json!({ "sessionID": session_id, "part": part }),
    );
    // 回显消息（如「已退出调试模式」）是一次性写入的，没有后续的模型流事件；
    // 补发 idle 让客户端把这条助手消息从「生成中」收敛为已完成。
    events.publish(
        "session.status",
        json!({ "sessionID": session_id, "status": { "type": "idle" } }),
    );
    events.publish("session.idle", json!({ "sessionID": session_id }));
    ok(json!({ "info": info, "parts": [part] }))
}

/// Sticky `/debug` command, ported from upstream `SessionAgentModeDebug`:
/// `/debug <condition>` enters the debug agent, `/debug clear` restores the
/// previous mode and `/debug status` reports the active condition.
fn debug_command_response(
    state: &Arc<AppState>,
    session_id: &str,
    session: &Value,
    arguments: &str,
) -> Option<Response> {
    let condition = arguments.trim();
    let sub = condition.to_ascii_lowercase();
    let active = session
        .get("metadata")
        .and_then(|metadata| metadata.get("deveco_debug"))
        .filter(|debug| debug.is_object())
        .cloned();
    if sub == "clear" {
        let Some(debug) = active else {
            return Some(debug_reply(
                state,
                session_id,
                session,
                "当前未处于调试模式。".to_owned(),
            ));
        };
        let restore = debug["mode"]
            .as_str()
            .map(agent::normalize_mode)
            .unwrap_or_else(|| "build".to_owned());
        let info = {
            let mut store = state.store();
            let Some(entry) = store.get_mut(session_id) else {
                return Some(fail(StatusCode::NOT_FOUND, "会话不存在"));
            };
            if let Some(metadata) = entry.info["metadata"].as_object_mut() {
                metadata.remove("deveco_debug");
            }
            entry.info["agent"] = json!(restore);
            let info = entry.info.clone();
            store.touch(session_id);
            store.persist_quietly();
            info
        };
        state.events().publish(
            "session.updated",
            json!({ "sessionID": session_id, "info": info }),
        );
        // 对齐上游 `SessionAgentModeDebug.handleDebugCommand` 的 clear 分支：退出调试时
        // 中止仍在运行的调试任务。被取消的运行不会自行发送 session.idle，这里显式补发，
        // 客户端才能从忙碌态回到空闲并显示「已退出调试模式」。
        if state.is_session_running(session_id) {
            let resolved = state.cancel_session(session_id);
            publish_cancel_events(state, session_id, &resolved);
            interrupt_pending_parts(state, session_id);
            let events = state.events();
            events.publish(
                "session.status",
                json!({ "sessionID": session_id, "status": { "type": "idle" } }),
            );
            events.publish("session.idle", json!({ "sessionID": session_id }));
        }
        let updated = state
            .store()
            .get(session_id)
            .map(|entry| entry.info.clone())
            .unwrap_or_else(|| session.clone());
        return Some(debug_reply(
            state,
            session_id,
            &updated,
            format!(
                "已退出调试模式，已恢复为 {} 模式。",
                mode_display_name(&restore)
            ),
        ));
    }
    if sub == "status" {
        let text = match active {
            Some(debug) => {
                let condition = debug["condition"].as_str().unwrap_or_default().trim();
                if condition.is_empty() {
                    "当前处于调试模式（未设置具体条件）。使用 /debug clear 退出。".to_owned()
                } else {
                    format!("当前处于调试模式（条件：{condition}）。使用 /debug clear 退出。")
                }
            }
            None => "当前未处于调试模式。".to_owned(),
        };
        return Some(debug_reply(state, session_id, session, text));
    }
    if condition.is_empty()
        && let Some(debug) = active
    {
        let condition = debug["condition"].as_str().unwrap_or_default().trim();
        let text = if condition.is_empty() {
            "当前处于调试模式（未设置具体条件）。使用 /debug clear 退出。".to_owned()
        } else {
            format!("当前处于调试模式（条件：{condition}）。使用 /debug clear 退出。")
        };
        return Some(debug_reply(state, session_id, session, text));
    }
    let mode = active
        .as_ref()
        .and_then(|debug| debug["mode"].as_str())
        .map(agent::normalize_mode)
        .unwrap_or_else(|| agent::normalize_mode(session["agent"].as_str().unwrap_or("build")));
    let info = {
        let mut store = state.store();
        let Some(entry) = store.get_mut(session_id) else {
            return Some(fail(StatusCode::NOT_FOUND, "会话不存在"));
        };
        if !entry.info["metadata"].is_object() {
            entry.info["metadata"] = json!({});
        }
        entry.info["metadata"]["deveco_debug"] = json!({
            "condition": condition,
            "agent": "debug",
            "mode": mode,
            "updatedAt": now_ms(),
        });
        entry.info["agent"] = json!("debug");
        let info = entry.info.clone();
        store.touch(session_id);
        store.persist_quietly();
        info
    };
    state.events().publish(
        "session.updated",
        json!({ "sessionID": session_id, "info": info }),
    );
    None
}

fn interrupt_pending_parts(state: &AppState, session_id: &str) {
    let mut changed = Vec::new();
    {
        let mut store = state.store();
        let Some(session) = store.get_mut(session_id) else {
            return;
        };
        for message in session.messages.iter_mut() {
            for part in message.parts.iter_mut() {
                if part["type"].as_str() != Some("tool") {
                    continue;
                }
                let status = part["state"]["status"].as_str().unwrap_or_default();
                if !matches!(status, "running" | "pending") {
                    continue;
                }
                part["state"]["status"] = json!("error");
                part["state"]["error"] = json!("已中断");
                if !part["state"]["time"].is_object() {
                    part["state"]["time"] = json!({});
                }
                part["state"]["time"]["end"] = json!(now_ms());
                changed.push(part.clone());
            }
        }
        if !changed.is_empty() {
            store.touch(session_id);
            store.persist_quietly();
        }
    }
    for part in changed {
        state.events().publish(
            "message.part.updated",
            json!({ "sessionID": session_id, "part": part }),
        );
    }
}

async fn revert_session(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let message_id = body["messageID"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let info = {
        let mut store = state.store();
        let Some(session) = store.get_mut(&id) else {
            return fail(StatusCode::NOT_FOUND, "会话不存在");
        };
        session.info["revert"] = json!({ "messageID": message_id });
        session.info["time"]["updated"] = json!(now_ms());
        let info = session.info.clone();
        store.persist_quietly();
        info
    };
    state.events().publish(
        "session.updated",
        json!({ "sessionID": id, "info": info.clone() }),
    );
    ok(info)
}

async fn unrevert_session(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let info = {
        let mut store = state.store();
        let Some(session) = store.get_mut(&id) else {
            return fail(StatusCode::NOT_FOUND, "会话不存在");
        };
        if let Some(root) = session.info.as_object_mut() {
            root.remove("revert");
        }
        session.info["time"]["updated"] = json!(now_ms());
        let info = session.info.clone();
        store.persist_quietly();
        info
    };
    state.events().publish(
        "session.updated",
        json!({ "sessionID": id, "info": info.clone() }),
    );
    ok(info)
}

async fn fork_session(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let boundary = body["messageID"].as_str().map(ToOwned::to_owned);
    let (source_info, source_messages) = {
        let store = state.store();
        let Some(session) = store.get(&id) else {
            return fail(StatusCode::NOT_FOUND, "会话不存在");
        };
        (session.info.clone(), session.messages.clone())
    };
    let title = format!("{} (分叉)", source_info["title"].as_str().unwrap_or("会话"));
    let mut info = protocol::new_session(
        source_info["directory"].as_str().unwrap_or_default(),
        &title,
        source_info["agent"].as_str().unwrap_or("build"),
    );
    if source_info["model"].is_object() {
        info["model"] = source_info["model"].clone();
    }
    if source_info["permission"].is_array() {
        info["permission"] = source_info["permission"].clone();
    }
    let mut copied = Vec::new();
    for mut message in source_messages {
        let original_id = message.info["id"].as_str().unwrap_or_default().to_owned();
        if let Some(boundary) = boundary.as_deref()
            && original_id.as_str() > boundary
        {
            break;
        }
        let new_message_id = next_id("msg");
        message.info["id"] = json!(new_message_id);
        message.info["sessionID"] = json!(info["id"]);
        for part in message.parts.iter_mut() {
            part["id"] = json!(next_id("prt"));
            part["sessionID"] = json!(info["id"]);
            part["messageID"] = json!(new_message_id);
        }
        copied.push(message);
    }
    {
        let mut store = state.store();
        store.insert_session(info.clone());
        for message in copied {
            store.add_message(
                info["id"].as_str().unwrap_or_default(),
                message.info,
                message.parts,
            );
        }
        store.persist_quietly();
    }
    state.events().publish(
        "session.updated",
        json!({ "sessionID": info["id"], "info": info.clone() }),
    );
    ok(info)
}

async fn goal_command(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let action = body["action"].as_str().unwrap_or_default();
    let info = {
        let mut store = state.store();
        let Some(session) = store.get_mut(&id) else {
            return fail(StatusCode::NOT_FOUND, "会话不存在");
        };
        if !session.info["metadata"].is_object() {
            session.info["metadata"] = json!({});
        }
        let now = now_ms();
        match action {
            "stop" => {
                if let Some(goal) = session.info["metadata"]["deveco_goal"].as_object_mut() {
                    goal.insert("status".to_owned(), json!("paused"));
                    goal.insert("updatedAt".to_owned(), json!(now));
                    goal.insert("reason".to_owned(), Value::Null);
                }
            }
            "resume" => {
                if let Some(goal) = session.info["metadata"]["deveco_goal"].as_object_mut() {
                    goal.insert("status".to_owned(), json!("active"));
                    goal.insert("updatedAt".to_owned(), json!(now));
                    goal.insert("reason".to_owned(), Value::Null);
                }
            }
            "clear" => {
                if let Some(metadata) = session.info["metadata"].as_object_mut() {
                    metadata.remove("deveco_goal");
                }
            }
            other => {
                return fail(StatusCode::BAD_REQUEST, format!("未知目标操作：{other}"));
            }
        }
        session.info["time"]["updated"] = json!(now);
        let info = session.info.clone();
        store.persist_quietly();
        info
    };
    state.events().publish(
        "session.updated",
        json!({ "sessionID": id, "info": info.clone() }),
    );
    let goal = info["metadata"]["deveco_goal"].clone();
    ok(json!({ "goal": if goal.is_object() { goal } else { Value::Null } }))
}

async fn permission_reply(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let reply = body["reply"]
        .as_str()
        .filter(|reply| matches!(*reply, "once" | "always" | "reject"))
        .unwrap_or("reject")
        .to_owned();
    match state.reply_permission(&id, &reply) {
        Ok(session_id) => {
            if let Some(session_id) = session_id {
                state.events().publish(
                    "permission.replied",
                    json!({ "sessionID": session_id, "requestID": id, "reply": reply }),
                );
            }
            ok(json!(true))
        }
        Err(error) => fail(StatusCode::BAD_REQUEST, error),
    }
}

async fn question_reply(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let answers: Vec<Vec<String>> = body["answers"]
        .as_array()
        .map(|answers| {
            answers
                .iter()
                .map(|answer| {
                    answer
                        .as_array()
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .map(ToOwned::to_owned)
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .collect()
        })
        .unwrap_or_default();
    match state.reply_question(&id, &answers) {
        Ok(session_id) => {
            if let Some(session_id) = session_id {
                state.events().publish(
                    "question.replied",
                    json!({ "sessionID": session_id, "requestID": id }),
                );
            }
            ok(json!(true))
        }
        Err(error) => fail(StatusCode::BAD_REQUEST, error),
    }
}

async fn config_providers(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let directory = directory_from(&query, &state, None);
    ok(state.providers_response(&directory))
}

async fn provider_auth(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let directory = directory_from(&query, &state, None);
    let mut methods = providers::provider_auth_methods(state.catalog());
    if let Some(map) = methods.as_object_mut() {
        map.insert(
            deveco::PROVIDER_ID.to_owned(),
            deveco::provider_auth_methods(),
        );
        let mut local = providers::load_config(state.config(), &directory);
        providers::merge_custom_providers(
            &mut local,
            &providers::load_custom_providers(state.config()),
        );
        if let Some(configured) = local["provider"].as_object() {
            for id in configured.keys() {
                map.entry(id.clone()).or_insert_with(|| {
                    json!([{
                        "type": "api",
                        "label": "API Key",
                        "prompts": [{
                            "type": "text",
                            "key": "key",
                            "message": format!("输入 {id} 的 API Key"),
                        }]
                    }])
                });
            }
        }
    }
    ok(methods)
}

async fn auth_list(State(state): State<Arc<AppState>>) -> Response {
    ok(state.auth().list_json())
}

async fn auth_put(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let kind = body["type"].as_str().unwrap_or("api");
    if kind == "api" {
        let key = body["key"].as_str().unwrap_or_default().trim();
        if key.is_empty() {
            return fail(StatusCode::BAD_REQUEST, "API Key 不能为空");
        }
        let metadata = body.get("metadata").filter(|value| value.is_object());
        state.auth().set_api_key(&id, key, metadata);
    } else {
        state.auth().set(&id, body.clone());
    }
    if let Err(error) = state.auth().save() {
        return fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("保存凭据失败：{error}"),
        );
    }
    ok(json!(true))
}

async fn auth_delete(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    let removed = state.auth().remove(&id);
    if removed && let Err(error) = state.auth().save() {
        return fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("保存凭据失败：{error}"),
        );
    }
    if id == deveco::PROVIDER_ID {
        state.cancel_deveco_login();
        deveco::clear_model_cache(&state);
    }
    ok(json!(removed))
}

async fn put_provider_config(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let request = providers::CustomModelRequest {
        provider_id: id,
        provider_name: body["name"].as_str().map(ToOwned::to_owned),
        base_url: body["base_url"].as_str().map(ToOwned::to_owned),
        api_key: body["api_key"].as_str().map(ToOwned::to_owned),
        model_id: body["model_id"].as_str().unwrap_or_default().to_owned(),
        model_name: body["model_name"].as_str().map(ToOwned::to_owned),
        context_limit: body["context_limit"].as_u64(),
    };
    let mut auth = state.auth();
    match providers::add_custom_model(state.config(), state.catalog(), &mut auth, request) {
        Ok(()) => ok(json!(true)),
        Err(message) => fail(StatusCode::BAD_REQUEST, message),
    }
}

async fn delete_provider_config_model(
    State(state): State<Arc<AppState>>,
    AxumPath((id, model_id)): AxumPath<(String, String)>,
) -> Response {
    let mut auth = state.auth();
    match providers::remove_custom_model(state.config(), state.catalog(), &mut auth, &id, &model_id)
    {
        Ok(()) => ok(json!(true)),
        Err(message) => fail(StatusCode::BAD_REQUEST, message),
    }
}

async fn oauth_authorize(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if id != deveco::PROVIDER_ID {
        return fail(StatusCode::BAD_REQUEST, "该 Provider 仅支持 API Key 登录");
    }
    let config = deveco::LoginConfig::from_env();
    match deveco::begin_login(&config) {
        Ok((authorization, pending)) => {
            state.set_deveco_login(pending);
            ok(authorization)
        }
        Err(error) => fail(StatusCode::BAD_REQUEST, error),
    }
}

async fn oauth_callback(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if id != deveco::PROVIDER_ID {
        return fail(StatusCode::BAD_REQUEST, "该 Provider 仅支持 API Key 登录");
    }
    let Some(pending) = state.deveco_login() else {
        return fail(StatusCode::BAD_REQUEST, "没有进行中的 DevEco Code 登录");
    };
    let pending_state = pending.state().to_owned();
    let result = tokio::task::spawn_blocking(move || pending.wait()).await;
    state.clear_deveco_login(&pending_state);
    match result {
        Ok(Ok(value)) => {
            {
                let mut auth = state.auth();
                auth.set(deveco::PROVIDER_ID, value);
                if let Err(error) = auth.save() {
                    return fail(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("保存登录凭证失败：{error}"),
                    );
                }
            }
            deveco::clear_model_cache(&state);
            ok(json!(true))
        }
        Ok(Err(error)) => fail(StatusCode::BAD_REQUEST, error),
        Err(error) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("等待 DevEco Code 登录失败：{error}"),
        ),
    }
}

async fn oauth_cancel(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if id == deveco::PROVIDER_ID {
        state.cancel_deveco_login();
    }
    ok(json!(true))
}

fn agreement_response(state: &AppState) -> Value {
    let agreement = state.agreement();
    let mut value = json!({
        "version": AGREEMENT_VERSION,
        "termsUrl": TERMS_URL,
        "privacyUrl": PRIVACY_URL,
        "accepted": agreement.accepted,
        "upload": { "state": "local" },
    });
    if let Some(accepted_at) = agreement.accepted_at {
        value["acceptedAt"] = json!(accepted_at);
    }
    value
}

async fn get_agreement(State(state): State<Arc<AppState>>) -> Response {
    ok(agreement_response(&state))
}

async fn accept_agreement(State(state): State<Arc<AppState>>, body: Bytes) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let version = body["version"].as_str().unwrap_or_default();
    if version != AGREEMENT_VERSION {
        return fail(StatusCode::CONFLICT, "产品协议版本已变化，请重新查看并同意");
    }
    if body["accepted"].as_bool().unwrap_or(true) {
        state.set_agreement(now_ms());
    }
    ok(agreement_response(&state))
}

async fn list_skills(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let directory = directory_from(&query, &state, None);
    let config = state.config();
    let skills: Vec<Value> = crate::skills::collect(
        &directory,
        &config.data_dir,
        config.resources_dir.as_deref(),
    )
    .into_iter()
    .map(|skill| {
        json!({
            "name": skill.name,
            "description": skill.description,
            "location": skill.location.to_string_lossy(),
            "content": skill.content,
        })
    })
    .collect();
    ok(Value::Array(skills))
}

async fn list_agents() -> Response {
    ok(json!([
        {
            "id": "build",
            "name": "Build",
            "description": "默认执行模式，可编辑文件并调用工具",
            "mode": "primary",
        },
        {
            "id": "plan",
            "name": "Plan",
            "description": "禁止编辑文件，专注拆解需求与方案",
            "mode": "primary",
        },
        {
            "id": "ask",
            "name": "Ask",
            "description": "HarmonyOS Q&A primary agent. Answers HarmonyOS development questions from the local docs knowledge base, via web search, and project questions by reading local context (read-only, no edits).",
            "mode": "primary",
        },
        {
            "id": "debug",
            "name": "Debug",
            "description": "Sticky ArkTS debugging mode triggered by /debug",
            "mode": "primary",
            "hidden": true,
        },
        {
            "id": "dfx",
            "name": "DFX",
            "description": "HarmonyOS fault and cold-start analysis agent used by /analyze and /profile",
            "mode": "primary",
            "hidden": true,
        },
        {
            "id": "explore",
            "name": "Explore",
            "description": "只读探索代码库并汇总发现",
            "mode": "subagent",
        },
        {
            "id": "general",
            "name": "General",
            "description": "General-purpose agent for researching complex questions and executing multi-step tasks.",
            "mode": "subagent",
        }
    ]))
}

async fn list_commands(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let directory = directory_from(&query, &state, None);
    let local = providers::load_config(state.config(), &directory);
    let mut commands = Vec::new();
    let mut has_goal = false;
    if let Some(configured) = local["command"].as_object() {
        for (name, definition) in configured {
            if name == "goal" {
                has_goal = true;
            }
            if !definition.is_object() {
                continue;
            }
            let mut entry = json!({
                "name": name,
                "description": definition["description"].as_str().unwrap_or_default(),
                "source": "command",
                "subtask": definition["subtask"].as_bool().unwrap_or(false),
                "loop": definition["loop"].as_bool().unwrap_or(false),
            });
            if let Some(agent) = definition["agent"].as_str() {
                entry["agent"] = json!(agent);
            }
            if let Some(model) = definition["model"].as_str() {
                entry["model"] = json!(model);
            }
            if let Some(hints) = definition["hints"].as_array() {
                entry["hints"] = Value::Array(hints.clone());
            }
            commands.push(entry);
        }
    }
    if !has_goal {
        commands.push(json!({
            "name": "goal",
            "description": GOAL_COMMAND_DESCRIPTION,
            "source": "command",
            "subtask": false,
            "loop": true,
        }));
    }
    if !commands
        .iter()
        .any(|command| command["name"].as_str() == Some("debug"))
    {
        commands.push(json!({
            "name": "debug",
            "description": DEBUG_COMMAND_DESCRIPTION,
            "source": "command",
            "subtask": false,
            "agent": "debug",
        }));
    }
    for (name, description) in [
        ("analyze", ANALYZE_COMMAND_DESCRIPTION),
        ("profile", PROFILE_COMMAND_DESCRIPTION),
    ] {
        if !commands
            .iter()
            .any(|command| command["name"].as_str() == Some(name))
        {
            commands.push(json!({
                "name": name,
                "description": description,
                "source": "command",
                "subtask": true,
                "agent": "dfx",
            }));
        }
    }
    ok(Value::Array(commands))
}

async fn mcp_blocking<F>(state: &Arc<AppState>, directory: &Path, task: F) -> Response
where
    F: FnOnce(&AppState, &Path) -> Result<Value, String> + Send + 'static,
{
    let state = Arc::clone(state);
    let directory = directory.to_path_buf();
    match tokio::task::spawn_blocking(move || task(&state, &directory)).await {
        Ok(Ok(value)) => ok(value),
        Ok(Err(message)) => fail(StatusCode::BAD_REQUEST, message),
        Err(_) => fail(StatusCode::INTERNAL_SERVER_ERROR, "MCP 操作失败"),
    }
}

async fn list_mcp(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let directory = directory_from(&query, &state, None);
    mcp_blocking(&state, &directory, |state, directory| {
        Ok(state.mcp_servers(directory))
    })
    .await
}

async fn add_mcp(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let directory = directory_from(&query, &state, None);
    let name = body["name"].as_str().unwrap_or_default().trim().to_owned();
    if name.is_empty() {
        return fail(StatusCode::BAD_REQUEST, "缺少 name");
    }
    let config = body["config"].clone();
    mcp_blocking(&state, &directory, move |state, directory| {
        state.mcp_add(directory, &name, config)
    })
    .await
}

async fn mcp_connect(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let directory = directory_from(&query, &state, None);
    mcp_blocking(&state, &directory, move |state, directory| {
        state.mcp_connect(directory, &name)
    })
    .await
}

async fn mcp_disconnect(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let directory = directory_from(&query, &state, None);
    mcp_blocking(&state, &directory, move |state, directory| {
        state.mcp_disconnect(directory, &name)
    })
    .await
}

async fn mcp_authenticate(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let directory = directory_from(&query, &state, None);
    mcp_blocking(&state, &directory, move |state, directory| {
        state.mcp_authenticate(directory, &name)
    })
    .await
}

async fn summarize_session(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let body = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let session = state.store().get(&id).map(|session| session.info.clone());
    let Some(session) = session else {
        return fail(StatusCode::NOT_FOUND, "会话不存在");
    };
    let directory = directory_from(&query, &state, Some(&session));
    let provider_id = body["providerID"]
        .as_str()
        .or_else(|| session["model"]["providerID"].as_str())
        .unwrap_or_default()
        .to_owned();
    let model_id = body["modelID"]
        .as_str()
        .or_else(|| session["model"]["modelID"].as_str())
        .unwrap_or_default()
        .to_owned();
    if provider_id.is_empty() || model_id.is_empty() {
        return fail(StatusCode::BAD_REQUEST, "缺少模型信息，无法压缩会话");
    }
    let auto = body["auto"].as_bool().unwrap_or(false);
    let state_for_task = Arc::clone(&state);
    let session_for_task = id.clone();
    let result = tokio::task::spawn_blocking(move || {
        summarize_blocking(
            &state_for_task,
            &session_for_task,
            &directory,
            &provider_id,
            &model_id,
            auto,
        )
    })
    .await;
    match result {
        Ok(Ok(())) => ok(json!(true)),
        Ok(Err(error)) => fail(StatusCode::INTERNAL_SERVER_ERROR, error),
        Err(error) => fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("压缩任务失败：{error}"),
        ),
    }
}

fn summarize_blocking(
    state: &AppState,
    session_id: &str,
    directory: &Path,
    provider_id: &str,
    model_id: &str,
    auto: bool,
) -> Result<(), String> {
    let reason = if auto { "auto" } else { "manual" };
    let input_id = next_id("cmp");
    let resolved = state.resolve_model(directory, session_id, provider_id, model_id)?;
    {
        let mut store = state.store();
        let session = store
            .get_mut(session_id)
            .ok_or_else(|| "会话不存在".to_owned())?;
        if !session.info["time"].is_object() {
            session.info["time"] = json!({});
        }
        session.info["time"]["compacting"] = json!(now_ms());
        let info = session.info.clone();
        store.persist_quietly();
        drop(store);
        state.events().publish(
            "session.updated",
            json!({ "sessionID": session_id, "info": info }),
        );
    }
    state.events().publish(
        "session.compaction.started",
        json!({ "sessionID": session_id, "inputID": input_id, "reason": reason }),
    );
    let transcript = {
        let store = state.store();
        let session = store
            .get(session_id)
            .ok_or_else(|| "会话不存在".to_owned())?;
        let mut transcript = String::new();
        for message in &session.messages {
            let role = message.info["role"].as_str().unwrap_or_default();
            if message.info["summary"].as_bool() == Some(true) {
                continue;
            }
            let text = message
                .parts
                .iter()
                .filter(|part| part["type"].as_str() == Some("text"))
                .filter_map(|part| part["text"].as_str())
                .filter(|text| !text.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            if text.trim().is_empty() {
                continue;
            }
            transcript.push_str(role);
            transcript.push_str(": ");
            transcript.push_str(text.trim());
            transcript.push_str("\n\n");
        }
        transcript
    };
    let mut transcript = transcript;
    if transcript.chars().count() > 160_000 {
        let mut start = transcript.len() - 160_000;
        while start < transcript.len() && !transcript.is_char_boundary(start) {
            start += 1;
        }
        transcript = transcript[start..].to_owned();
    }
    let summary_system = "You are a concise conversation summarizer for a coding agent. Summarize the conversation so another model can continue the work. Keep user goals, decisions, constraints, files changed, verification results and open questions.";
    let messages = vec![json!({
        "role": "user",
        "content": format!("Summarize the following conversation:\n\n{transcript}"),
    })];
    let mut summary = String::new();
    let stream_result = llm::stream_chat(
        &resolved,
        None,
        summary_system,
        &messages,
        &[],
        &mut |event| {
            if let llm::LlmEvent::TextDelta(delta) = event {
                summary.push_str(&delta);
                state.events().publish(
                    "session.compaction.delta",
                    json!({ "sessionID": session_id, "inputID": input_id, "text": delta }),
                );
            }
            true
        },
    );
    if let Err(error) = stream_result {
        clear_compacting(state, session_id);
        state.events().publish(
            "session.compaction.failed",
            json!({
                "sessionID": session_id,
                "inputID": input_id,
                "reason": reason,
                "error": { "message": error.clone() },
            }),
        );
        return Err(error);
    }
    let summary = if summary.trim().is_empty() {
        "(空摘要)".to_owned()
    } else {
        summary.trim().to_owned()
    };
    let now = now_ms();
    let message_id = next_id("msg");
    let info = json!({
        "id": message_id,
        "sessionID": session_id,
        "role": "assistant",
        "summary": true,
        "time": { "created": now, "completed": now },
        "providerID": provider_id,
        "modelID": model_id,
        "agent": "summary",
        "tokens": { "input": 0, "output": 0, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
    });
    let part = protocol::text_part(session_id, &message_id, &summary);
    let session_snapshot = {
        let mut store = state.store();
        let Some(session) = store.get_mut(session_id) else {
            return Err("会话不存在".to_owned());
        };
        if let Some(time) = session.info["time"].as_object_mut() {
            time.remove("compacting");
            time.insert("updated".to_owned(), json!(now));
        }
        let snapshot = session.info.clone();
        store.add_message(session_id, info.clone(), vec![part.clone()]);
        store.persist_quietly();
        snapshot
    };
    state.events().publish(
        "message.updated",
        json!({ "sessionID": session_id, "info": info }),
    );
    state.events().publish(
        "message.part.updated",
        json!({ "sessionID": session_id, "part": part }),
    );
    state.events().publish(
        "session.updated",
        json!({ "sessionID": session_id, "info": session_snapshot }),
    );
    state.events().publish(
        "session.compacted",
        json!({ "sessionID": session_id, "reason": reason }),
    );
    state.events().publish(
        "session.compaction.ended",
        json!({
            "sessionID": session_id,
            "inputID": input_id,
            "reason": reason,
            "text": summary,
        }),
    );
    Ok(())
}

fn clear_compacting(state: &AppState, session_id: &str) {
    let snapshot = {
        let mut store = state.store();
        let Some(session) = store.get_mut(session_id) else {
            return;
        };
        if let Some(time) = session.info["time"].as_object_mut() {
            time.remove("compacting");
            time.insert("updated".to_owned(), json!(now_ms()));
        }
        let snapshot = session.info.clone();
        store.persist_quietly();
        snapshot
    };
    state.events().publish(
        "session.updated",
        json!({ "sessionID": session_id, "info": snapshot }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_frontmatter_extracts_name_and_description() {
        let content = "---\nname: demo\ndescription: \"Demo skill\"\n---\nbody";
        let path = Path::new("/tmp/skills/demo/SKILL.md");
        let (name, description) = crate::skills::parse_frontmatter(content, path);
        assert_eq!(name, "demo");
        assert_eq!(description, "Demo skill");
    }

    #[test]
    fn agreement_payload_has_required_fields() {
        let mut config = crate::config::ServerConfig::from_env();
        config.data_dir = std::env::temp_dir().join(format!(
            "deveco-server-agreement-{}-{}",
            std::process::id(),
            crate::ids::now_ms()
        ));
        let state = AppState::new(config);
        let response = agreement_response(&state);
        assert_eq!(response["version"], "1");
        assert!(
            response["termsUrl"]
                .as_str()
                .is_some_and(|url| url.starts_with("https://"))
        );
        assert!(
            response["privacyUrl"]
                .as_str()
                .is_some_and(|url| url.starts_with("https://"))
        );
        assert_eq!(response["accepted"], false);
    }
}
