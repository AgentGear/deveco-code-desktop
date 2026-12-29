use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use deveco_debug::{
    AdapterSpec, DebugCommand, DebugConfiguration, DebugEvent, DebugRuntime, DebugState,
    SourceBreakpoint,
};

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

const MOCK_ADAPTER: &str = r#"
import json
import sys

def read_message():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            if length is not None:
                break
            continue
        name, _, value = line.decode("ascii").partition(":")
        if name.lower() == "content-length":
            length = int(value.strip())
    body = sys.stdin.buffer.read(length)
    return json.loads(body.decode("utf-8"))

def write_message(message):
    body = json.dumps(message, separators=(",", ":")).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii"))
    sys.stdout.buffer.write(body)
    sys.stdout.buffer.flush()

sequence = 0
def next_seq():
    global sequence
    sequence += 1
    return sequence

def response(request, body=None):
    message = {
        "seq": next_seq(),
        "type": "response",
        "request_seq": request["seq"],
        "success": True,
        "command": request["command"],
    }
    if body is not None:
        message["body"] = body
    write_message(message)

def event(name, body=None):
    message = {"seq": next_seq(), "type": "event", "event": name}
    if body is not None:
        message["body"] = body
    write_message(message)

launch = None
while True:
    request = read_message()
    if request is None:
        break
    command = request["command"]
    if command == "initialize":
        response(request, {"supportsConfigurationDoneRequest": True})
    elif command == "launch":
        launch = request
        event("initialized")
    elif command == "setBreakpoints":
        points = request.get("arguments", {}).get("breakpoints", [])
        response(request, {
            "breakpoints": [
                {"id": index + 1, "verified": True, "line": point["line"]}
                for index, point in enumerate(points)
            ]
        })
    elif command == "configurationDone":
        response(request)
        if launch is not None:
            response(launch)
        event("output", {"category": "stdout", "output": "debugger ready\n"})
        event("stopped", {"reason": "breakpoint", "threadId": 7, "allThreadsStopped": True})
    elif command == "threads":
        response(request, {"threads": [{"id": 7, "name": "main"}]})
    elif command == "stackTrace":
        source_path = sys.argv[1]
        name = source_path.rsplit("/", 1)[-1]
        response(request, {"stackFrames": [{
            "id": 501,
            "name": "main",
            "source": {"name": name, "path": source_path},
            "line": 7,
            "column": 3,
        }]})
    elif command == "scopes":
        response(request, {"scopes": [{
            "name": "Locals",
            "variablesReference": 100,
            "expensive": False,
        }]})
    elif command == "variables":
        reference = request["arguments"]["variablesReference"]
        if reference == 100:
            response(request, {"variables": [{
                "name": "counter",
                "value": "42",
                "type": "int",
                "variablesReference": 0,
            }, {
                "name": "user",
                "value": "User",
                "type": "User",
                "variablesReference": 200,
            }]})
        else:
            response(request, {"variables": [{
                "name": "name",
                "value": "Ada",
                "type": "string",
                "variablesReference": 0,
            }]})
    elif command == "evaluate":
        expression = request["arguments"]["expression"]
        if expression == "missing":
            write_message({
                "seq": next_seq(),
                "type": "response",
                "request_seq": request["seq"],
                "success": False,
                "command": command,
                "message": "name 'missing' is not defined",
            })
        else:
            results = {
                "1 + 41": ("42", "int"),
                "counter + 1": ("42", "int"),
                "user.name": ('"Ada"', "str"),
            }
            result, value_type = results.get(expression, ("None", "NoneType"))
            response(request, {
                "result": result,
                "type": value_type,
                "variablesReference": 0,
            })
    elif command == "continue":
        response(request, {"allThreadsContinued": True})
        event("continued", {"threadId": 7, "allThreadsContinued": True})
        event("exited", {"exitCode": 0})
        event("terminated")
    elif command == "disconnect":
        response(request)
        break
    else:
        write_message({
            "seq": next_seq(),
            "type": "response",
            "request_seq": request["seq"],
            "success": False,
            "command": command,
            "message": f"unsupported mock command: {command}",
        })
"#;

