use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use deveco_agent::{AgentMcpAction, AgentMcpStatus, AgentMcpTransport, AgentRuntime, AgentUpdate};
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

fn respond_error(stream: &mut TcpStream, status: &str, message: &str) {
    let body = json!({ "error": message }).to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.flush();
}

struct MockState {
    stop: AtomicBool,
    fail_mcp: AtomicBool,
    servers: Mutex<BTreeMap<String, Value>>,
    added: Mutex<Option<Value>>,
    event_connections: AtomicUsize,
    events: Mutex<std::sync::mpsc::Receiver<String>>,
}

impl MockState {
    fn new(events: std::sync::mpsc::Receiver<String>) -> Self {
        let mut servers = BTreeMap::new();
        servers.insert("homegraph".to_owned(), json!({ "status": "disabled" }));
        servers.insert("oauth".to_owned(), json!({ "status": "needs_auth" }));
        Self {
            stop: AtomicBool::new(false),
            fail_mcp: AtomicBool::new(false),
            servers: Mutex::new(servers),
            added: Mutex::new(None),
            event_connections: AtomicUsize::new(0),
            events: Mutex::new(events),
        }
    }

    fn set_status(&self, name: &str, status: &str) {
        self.servers
            .lock()
            .unwrap()
            .insert(name.to_owned(), json!({ "status": status }));
    }

    fn snapshot(&self) -> Value {
        Value::Object(
            self.servers
                .lock()
                .unwrap()
                .iter()
                .map(|(name, status)| (name.clone(), status.clone()))
                .collect(),
        )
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
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                thread::sleep(Duration::from_millis(10));
            }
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
        ("GET", "/auth") => respond_json(&mut stream, &json!([])),
        ("GET", "/skill" | "/agent" | "/command" | "/session") => {
            respond_json(&mut stream, &json!([]));
        }
        ("GET", "/mcp") => {
            if state.fail_mcp.load(Ordering::SeqCst) {
                respond_error(
                    &mut stream,
                    "500 Internal Server Error",
                    "mcp catalog failed",
                );
            } else {
                respond_json(&mut stream, &state.snapshot());
            }
        }
        ("POST", "/mcp/homegraph/connect") => {
            state.set_status("homegraph", "connected");
            respond_json(&mut stream, &json!(true));
        }
        ("POST", "/mcp/homegraph/disconnect") => {
            state.set_status("homegraph", "disabled");
            respond_json(&mut stream, &json!(true));
        }
        ("POST", "/mcp/oauth/auth/authenticate") => {
            state.set_status("oauth", "connected");
            respond_json(&mut stream, &json!(true));
        }
        ("POST", "/mcp") => {
            let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            if let Some(name) = value["name"].as_str() {
                state.set_status(name, "disabled");
            }
            *state.added.lock().unwrap() = Some(value);
            respond_json(&mut stream, &json!(true));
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

fn servers_from(update: AgentUpdate) -> Vec<deveco_agent::AgentMcpServer> {
    match update {
        AgentUpdate::McpLoaded(servers) => servers,
        other => panic!("expected MCP catalog, got {other:?}"),
    }
}

#[test]
fn mcp_actions_and_sse_refresh_use_the_http_service() {
    let _guard = ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let service = TestService::start();
    let mut runtime = runtime();
    runtime.start();

    let initial = servers_from(wait_for_update(&runtime, "initial MCP load", |update| {
        matches!(update, AgentUpdate::McpLoaded(_))
    }));
    assert_eq!(initial.len(), 2);
    assert_eq!(initial[0].name, "homegraph");
    assert_eq!(initial[0].status, AgentMcpStatus::Disabled);
    assert_eq!(initial[1].name, "oauth");
    assert_eq!(initial[1].status, AgentMcpStatus::NeedsAuth);

    wait_for_event_stream(&runtime, &service.state);
    service.state.set_status("homegraph", "connected");
    service
        .events
        .send(r#"{"type":"mcp.tools.changed","properties":{"server":"homegraph"}}"#.to_owned())
        .unwrap();
    let changed = wait_for_update(
        &runtime,
        "SSE MCP change",
        |update| matches!(update, AgentUpdate::McpChanged { server: Some(server) } if server == "homegraph"),
    );
    assert!(matches!(changed, AgentUpdate::McpChanged { .. }));
    runtime.refresh_mcp();
    let refreshed = servers_from(wait_for_update(&runtime, "SSE MCP refresh", |update| {
        matches!(update, AgentUpdate::McpLoaded(_))
    }));
    assert_eq!(refreshed[0].status, AgentMcpStatus::Connected);

    runtime.set_mcp_connected("homegraph", false);
    let disconnected = wait_for_update(&runtime, "disconnect", |update| {
        matches!(
            update,
            AgentUpdate::McpActionSettled {
                name,
                action: AgentMcpAction::Toggle { connected: false },
                ..
            } if name == "homegraph"
        )
    });
    let AgentUpdate::McpActionSettled { result, .. } = disconnected else {
        unreachable!();
    };
    let disconnected_servers = result.unwrap();
    assert_eq!(disconnected_servers[0].status, AgentMcpStatus::Disabled);

    runtime.authenticate_mcp("oauth");
    let authenticated = wait_for_update(&runtime, "authenticate", |update| {
        matches!(
            update,
            AgentUpdate::McpActionSettled {
                name,
                action: AgentMcpAction::Authenticate,
                ..
            } if name == "oauth"
        )
    });
    let AgentUpdate::McpActionSettled { result, .. } = authenticated else {
        unreachable!();
    };
    assert_eq!(result.unwrap()[1].status, AgentMcpStatus::Connected);

    runtime.add_mcp_server(
        "remote-docs",
        AgentMcpTransport::Remote {
            url: "https://example.test/mcp".to_owned(),
            headers: vec![("Authorization".to_owned(), "Bearer token".to_owned())],
        },
    );
    let added = wait_for_update(&runtime, "add server", |update| {
        matches!(
            update,
            AgentUpdate::McpActionSettled {
                name,
                action: AgentMcpAction::Add,
                ..
            } if name == "remote-docs"
        )
    });
    let AgentUpdate::McpActionSettled { result, .. } = added else {
        unreachable!();
    };
    let servers = result.unwrap();
    assert_eq!(servers.len(), 3);
    assert_eq!(
        service.state.added.lock().unwrap().clone(),
        Some(json!({
            "name": "remote-docs",
            "config": {
                "type": "remote",
                "url": "https://example.test/mcp",
                "headers": { "Authorization": "Bearer token" }
            }
        }))
    );

    runtime.shutdown();
}

#[test]
fn mcp_catalog_failure_is_reported_to_the_app() {
    let _guard = ENV_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let service = TestService::start();
    service.state.fail_mcp.store(true, Ordering::SeqCst);
    let mut runtime = runtime();
    runtime.start();

    let failed = wait_for_update(&runtime, "initial MCP failure", |update| {
        matches!(update, AgentUpdate::McpLoadFailed(_))
    });
    let AgentUpdate::McpLoadFailed(message) = failed else {
        unreachable!();
    };
    assert!(message.contains("读取 MCP 服务状态失败"));

    runtime.refresh_mcp();
    let retried = wait_for_update(&runtime, "retry MCP failure", |update| {
        matches!(update, AgentUpdate::McpLoadFailed(_))
    });
    let AgentUpdate::McpLoadFailed(message) = retried else {
        unreachable!();
    };
    assert!(message.contains("读取 MCP 服务状态失败"));
    runtime.shutdown();
}
