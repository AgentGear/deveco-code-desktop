use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use deveco_agent::{AgentGoalAction, AgentGoalStatus, AgentGoalUpdate, AgentRuntime, AgentUpdate};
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

fn goal_objective() -> &'static str {
    "把设置页窄窗口溢出修好并补齐回归测试"
}

fn goal_json(status: &str, reason: Option<&str>) -> Value {
    json!({
        "objective": goal_objective(),
        "status": status,
        "createdAt": 1_700_000_000_000_u64,
        "updatedAt": 1_700_000_060_000_u64,
        "sourceMessageID": null,
        "reason": reason,
        "agent": "build",
        "command": "ship",
    })
}

struct MockState {
    stop: AtomicBool,
    event_connections: AtomicUsize,
    events: Mutex<std::sync::mpsc::Receiver<String>>,
    goal_actions: Mutex<Vec<String>>,
    goal_status: Mutex<String>,
}

impl MockState {
    fn new(events: std::sync::mpsc::Receiver<String>) -> Self {
        Self {
            stop: AtomicBool::new(false),
            event_connections: AtomicUsize::new(0),
            events: Mutex::new(events),
            goal_actions: Mutex::new(Vec::new()),
            goal_status: Mutex::new("active".to_owned()),
        }
    }

    fn session(&self) -> Value {
        let status = self.goal_status.lock().unwrap().clone();
        json!({
            "id": "ses_goal",
            "title": "目标会话",
            "agent": "build",
            "time": { "updated": 10 },
            "metadata": { "deveco_goal": goal_json(&status, None) }
        })
    }
}