fn python_available() -> bool {
    Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

#[test]
fn drives_a_dap_adapter_through_launch_breakpoint_stack_variables_and_continue() {
    if !python_available() {
        return;
    }
    let root = std::env::temp_dir().join(format!(
        "deveco-rune-debug-session-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).expect("create temp workspace");
    let adapter_path = root.join("mock_adapter.py");
    let source_path = root.join("main.py");
    fs::write(&adapter_path, MOCK_ADAPTER).expect("write adapter");
    fs::write(&source_path, "print('hello')\n").expect("write source");
    let configuration = DebugConfiguration {
        name: "Mock DAP".to_owned(),
        adapter_type: "mock".to_owned(),
        request: "launch".to_owned(),
        program: Some(source_path.display().to_string()),
        args: vec!["--demo".to_owned()],
        cwd: Some(root.display().to_string()),
        env: BTreeMap::from([(
            "MOCK_DEBUG_SOURCE".to_owned(),
            source_path.display().to_string(),
        )]),
        stop_on_entry: false,
        adapter: Some(AdapterSpec {
            command: "python3".to_owned(),
            args: vec![
                adapter_path.display().to_string(),
                source_path.display().to_string(),
            ],
        }),
        adapter_command: None,
        adapter_args: Vec::new(),
        extra: BTreeMap::new(),
    };
    let launch = configuration
        .resolve(&root, Some(&source_path))
        .expect("launch");
    let breakpoints = BTreeMap::from([(source_path.clone(), vec![SourceBreakpoint::line(7)])]);
    let mut runtime = DebugRuntime::launch(launch, breakpoints, Arc::new(|| {}));
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut events = Vec::new();
    let mut stack_seen = false;
    let mut variables_seen = false;
    while Instant::now() < deadline && !(stack_seen && variables_seen) {
        if let Some(event) = runtime.try_event() {
            match &event {
                DebugEvent::StackTrace { frames } => {
                    assert_eq!(frames.len(), 1);
                    assert_eq!(frames[0].id, 501);
                    assert_eq!(frames[0].line, 7);
                    if let Some(source) = frames[0].source.as_ref() {
                        assert!(source.ends_with("main.py"));
                    }
                    stack_seen = true;
                }
                DebugEvent::Variables {
                    reference: 100,
                    variables,
                } => {
                    assert_eq!(variables[0].name, "counter");
                    assert_eq!(variables[1].variables_reference, 200);
                    variables_seen = true;
                }
                DebugEvent::Error(message) => panic!("debugger error: {message}"),
                _ => {}
            }
            events.push(event);
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(stack_seen, "missing stack trace; events: {events:?}");
    assert!(variables_seen, "missing variables; events: {events:?}");
    assert!(events.iter().any(|event| matches!(
        event,
        DebugEvent::Breakpoints { breakpoints, .. } if breakpoints[0].verified
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        DebugEvent::Output { text, .. } if text.contains("debugger ready")
    )));

    runtime.send(DebugCommand::LoadVariables { reference: 200 });
    let mut nested_seen = false;
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline && !nested_seen {
        if let Some(event) = runtime.try_event() {
            match event {
                DebugEvent::Variables {
                    reference: 200,
                    variables,
                } => {
                    assert_eq!(variables.len(), 1);
                    assert_eq!(variables[0].name, "name");
                    assert_eq!(variables[0].value, "Ada");
                    nested_seen = true;
                }
                DebugEvent::Error(message) => panic!("debugger error: {message}"),
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(nested_seen, "missing nested variables");

    runtime.send(DebugCommand::Evaluate {
        request_id: None,
        expression: "1 + 41".to_owned(),
        frame_id: Some(501),
    });
    let mut evaluated = false;
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline && !evaluated {
        if let Some(event) = runtime.try_event() {
            match &event {
                DebugEvent::Evaluated {
                    request_id: None,
                    frame_id: Some(501),
                    result,
                    value_type,
                    error: None,
                    ..
                } if result == "42" && value_type.as_deref() == Some("int") => evaluated = true,
                DebugEvent::Error(message) => panic!("debugger error: {message}"),
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(evaluated, "missing console evaluate result");

    runtime.send(DebugCommand::Evaluate {
        request_id: Some(77),
        expression: "counter + 1".to_owned(),
        frame_id: Some(501),
    });
    runtime.send(DebugCommand::Evaluate {
        request_id: Some(78),
        expression: "missing".to_owned(),
        frame_id: Some(501),
    });
    let mut watch_ok = false;
    let mut watch_error = false;
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline && !(watch_ok && watch_error) {
        if let Some(event) = runtime.try_event() {
            match &event {
                DebugEvent::Evaluated {
                    request_id: Some(77),
                    frame_id: Some(501),
                    result,
                    error: None,
                    ..
                } if result == "42" => watch_ok = true,
                DebugEvent::Evaluated {
                    request_id: Some(78),
                    frame_id: Some(501),
                    result,
                    error: Some(error),
                    ..
                } if result.is_empty() && error.contains("missing") => watch_error = true,
                DebugEvent::Error(message) => panic!("debugger error: {message}"),
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(watch_ok, "missing successful watch evaluation");
    assert!(watch_error, "missing failed watch evaluation");

    runtime.send(DebugCommand::Continue { thread_id: Some(7) });
    let mut terminated = false;
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline && !terminated {
        if let Some(event) = runtime.try_event() {
            match event {
                DebugEvent::Terminated { .. } => terminated = true,
                DebugEvent::Error(message) => panic!("debugger error: {message}"),
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(terminated, "missing termination event");
    runtime.shutdown();
    let _ = fs::remove_dir_all(root);
}

#[test]
fn failed_adapter_spawn_reports_a_stable_error_and_failed_state() {
    let configuration = DebugConfiguration {
        name: "Missing adapter".to_owned(),
        adapter_type: "custom".to_owned(),
        request: "launch".to_owned(),
        program: None,
        args: Vec::new(),
        cwd: None,
        env: BTreeMap::new(),
        stop_on_entry: false,
        adapter: Some(AdapterSpec {
            command: "/definitely/missing/deveco-rune-dap".to_owned(),
            args: Vec::new(),
        }),
        adapter_command: None,
        adapter_args: Vec::new(),
        extra: BTreeMap::new(),
    };
    let launch = configuration
        .resolve(PathBuf::from("/tmp").as_path(), None)
        .expect("resolve launch");
    let runtime = DebugRuntime::launch(launch, BTreeMap::new(), Arc::new(|| {}));
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut failed = false;
    let mut described = false;
    while Instant::now() < deadline && !failed {
        if let Some(event) = runtime.try_event() {
            match event {
                DebugEvent::State(DebugState::Failed) => failed = true,
                DebugEvent::Error(message) => {
                    described = message.contains("无法启动 DAP 适配器");
                }
                _ => {}
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(failed);
    assert!(described);
}
