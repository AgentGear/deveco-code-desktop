use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use deveco_agent::{AgentRuntime, AgentUpdate};
use serde_json::{Value, json};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn read_request(stream: &mut TcpStream) -> (String, String, Vec<u8>) {
    let mut request = Vec::new();
    let mut byte = [0_u8; 1];
    while !request.ends_with(b"\r\n\r\n") {
        if stream.read_exact(&mut byte).is_err() {
            break;
        }
        request.push(byte[0]);
    }
    let headers = String::from_utf8_lossy(&request);
    let request_line = headers.lines().next().unwrap_or_default().to_owned();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let length = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.eq_ignore_ascii_case("content-length"))
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    let mut body = vec![0_u8; length];
    if length > 0 {
        let _ = stream.read_exact(&mut body);
    }
    (method, path, body)
}

fn respond_json(stream: &mut TcpStream, body: &Value) {
    let text = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        text.len(),
        text
    );
    let _ = stream.flush();
}

fn serve(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    prompts: Sender<Value>,
    events: Sender<()>,
    cleanups: Sender<String>,
) {
    let _ = listener.set_nonblocking(true);
    while !stop.load(Ordering::SeqCst) {
        let Ok((mut stream, _)) = listener.accept() else {
            thread::sleep(Duration::from_millis(10));
            continue;
        };
        let prompts = prompts.clone();
        let events = events.clone();
        let cleanups = cleanups.clone();
        thread::spawn(move || {
            let _ = stream.set_nonblocking(false);
            let (method, path, body) = read_request(&mut stream);
            let route = path.split('?').next().unwrap_or_default();
            match (method.as_str(), route) {
                ("GET", "/api/health") => respond_json(&mut stream, &json!({ "healthy": true })),
                ("GET", "/config/providers") => respond_json(
                    &mut stream,
                    &json!({
                        "providers": [{
                            "id": "alibaba-cn",
                            "name": "Alibaba (China)",
                            "source": "api",
                            "models": {
                                "qwen": {
                                    "id": "qwen",
                                    "name": "Qwen",
                                    "capabilities": { "toolcall": true }
                                }
                            }
                        }, {
                            "id": "deveco",
                            "name": "DevEco Code",
                            "source": "config",
                            "models": {
                                "GLM-5.3": {
                                    "id": "GLM-5.3",
                                    "name": "GLM 5.3",
                                    "capabilities": { "toolcall": true }
                                },
                                "DeepSeek": {
                                    "id": "DeepSeek",
                                    "name": "DeepSeek",
                                    "capabilities": { "toolcall": true }
                                }
                            }
                        }],
                        "default": {
                            "alibaba-cn": "qwen",
                            "deveco": "GLM-5.3"
                        }
                    }),
                ),
                ("GET", "/global/product-agreement") => respond_json(
                    &mut stream,
                    &json!({
                        "version": "test",
                        "termsUrl": "https://example.test/terms",
                        "privacyUrl": "https://example.test/privacy",
                        "accepted": true,
                        "upload": { "state": "local" }
                    }),
                ),
                ("POST", "/session") => {
                    let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let id = if value["title"] == "编辑器快速修改" {
                        "ses_quick"
                    } else if value["title"] == "生成提交信息" {
                        "ses_commit"
                    } else {
                        "ses_test"
                    };
                    respond_json(&mut stream, &json!({ "id": id }));
                }
                (
                    "POST",
                    "/session/ses_test/prompt_async"
                    | "/session/ses_quick/prompt_async"
                    | "/session/ses_commit/prompt_async",
                ) => {
                    let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let _ = prompts.send(value);
                    respond_json(&mut stream, &json!(true));
                }
                ("POST", "/session/ses_commit/abort") => {
                    let _ = cleanups.send("abort".to_owned());
                    respond_json(&mut stream, &json!(true));
                }
                ("DELETE", "/session/ses_commit") => {
                    let _ = cleanups.send("delete".to_owned());
                    respond_json(&mut stream, &json!(true));
                }
                ("GET", "/event") => {
                    let _ = events.send(());
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                    );
                    let _ = stream
                        .write_all(b"data: {\"type\":\"server.connected\",\"properties\":{}}\n\n");
                    let _ = stream.flush();
                    thread::sleep(Duration::from_millis(30));
                }
                _ => respond_json(&mut stream, &Value::Null),
            }
        });
    }
}

