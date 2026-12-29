use std::collections::{BTreeMap, HashMap};
use std::io::{BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::DebugLaunch;
use crate::protocol::{read_message, write_message};

const MAX_SCOPE_NAME: usize = 256;
const MAX_FRAME_COUNT: usize = 128;
const MAX_VARIABLES_PER_RESPONSE: usize = 2_000;
const MAX_OUTPUT_CHARS: usize = 32_768;
const MAX_PENDING_REQUESTS: usize = 256;

type Emit = Arc<dyn Fn() + Send + Sync>;

/// Console children spawned from a GUI process open a visible console window
/// on Windows unless `CREATE_NO_WINDOW` is requested.
#[cfg(windows)]
fn hide_console_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hide_console_window(_command: &mut Command) {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceBreakpoint {
    pub line: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hit_condition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_message: Option<String>,
}

impl SourceBreakpoint {
    pub fn line(line: u64) -> Self {
        Self {
            line,
            condition: None,
            hit_condition: None,
            log_message: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breakpoint {
    pub id: Option<u64>,
    pub verified: bool,
    pub line: Option<u64>,
    pub source: Option<PathBuf>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StackFrame {
    pub id: u64,
    pub name: String,
    pub source: Option<PathBuf>,
    pub line: u64,
    pub column: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub name: String,
    pub variables_reference: u64,
    pub expensive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub value_type: Option<String>,
    pub variables_reference: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DebugState {
    Starting,
    Launching,
    Running,
    Stopped,
    Terminated,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DebugEvent {
    State(DebugState),
    Output {
        category: String,
        text: String,
    },
    Evaluated {
        request_id: Option<u64>,
        frame_id: Option<u64>,
        result: String,
        value_type: Option<String>,
        variables_reference: u64,
        error: Option<String>,
    },
    Breakpoints {
        path: PathBuf,
        breakpoints: Vec<Breakpoint>,
    },
    Stopped {
        reason: String,
        thread_id: Option<u64>,
    },
    Continued,
    StackTrace {
        frames: Vec<StackFrame>,
    },
    Scopes {
        frame_id: u64,
        scopes: Vec<Scope>,
    },
    Variables {
        reference: u64,
        variables: Vec<Variable>,
    },
    Terminated {
        exit_code: Option<i64>,
    },
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugCommand {
    SetBreakpoints {
        path: PathBuf,
        breakpoints: Vec<SourceBreakpoint>,
    },
    LoadVariables {
        reference: u64,
    },
    Evaluate {
        request_id: Option<u64>,
        expression: String,
        frame_id: Option<u64>,
    },
    Continue {
        thread_id: Option<u64>,
    },
    Pause {
        thread_id: Option<u64>,
    },
    Next {
        thread_id: Option<u64>,
    },
    StepIn {
        thread_id: Option<u64>,
    },
    StepOut {
        thread_id: Option<u64>,
    },
    SelectFrame {
        frame_id: u64,
    },
    Disconnect {
        terminate: bool,
    },
}

pub struct DebugRuntime {
    commands: Sender<DebugCommand>,
    events: Receiver<DebugEvent>,
    worker: Option<JoinHandle<()>>,
}

impl DebugRuntime {
    pub fn launch(
        launch: DebugLaunch,
        breakpoints: BTreeMap<PathBuf, Vec<SourceBreakpoint>>,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (commands, command_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("deveco-rune-dap".to_owned())
            .spawn(move || worker_loop(launch, breakpoints, command_rx, event_tx, notify))
            .ok();
        Self {
            commands,
            events,
            worker,
        }
    }

    pub fn send(&self, command: DebugCommand) {
        let _ = self.commands.send(command);
    }

    pub fn try_event(&self) -> Option<DebugEvent> {
        self.events.try_recv().ok()
    }

    pub fn shutdown(&mut self) {
        let _ = self
            .commands
            .send(DebugCommand::Disconnect { terminate: true });
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for DebugRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum Incoming {
    Message(Value),
    Stderr(String),
    ReaderError(String),
    EndOfStream,
}

enum Pending {
    Initialize,
    Launch,
    SetBreakpoints { path: PathBuf },
    ConfigurationDone,
    Threads { preferred_thread: Option<u64> },
    StackTrace,
    Scopes { frame_id: u64 },
    Variables { reference: u64 },
    Evaluate(EvaluateRequest),
    Resume,
    Pause,
    Disconnect,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EvaluateRequest {
    request_id: Option<u64>,
    frame_id: Option<u64>,
}

struct Worker {
    child: Child,
    stdin: Option<ChildStdin>,
    incoming: Receiver<Incoming>,
    commands: Receiver<DebugCommand>,
    events: Sender<DebugEvent>,
    notify: Emit,
    readers: Vec<JoinHandle<()>>,
    sequence: u64,
    pending: HashMap<u64, Pending>,
    breakpoints: BTreeMap<PathBuf, Vec<SourceBreakpoint>>,
    initialized: bool,
    configuring: bool,
    launch_complete: bool,
    configuration_done_sent: bool,
    configuration_done_responded: bool,
    active_thread: Option<u64>,
    terminated: bool,
    launch: DebugLaunch,
}

impl Worker {
    fn emit(&self, event: DebugEvent) {
        let _ = self.events.send(event);
        (self.notify)();
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("DAP 适配器输入通道已关闭".to_owned());
        };
        write_message(stdin, message)
    }

    fn request(&mut self, command: &str, arguments: Value, pending: Pending) -> Result<(), String> {
        if self.pending.len() >= MAX_PENDING_REQUESTS {
            return Err("DAP 待处理请求过多".to_owned());
        }
        self.sequence = self.sequence.saturating_add(1);
        let sequence = self.sequence;
        let message = json!({
            "seq": sequence,
            "type": "request",
            "command": command,
            "arguments": arguments,
        });
        self.send(&message)?;
        self.pending.insert(sequence, pending);
        Ok(())
    }

    fn send_breakpoints(
        &mut self,
        path: PathBuf,
        breakpoints: Vec<SourceBreakpoint>,
    ) -> Result<(), String> {
        let path_text = path.display().to_string();
        let arguments = json!({
            "source": {
                "name": path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
                "path": path_text,
            },
            "breakpoints": breakpoints,
            "lines": breakpoints.iter().map(|breakpoint| breakpoint.line).collect::<Vec<_>>(),
            "sourceModified": false,
        });
        self.request(
            "setBreakpoints",
            arguments,
            Pending::SetBreakpoints { path },
        )
    }

    fn configure(&mut self) {
        if self.configuring {
            return;
        }
        self.configuring = true;
        let groups = self
            .breakpoints
            .iter()
            .map(|(path, breakpoints)| (path.clone(), breakpoints.clone()))
            .collect::<Vec<_>>();
        if groups.is_empty() {
            self.send_configuration_done();
            return;
        }
        for (path, breakpoints) in groups {
            if let Err(error) = self.send_breakpoints(path, breakpoints) {
                self.fail(&error);
                return;
            }
        }
        self.maybe_send_configuration_done();
    }

    fn maybe_send_configuration_done(&mut self) {
        if !self.configuring
            || self.configuration_done_sent
            || self
                .pending
                .values()
                .any(|pending| matches!(pending, Pending::SetBreakpoints { .. }))
        {
            return;
        }
        self.send_configuration_done();
    }

    fn send_configuration_done(&mut self) {
        if self.configuration_done_sent {
            return;
        }
        self.configuration_done_sent = true;
        if let Err(error) = self.request("configurationDone", json!({}), Pending::ConfigurationDone)
        {
            self.fail(&error);
        }
    }

    fn maybe_running(&mut self) {
        if self.launch_complete
            && self.configuration_done_sent
            && (self.configuration_done_responded || !self.configuring)
        {
            self.emit(DebugEvent::State(DebugState::Running));
        }
    }

    fn fail(&mut self, message: &str) {
        self.emit(DebugEvent::Error(message.to_owned()));
        self.emit(DebugEvent::State(DebugState::Failed));
        self.terminated = true;
    }

    fn emit_evaluation(
        &mut self,
        request: &EvaluateRequest,
        result: String,
        value_type: Option<String>,
        variables_reference: u64,
        error: Option<String>,
    ) {
        self.emit(DebugEvent::Evaluated {
            request_id: request.request_id,
            frame_id: request.frame_id,
            result,
            value_type,
            variables_reference,
            error,
        });
    }

    fn fail_evaluation(&mut self, request: EvaluateRequest, error: String) {
        if request.request_id.is_some() {
            self.emit_evaluation(&request, String::new(), None, 0, Some(error));
        } else {
            self.emit(DebugEvent::Error(error));
        }
    }

    fn resume_thread_id(&mut self, supplied: Option<u64>) -> Result<u64, String> {
        supplied
            .or(self.active_thread)
            .ok_or_else(|| "适配器尚未提供可继续执行的线程".to_owned())
    }

    fn process_command(&mut self, command: DebugCommand) -> bool {
        match command {
            DebugCommand::SetBreakpoints { path, breakpoints } => {
                self.breakpoints.insert(path.clone(), breakpoints.clone());
                if let Err(error) = self.send_breakpoints(path, breakpoints) {
                    self.emit(DebugEvent::Error(error));
                }
            }
            DebugCommand::LoadVariables { reference } => {
                if let Err(error) = self.request(
                    "variables",
                    json!({"variablesReference": reference}),
                    Pending::Variables { reference },
                ) {
                    self.emit(DebugEvent::Error(error));
                }
            }
            DebugCommand::Evaluate {
                request_id,
                expression,
                frame_id,
            } => {
                let request = EvaluateRequest {
                    request_id,
                    frame_id,
                };
                let expression = expression.trim().to_owned();
                if expression.is_empty() {
                    self.fail_evaluation(request, "调试表达式不能为空".to_owned());
                    return true;
                }
                let mut arguments = json!({"expression": expression, "context": "repl"});
                if let Some(frame_id) = frame_id {
                    arguments["frameId"] = json!(frame_id);
                }
                if let Err(error) =
                    self.request("evaluate", arguments, Pending::Evaluate(request.clone()))
                {
                    self.fail_evaluation(request, error);
                }
            }
            DebugCommand::Continue { thread_id } => match self.resume_thread_id(thread_id) {
                Ok(thread_id) => {
                    if let Err(error) =
                        self.request("continue", json!({"threadId": thread_id}), Pending::Resume)
                    {
                        self.emit(DebugEvent::Error(error));
                    }
                }
                Err(error) => self.emit(DebugEvent::Error(error)),
            },
            DebugCommand::Pause { thread_id } => match self.resume_thread_id(thread_id) {
                Ok(thread_id) => {
                    if let Err(error) =
                        self.request("pause", json!({"threadId": thread_id}), Pending::Pause)
                    {
                        self.emit(DebugEvent::Error(error));
                    }
                }
                Err(error) => self.emit(DebugEvent::Error(error)),
            },
            DebugCommand::Next { thread_id } => match self.resume_thread_id(thread_id) {
                Ok(thread_id) => {
                    if let Err(error) =
                        self.request("next", json!({"threadId": thread_id}), Pending::Resume)
                    {
                        self.emit(DebugEvent::Error(error));
                    }
                }
                Err(error) => self.emit(DebugEvent::Error(error)),
            },
            DebugCommand::StepIn { thread_id } => match self.resume_thread_id(thread_id) {
                Ok(thread_id) => {
                    if let Err(error) =
                        self.request("stepIn", json!({"threadId": thread_id}), Pending::Resume)
                    {
                        self.emit(DebugEvent::Error(error));
                    }
                }
                Err(error) => self.emit(DebugEvent::Error(error)),
            },
            DebugCommand::StepOut { thread_id } => match self.resume_thread_id(thread_id) {
                Ok(thread_id) => {
                    if let Err(error) =
                        self.request("stepOut", json!({"threadId": thread_id}), Pending::Resume)
                    {
                        self.emit(DebugEvent::Error(error));
                    }
                }
                Err(error) => self.emit(DebugEvent::Error(error)),
            },
            DebugCommand::SelectFrame { frame_id } => {
                if let Err(error) = self.request(
                    "scopes",
                    json!({"frameId": frame_id}),
                    Pending::Scopes { frame_id },
                ) {
                    self.emit(DebugEvent::Error(error));
                }
            }
            DebugCommand::Disconnect { terminate } => {
                let _ = self.request(
                    "disconnect",
                    json!({"restart": false, "terminateDebuggee": terminate}),
                    Pending::Disconnect,
                );
                thread::sleep(Duration::from_millis(30));
                return false;
            }
        }
        true
    }

    fn process_incoming(&mut self, incoming: Incoming) -> bool {
        match incoming {
            Incoming::Message(message) => self.process_message(message),
            Incoming::Stderr(text) => {
                self.emit(DebugEvent::Output {
                    category: "stderr".to_owned(),
                    text,
                });
                true
            }
            Incoming::ReaderError(error) => {
                self.fail(&error);
                false
            }
            Incoming::EndOfStream => {
                if !self.terminated {
                    self.terminated = true;
                    self.emit(DebugEvent::Terminated { exit_code: None });
                }
                false
            }
        }
    }

    fn process_message(&mut self, message: Value) -> bool {
        match message.get("type").and_then(Value::as_str) {
            Some("response") => self.process_response(message),
            Some("event") => self.process_event(message),
            Some("request") => {
                let sequence = message.get("seq").and_then(Value::as_u64).unwrap_or(0);
                let command = message
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let response = json!({
                    "seq": self.sequence.saturating_add(1),
                    "type": "response",
                    "request_seq": sequence,
                    "success": false,
                    "command": command,
                    "message": "DevEco Code Desktop does not support this reverse DAP request",
                });
                if let Err(error) = self.send(&response) {
                    self.emit(DebugEvent::Error(error));
                }
                true
            }
            _ => true,
        }
    }

    fn process_response(&mut self, message: Value) -> bool {
        let sequence = message
            .get("request_seq")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let Some(pending) = self.pending.remove(&sequence) else {
            return true;
        };
        let success = message
            .get("success")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !success {
            let error = message
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    message
                        .get("body")
                        .and_then(|body| body.get("error"))
                        .and_then(|error| error.get("format"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| "DAP 请求失败".to_owned());
            return match pending {
                Pending::Evaluate(request) => {
                    self.fail_evaluation(request, error);
                    true
                }
                Pending::Initialize | Pending::Launch | Pending::ConfigurationDone => {
                    self.emit(DebugEvent::Error(error));
                    self.emit(DebugEvent::State(DebugState::Failed));
                    self.terminated = true;
                    false
                }
                Pending::SetBreakpoints { .. } => {
                    self.emit(DebugEvent::Error(error));
                    self.maybe_send_configuration_done();
                    true
                }
                _ => {
                    self.emit(DebugEvent::Error(error));
                    true
                }
            };
        }
        let body = message.get("body").unwrap_or(&Value::Null);
        match pending {
            Pending::Initialize => {
                let launch = self.launch.clone();
                let request_command = launch.request.clone();
                let arguments = launch.arguments.clone();
                if let Err(error) = self.request(&request_command, arguments, Pending::Launch) {
                    self.fail(&error);
                    return false;
                }
                true
            }
            Pending::Launch => {
                self.launch_complete = true;
                if !self.initialized {
                    self.initialized = true;
                    self.configure();
                }
                self.maybe_running();
                true
            }
            Pending::SetBreakpoints { path } => {
                let breakpoints = body
                    .get("breakpoints")
                    .and_then(Value::as_array)
                    .map(|entries| entries.iter().map(parse_breakpoint).collect::<Vec<_>>())
                    .unwrap_or_default();
                self.emit(DebugEvent::Breakpoints { path, breakpoints });
                self.maybe_send_configuration_done();
                true
            }
            Pending::ConfigurationDone => {
                self.configuration_done_responded = true;
                if self.configuring {
                    self.maybe_running();
                } else {
                    self.emit(DebugEvent::State(DebugState::Running));
                }
                true
            }
            Pending::Threads { preferred_thread } => {
                let threads = body
                    .get("threads")
                    .and_then(Value::as_array)
                    .map(|threads| {
                        threads
                            .iter()
                            .filter_map(|thread| thread.get("id").and_then(Value::as_u64))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let thread_id = preferred_thread
                    .filter(|id| threads.contains(id))
                    .or_else(|| threads.first().copied());
                if let Some(thread_id) = thread_id {
                    self.active_thread = Some(thread_id);
                    if let Err(error) = self.request(
                        "stackTrace",
                        json!({
                            "threadId": thread_id,
                            "startFrame": 0,
                            "levels": MAX_FRAME_COUNT,
                        }),
                        Pending::StackTrace,
                    ) {
                        self.emit(DebugEvent::Error(error));
                    }
                } else {
                    self.emit(DebugEvent::Error("适配器没有报告可调试线程".to_owned()));
                }
                true
            }
            Pending::StackTrace => {
                let frames = body
                    .get("stackFrames")
                    .and_then(Value::as_array)
                    .map(|frames| {
                        frames
                            .iter()
                            .take(MAX_FRAME_COUNT)
                            .filter_map(parse_frame)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                self.emit(DebugEvent::StackTrace {
                    frames: frames.clone(),
                });
                if let Some(frame) = frames.first()
                    && let Err(error) = self.request(
                        "scopes",
                        json!({"frameId": frame.id}),
                        Pending::Scopes { frame_id: frame.id },
                    )
                {
                    self.emit(DebugEvent::Error(error));
                }
                true
            }
            Pending::Scopes { frame_id } => {
                let scopes = body
                    .get("scopes")
                    .and_then(Value::as_array)
                    .map(|scopes| scopes.iter().filter_map(parse_scope).collect::<Vec<_>>())
                    .unwrap_or_default();
                self.emit(DebugEvent::Scopes {
                    frame_id,
                    scopes: scopes.clone(),
                });
                for scope in scopes {
                    if scope.variables_reference > 0
                        && let Err(error) = self.request(
                            "variables",
                            json!({"variablesReference": scope.variables_reference}),
                            Pending::Variables {
                                reference: scope.variables_reference,
                            },
                        )
                    {
                        self.emit(DebugEvent::Error(error));
                    }
                }
                true
            }
            Pending::Variables { reference } => {
                let variables = parse_variables(body);
                self.emit(DebugEvent::Variables {
                    reference,
                    variables,
                });
                true
            }
            Pending::Evaluate(request) => {
                let result = body
                    .get("result")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let value_type = body.get("type").and_then(Value::as_str).map(str::to_owned);
                let variables_reference = body
                    .get("variablesReference")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                self.emit_evaluation(
                    &request,
                    truncate_text(&result),
                    value_type,
                    variables_reference,
                    None,
                );
                true
            }
            Pending::Resume => {
                self.emit(DebugEvent::State(DebugState::Running));
                self.emit(DebugEvent::Continued);
                true
            }
            Pending::Pause | Pending::Disconnect => true,
        }
    }

    fn process_event(&mut self, message: Value) -> bool {
        let event = message
            .get("event")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let body = message.get("body").unwrap_or(&Value::Null);
        match event {
            "initialized" => {
                if !self.initialized {
                    self.initialized = true;
                    self.configure();
                }
                true
            }
            "stopped" => {
                let reason = body
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned();
                let thread_id = body.get("threadId").and_then(Value::as_u64);
                self.active_thread = thread_id.or(self.active_thread);
                self.emit(DebugEvent::Stopped { reason, thread_id });
                self.emit(DebugEvent::State(DebugState::Stopped));
                if let Err(error) = self.request(
                    "threads",
                    json!({}),
                    Pending::Threads {
                        preferred_thread: thread_id,
                    },
                ) {
                    self.emit(DebugEvent::Error(error));
                }
                true
            }
            "continued" => {
                self.emit(DebugEvent::State(DebugState::Running));
                self.emit(DebugEvent::Continued);
                true
            }
            "output" => {
                let category = body
                    .get("category")
                    .and_then(Value::as_str)
                    .unwrap_or("console");
                if category == "telemetry" {
                    return true;
                }
                let text = body
                    .get("output")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !text.is_empty() {
                    self.emit(DebugEvent::Output {
                        category: category.to_owned(),
                        text: truncate_text(text),
                    });
                }
                true
            }
            "terminated" | "exited" => {
                if !self.terminated {
                    self.terminated = true;
                    let exit_code = if event == "exited" {
                        body.get("exitCode").and_then(Value::as_i64)
                    } else {
                        None
                    };
                    self.emit(DebugEvent::Terminated { exit_code });
                }
                false
            }
            _ => true,
        }
    }

    fn finish(mut self) {
        self.stdin.take();
        if let Ok(Some(status)) = self.child.try_wait() {
            if !self.terminated {
                self.emit(DebugEvent::Terminated {
                    exit_code: status.code().map(i64::from),
                });
            }
        } else {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
        self.emit(DebugEvent::State(DebugState::Terminated));
    }
}

fn worker_loop(
    launch: DebugLaunch,
    breakpoints: BTreeMap<PathBuf, Vec<SourceBreakpoint>>,
    commands: Receiver<DebugCommand>,
    events: Sender<DebugEvent>,
    notify: Emit,
) {
    let emit_early = |event: DebugEvent| {
        let _ = events.send(event);
        notify();
    };
    emit_early(DebugEvent::State(DebugState::Starting));

    let mut command = Command::new(&launch.adapter.command);
    command
        .args(&launch.adapter.args)
        .current_dir(&launch.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console_window(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            emit_early(DebugEvent::Error(format!(
                "无法启动 DAP 适配器 {}：{error}",
                launch.adapter.command
            )));
            emit_early(DebugEvent::State(DebugState::Failed));
            return;
        }
    };
    let Some(stdin) = child.stdin.take() else {
        let _ = child.kill();
        emit_early(DebugEvent::Error("无法打开 DAP 适配器的 stdin".to_owned()));
        emit_early(DebugEvent::State(DebugState::Failed));
        return;
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        emit_early(DebugEvent::Error("无法打开 DAP 适配器的 stdout".to_owned()));
        emit_early(DebugEvent::State(DebugState::Failed));
        return;
    };
    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill();
        emit_early(DebugEvent::Error("无法打开 DAP 适配器的 stderr".to_owned()));
        emit_early(DebugEvent::State(DebugState::Failed));
        return;
    };
    let (incoming_tx, incoming) = mpsc::channel();
    let readers = vec![
        spawn_stdout_reader(stdout, incoming_tx.clone()),
        spawn_stderr_reader(stderr, incoming_tx),
    ];
    let mut worker = Worker {
        child,
        stdin: Some(stdin),
        incoming,
        commands,
        events,
        notify,
        readers,
        sequence: 0,
        pending: HashMap::new(),
        breakpoints,
        initialized: false,
        configuring: false,
        launch_complete: false,
        configuration_done_sent: false,
        configuration_done_responded: false,
        active_thread: None,
        terminated: false,
        launch,
    };
    worker.emit(DebugEvent::State(DebugState::Launching));
    let initialize = initialize_arguments(&worker.launch);
    if let Err(error) = worker.request("initialize", initialize, Pending::Initialize) {
        worker.fail(&error);
        worker.finish();
        return;
    }
    loop {
        let mut disconnect = false;
        while let Ok(command) = worker.commands.try_recv() {
            if !worker.process_command(command) {
                disconnect = true;
                break;
            }
        }
        if disconnect {
            break;
        }
        match worker.incoming.recv_timeout(Duration::from_millis(12)) {
            Ok(incoming) => {
                if !worker.process_incoming(incoming) {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Ok(Some(status)) = worker.child.try_wait() {
                    if !worker.terminated {
                        worker.terminated = true;
                        worker.emit(DebugEvent::Terminated {
                            exit_code: status.code().map(i64::from),
                        });
                    }
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    worker.finish();
}

fn initialize_arguments(launch: &DebugLaunch) -> Value {
    json!({
        "clientID": "deveco-rune",
        "clientName": "DevEco Code Desktop",
        "adapterID": launch.configuration_type,
        "locale": "zh-CN",
        "linesStartAt1": true,
        "columnsStartAt1": true,
        "pathFormat": "path",
        "supportsVariableType": true,
        "supportsVariablePaging": false,
        "supportsRunInTerminalRequest": false,
        "supportsMemoryReferences": false,
        "supportsProgressReporting": false,
        "supportsInvalidatedEvent": false,
        "supportsMemoryEvent": false,
        "supportsArgsCanBeInterpretedByShell": false,
        "supportsStartDebuggingRequest": false,
    })
}

fn spawn_stdout_reader(stdout: ChildStdout, incoming: Sender<Incoming>) -> JoinHandle<()> {
    thread::Builder::new()
        .name("deveco-rune-dap-stdout".to_owned())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                match read_message(&mut reader) {
                    Ok(Some(message)) => {
                        if incoming.send(Incoming::Message(message)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = incoming.send(Incoming::EndOfStream);
                        break;
                    }
                    Err(error) => {
                        let _ = incoming.send(Incoming::ReaderError(error));
                        break;
                    }
                }
            }
        })
        .unwrap_or_else(|_| thread::spawn(|| {}))
}

fn spawn_stderr_reader(
    mut stderr: impl Read + Send + 'static,
    incoming: Sender<Incoming>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("deveco-rune-dap-stderr".to_owned())
        .spawn(move || {
            let mut buffer = [0u8; 2048];
            loop {
                match stderr.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        let text = String::from_utf8_lossy(&buffer[..read]).into_owned();
                        if incoming
                            .send(Incoming::Stderr(truncate_text(&text)))
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
        })
        .unwrap_or_else(|_| thread::spawn(|| {}))
}

fn parse_breakpoint(value: &Value) -> Breakpoint {
    Breakpoint {
        id: value.get("id").and_then(Value::as_u64),
        verified: value
            .get("verified")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        line: value.get("line").and_then(Value::as_u64),
        source: value
            .get("source")
            .and_then(|source| source.get("path"))
            .and_then(Value::as_str)
            .map(dap_path),
        message: value
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

fn parse_frame(value: &Value) -> Option<StackFrame> {
    let id = value.get("id")?.as_u64()?;
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("未知栈帧")
        .chars()
        .take(MAX_SCOPE_NAME)
        .collect();
    let source = value
        .get("source")
        .and_then(|source| source.get("path"))
        .and_then(Value::as_str)
        .map(dap_path);
    Some(StackFrame {
        id,
        name,
        source,
        line: value.get("line").and_then(Value::as_u64).unwrap_or(0),
        column: value.get("column").and_then(Value::as_u64).unwrap_or(0),
    })
}

fn parse_scope(value: &Value) -> Option<Scope> {
    Some(Scope {
        name: value
            .get("name")?
            .as_str()?
            .chars()
            .take(MAX_SCOPE_NAME)
            .collect(),
        variables_reference: value
            .get("variablesReference")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        expensive: value
            .get("expensive")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

fn parse_variables(body: &Value) -> Vec<Variable> {
    body.get("variables")
        .and_then(Value::as_array)
        .map(|variables| {
            variables
                .iter()
                .take(MAX_VARIABLES_PER_RESPONSE)
                .filter_map(|variable| {
                    Some(Variable {
                        name: variable.get("name")?.as_str()?.to_owned(),
                        value: variable
                            .get("value")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        value_type: variable
                            .get("type")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        variables_reference: variable
                            .get("variablesReference")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn dap_path(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("file://") {
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        let decoded = percent_decode(rest);
        #[cfg(windows)]
        {
            let trimmed = decoded.strip_prefix('/').unwrap_or(&decoded);
            PathBuf::from(trimmed.replace('/', "\\"))
        }
        #[cfg(not(windows))]
        {
            PathBuf::from(decoded)
        }
    } else {
        PathBuf::from(path)
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(&input[index + 1..index + 3], 16)
        {
            output.push(value);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn truncate_text(text: &str) -> String {
    if text.chars().count() <= MAX_OUTPUT_CHARS {
        return text.to_owned();
    }
    let mut truncated = text.chars().take(MAX_OUTPUT_CHARS).collect::<String>();
    truncated.push_str("\n…（输出已截断）\n");
    truncated
}