fn serve_events(mut stream: TcpStream, state: Arc<MockState>) {
    let _ = stream.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n",
    );
    let _ = stream.write_all(b"data: {\"type\":\"server.connected\",\"properties\":{}}\n\n");
    let _ = stream.flush();
    state.event_connections.fetch_add(1, Ordering::SeqCst);
    let _ = stream.set_write_timeout(Some(Duration::from_millis(100)));
    while !state.stop.load(Ordering::SeqCst) {
        let event = {
            let events = state.events.lock().unwrap();
            events.try_recv()
        };
        match event {
            Ok(event) => {
                if write!(stream, "data: {event}\n\n").is_err() || stream.flush().is_err() {
                    break;
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => thread::sleep(Duration::from_millis(10)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
        }
    }
}

fn handle_request(mut stream: TcpStream, state: Arc<MockState>) {
    let _ = stream.set_nonblocking(false);
    let (method, path, body) = read_request(&mut stream);
    let route = path.split('?').next().unwrap_or_default();
    match (method.as_str(), route) {
        ("GET", "/event") => serve_events(stream, state),
        ("GET", "/api/health") => respond_json(&mut stream, &json!({ "healthy": true })),
        ("GET", "/config/providers") => {
            respond_json(&mut stream, &json!({ "providers": [], "default": {} }));
        }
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
        ("GET", "/provider/auth") => respond_json(&mut stream, &json!({})),
        ("GET", "/auth" | "/mcp") => respond_json(&mut stream, &json!({})),
        ("GET", "/skill" | "/agent") => respond_json(&mut stream, &json!([])),
        ("GET", "/command") => respond_json(
            &mut stream,
            &json!([
                {
                    "name": "ship",
                    "description": "持续推进直到目标完成",
                    "source": "command",
                    "agent": "build",
                    "loop": true,
                    "hints": ["$ARGUMENTS"]
                },
                {
                    "name": "review",
                    "description": "审查改动",
                    "source": "command",
                    "hints": []
                }
            ]),
        ),
        ("GET", "/session") => {
            respond_json(&mut stream, &json!([state.session()]));
        }
        ("GET", "/session/ses_goal") => respond_json(&mut stream, &state.session()),
        ("GET", "/session/ses_goal/message") => respond_json(&mut stream, &json!([])),
        ("POST", "/session/ses_goal/goal") => {
            let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let action = value["action"].as_str().unwrap_or_default().to_owned();
            state.goal_actions.lock().unwrap().push(action.clone());
            let (status, reason) = match action.as_str() {
                "stop" => ("paused", Some("stopped by user")),
                "resume" => ("active", None),
                "clear" => {
                    *state.goal_status.lock().unwrap() = "cleared".to_owned();
                    respond_json(
                        &mut stream,
                        &json!({ "goal": Value::Null, "replaced": false }),
                    );
                    return;
                }
                _ => ("active", None),
            };
            *state.goal_status.lock().unwrap() = status.to_owned();
            respond_json(
                &mut stream,
                &json!({ "goal": goal_json(status, reason), "replaced": false }),
            );
        }
        _ => respond_json(&mut stream, &Value::Null),
    }
}

struct TestService {
    state: Arc<MockState>,
    events: std::sync::mpsc::Sender<String>,
    server: Option<JoinHandle<()>>,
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
        let (events, event_rx) = std::sync::mpsc::channel::<String>();
        let state = Arc::new(MockState::new(event_rx));
        let server = {
            let state = Arc::clone(&state);
            thread::spawn(move || {
                let _ = listener.set_nonblocking(true);
                while !state.stop.load(Ordering::SeqCst) {
                    let Ok((stream, _)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    };
                    let state = Arc::clone(&state);
                    thread::spawn(move || handle_request(stream, state));
                }
            })
        };
        Self {
            state,
            events,
            server: Some(server),
        }
    }
}

impl Drop for TestService {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::SeqCst);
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

fn wait_for_update(
    runtime: &AgentRuntime,
    label: &str,
    mut matches: impl FnMut(&AgentUpdate) -> bool,
) -> AgentUpdate {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        while let Some(update) = runtime.try_update() {
            if matches(&update) {
                return update;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for runtime update: {label}");
}

fn wait_for_event_stream(runtime: &AgentRuntime, state: &MockState) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        while runtime.try_update().is_some() {}
        if state.event_connections.load(Ordering::SeqCst) > 0 {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("event stream did not connect");
}

#[test]
fn goal_metadata_loop_commands_and_goal_actions_flow_through_the_runtime() {
    let _guard = ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let service = TestService::start();
    let mut runtime = runtime();
    runtime.start();

    let commands = wait_for_update(&runtime, "command catalog", |update| {
        matches!(update, AgentUpdate::CommandsLoaded(_))
    });
    let AgentUpdate::CommandsLoaded(commands) = commands else {
        unreachable!();
    };
    let ship = commands
        .iter()
        .find(|command| command.name == "ship")
        .unwrap();
    assert!(ship.goal_loop);
    let review = commands
        .iter()
        .find(|command| command.name == "review")
        .unwrap();
    assert!(!review.goal_loop);

    let sessions = wait_for_update(&runtime, "session catalog", |update| {
        matches!(update, AgentUpdate::SessionsLoaded(_))
    });
    let AgentUpdate::SessionsLoaded(sessions) = sessions else {
        unreachable!();
    };
    assert_eq!(sessions.len(), 1);
    let listed_goal = sessions[0].goal.as_ref().unwrap();
    assert_eq!(listed_goal.objective, goal_objective());
    assert_eq!(listed_goal.status, AgentGoalStatus::Active);
    assert_eq!(listed_goal.command.as_deref(), Some("ship"));

    runtime.load_session_history("ses_goal");
    let loaded = wait_for_update(&runtime, "session history", |update| {
        matches!(update, AgentUpdate::SessionHistoryLoaded { .. })
    });
    let AgentUpdate::SessionHistoryLoaded { goal, .. } = loaded else {
        unreachable!();
    };
    let loaded_goal = goal.unwrap();
    assert_eq!(loaded_goal.status, AgentGoalStatus::Active);
    assert_eq!(loaded_goal.objective, goal_objective());

    runtime.goal_command("conv-1", "ses_goal", AgentGoalAction::Stop);
    let stopped = wait_for_update(&runtime, "goal stop", |update| {
        matches!(update, AgentUpdate::GoalChanged { .. })
    });
    let AgentUpdate::GoalChanged {
        conversation_id,
        remote_session_id,
        action,
        goal,
    } = stopped
    else {
        unreachable!();
    };
    assert_eq!(conversation_id, "conv-1");
    assert_eq!(remote_session_id, "ses_goal");
    assert_eq!(action, AgentGoalAction::Stop);
    let paused = goal.unwrap();
    assert_eq!(paused.status, AgentGoalStatus::Paused);
    assert_eq!(paused.reason.as_deref(), Some("stopped by user"));

    runtime.goal_command("conv-1", "ses_goal", AgentGoalAction::Resume);
    let resumed = wait_for_update(&runtime, "goal resume", |update| {
        matches!(
            update,
            AgentUpdate::GoalChanged {
                action: AgentGoalAction::Resume,
                ..
            }
        )
    });
    let AgentUpdate::GoalChanged { goal, .. } = resumed else {
        unreachable!();
    };
    assert_eq!(goal.unwrap().status, AgentGoalStatus::Active);

    runtime.goal_command("conv-1", "ses_goal", AgentGoalAction::Clear);
    let cleared = wait_for_update(&runtime, "goal clear", |update| {
        matches!(
            update,
            AgentUpdate::GoalChanged {
                action: AgentGoalAction::Clear,
                ..
            }
        )
    });
    let AgentUpdate::GoalChanged { goal, .. } = cleared else {
        unreachable!();
    };
    assert!(goal.is_none());
    assert_eq!(
        service.state.goal_actions.lock().unwrap().clone(),
        vec!["stop".to_owned(), "resume".to_owned(), "clear".to_owned()]
    );

    wait_for_event_stream(&runtime, &service.state);
    service
        .events
        .send(
            json!({
                "type": "session.updated",
                "properties": {
                    "sessionID": "ses_goal",
                    "info": {
                        "id": "ses_goal",
                        "metadata": { "deveco_goal": goal_json("complete", Some("已全部验证通过")) }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
    let updated = wait_for_update(&runtime, "goal event", |update| {
        matches!(
            update,
            AgentUpdate::SessionUpdated {
                goal: AgentGoalUpdate::Set(_),
                ..
            }
        )
    });
    let AgentUpdate::SessionUpdated { goal, .. } = updated else {
        unreachable!();
    };
    let AgentGoalUpdate::Set(goal) = goal else {
        unreachable!();
    };
    assert_eq!(goal.status, AgentGoalStatus::Complete);
    assert_eq!(goal.reason.as_deref(), Some("已全部验证通过"));

    runtime.shutdown();
}