struct TestService {
    stop: Arc<AtomicBool>,
    server: Option<JoinHandle<()>>,
    prompts: Receiver<Value>,
    events: Receiver<()>,
    cleanups: Receiver<String>,
}

impl TestService {
    fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let service_url = format!("http://127.0.0.1:{port}");
        // SAFETY: every test in this binary holds ENV_LOCK while these variables are set.
        unsafe {
            std::env::set_var("DEVECO_RUNE_AGENT_SERVICE_URL", &service_url);
            std::env::set_var("DEVECO_SERVER_USERNAME", "rune");
            std::env::set_var("DEVECO_SERVER_PASSWORD", "pass");
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (prompt_tx, prompts) = mpsc::channel::<Value>();
        let (event_tx, events) = mpsc::channel::<()>();
        let (cleanup_tx, cleanups) = mpsc::channel::<String>();
        let server = {
            let stop = Arc::clone(&stop);
            thread::spawn(move || serve(listener, stop, prompt_tx, event_tx, cleanup_tx))
        };
        Self {
            stop,
            server: Some(server),
            prompts,
            events,
            cleanups,
        }
    }
}

impl Drop for TestService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
        // SAFETY: every test in this binary holds ENV_LOCK until after this service is dropped.
        unsafe {
            std::env::remove_var("DEVECO_RUNE_AGENT_SERVICE_URL");
            std::env::remove_var("DEVECO_SERVER_USERNAME");
            std::env::remove_var("DEVECO_SERVER_PASSWORD");
        }
    }
}

fn runtime() -> AgentRuntime {
    AgentRuntime::launch_workspace(std::env::temp_dir(), Arc::new(|| {}))
}

#[test]
fn first_prompt_uses_official_model_without_ui_selection_round_trip() {
    let _guard = ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let service = TestService::start();
    let mut runtime = runtime();
    runtime.start();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut models_loaded = false;
    while std::time::Instant::now() < deadline {
        if let Some(update) = runtime.try_update() {
            match update {
                AgentUpdate::ModelsLoaded(models) => {
                    assert_eq!(
                        models.first().map(|model| model.model_id.as_str()),
                        Some("GLM-5.3")
                    );
                    models_loaded = true;
                    break;
                }
                AgentUpdate::Error(message) => {
                    panic!("agent failed before loading models: {message}");
                }
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(models_loaded, "models were not loaded in time");

    runtime.send_prompt("你好");
    let body = service
        .prompts
        .recv_timeout(Duration::from_secs(5))
        .expect("prompt_async request was not sent");
    assert_eq!(body["model"]["providerID"], "deveco");
    assert_eq!(body["model"]["modelID"], "GLM-5.3");

    runtime.shutdown();
}

#[test]
fn event_stream_reconnects_after_disconnect() {
    let _guard = ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let service = TestService::start();
    let mut runtime = runtime();
    runtime.start();
    service
        .events
        .recv_timeout(Duration::from_secs(5))
        .expect("first event subscription was not made");
    service
        .events
        .recv_timeout(Duration::from_secs(5))
        .expect("event stream did not reconnect after disconnect");
    runtime.shutdown();
}

#[test]
fn quick_edit_uses_an_isolated_session_without_replacing_the_chat_session() {
    let _guard = ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let service = TestService::start();
    let mut runtime = runtime();
    runtime.start();

    runtime.start_quick_edit(
        "quick-1",
        "只返回一个代码块\n<target>\nreturn 1;\n</target>",
    );

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut started = false;
    let mut accepted = false;
    while std::time::Instant::now() < deadline && !(started && accepted) {
        if let Some(update) = runtime.try_update() {
            match update {
                AgentUpdate::QuickEditStarted {
                    request_id,
                    session_id,
                } => {
                    assert_eq!(request_id, "quick-1");
                    assert_eq!(session_id, "ses_quick");
                    started = true;
                }
                AgentUpdate::QuickEditAccepted { request_id } => {
                    assert_eq!(request_id, "quick-1");
                    accepted = true;
                }
                AgentUpdate::QuickEditFailed {
                    request_id,
                    message,
                } => panic!("quick edit {request_id} failed: {message}"),
                AgentUpdate::Error(message) => panic!("agent failed: {message}"),
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(started, "quick edit session was not created in time");
    assert!(accepted, "quick edit prompt was not accepted in time");

    let body = service
        .prompts
        .recv_timeout(Duration::from_secs(5))
        .expect("quick edit prompt was not sent");
    let prompt = body["parts"][0]["text"].as_str().unwrap_or_default();
    assert!(prompt.contains("<target>\nreturn 1;\n</target>"));
    runtime.finish_quick_edit("ses_quick");
    runtime.shutdown();
}

#[test]
fn commit_message_uses_an_isolated_session_without_replacing_the_chat_session() {
    let _guard = ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let service = TestService::start();
    let mut runtime = runtime();
    runtime.start();

    runtime.send_prompt("继续检查界面布局");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut chat_session_started = false;
    while std::time::Instant::now() < deadline && !chat_session_started {
        if let Some(update) = runtime.try_update() {
            match update {
                AgentUpdate::SessionCreated { session_id } => {
                    assert_eq!(session_id, "ses_test");
                    chat_session_started = true;
                }
                AgentUpdate::Error(message) => panic!("agent failed: {message}"),
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(chat_session_started, "chat session was not created in time");
    let main_prompt = service
        .prompts
        .recv_timeout(Duration::from_secs(5))
        .expect("main prompt was not sent");
    assert!(
        main_prompt["parts"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("继续检查界面布局")
    );

    runtime.start_commit_message(
        "commit-1",
        "请仅输出提交信息\n<staged_diff>\n+let answer = 42;\n</staged_diff>",
    );

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut started = false;
    let mut accepted = false;
    let mut replaced_chat_session = false;
    while std::time::Instant::now() < deadline && !(started && accepted) {
        if let Some(update) = runtime.try_update() {
            match update {
                AgentUpdate::CommitMessageStarted {
                    request_id,
                    session_id,
                } => {
                    assert_eq!(request_id, "commit-1");
                    assert_eq!(session_id, "ses_commit");
                    started = true;
                }
                AgentUpdate::CommitMessageAccepted { request_id } => {
                    assert_eq!(request_id, "commit-1");
                    accepted = true;
                }
                AgentUpdate::CommitMessageFailed {
                    request_id,
                    message,
                } => panic!("commit message {request_id} failed: {message}"),
                AgentUpdate::SessionCreated { .. } => replaced_chat_session = true,
                AgentUpdate::Error(message) => panic!("agent failed: {message}"),
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(started, "commit message session was not created in time");
    assert!(accepted, "commit message prompt was not accepted in time");
    assert!(
        !replaced_chat_session,
        "commit message generation must not replace the chat session"
    );

    let body = service
        .prompts
        .recv_timeout(Duration::from_secs(5))
        .expect("commit message prompt was not sent");
    let prompt = body["parts"][0]["text"].as_str().unwrap_or_default();
    assert!(prompt.contains("<staged_diff>\n+let answer = 42;\n</staged_diff>"));

    runtime.finish_commit_message("ses_commit");
    assert_eq!(
        service
            .cleanups
            .recv_timeout(Duration::from_secs(5))
            .expect("commit message session was not aborted"),
        "abort"
    );
    assert_eq!(
        service
            .cleanups
            .recv_timeout(Duration::from_secs(5))
            .expect("commit message session was not deleted"),
        "delete"
    );
    runtime.shutdown();
}
