use std::collections::{HashMap, VecDeque};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::LspServerSpec;
use crate::protocol::{read_message, write_message};
use crate::uri::{path_to_uri, uri_to_path};

const MAX_PENDING_REQUESTS: usize = 256;
const MAX_COMPLETION_ITEMS: usize = 2_000;
const MAX_DIAGNOSTICS: usize = 2_000;
const MAX_LOCATIONS: usize = 5_000;
const MAX_CODE_ACTIONS: usize = 200;
const MAX_WORKSPACE_EDIT_FILES: usize = 256;
const MAX_WORKSPACE_EDIT_TEXT_EDITS: usize = 20_000;
const MAX_FORMATTING_EDITS: usize = 20_000;
const MAX_SIGNATURES: usize = 32;
const MAX_SIGNATURE_PARAMETERS: usize = 64;
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);

type Emit = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspPosition {
    pub line: u32,
    pub character: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspRange {
    pub start: LspPosition,
    pub end: LspPosition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LspDiagnosticSeverity {
    Error,
    Warning,
    Information,
    Hint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspDiagnostic {
    pub range: LspRange,
    pub severity: LspDiagnosticSeverity,
    pub code: Option<String>,
    pub source: Option<String>,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspTextEdit {
    pub range: LspRange,
    pub new_text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LspFormattingOptions {
    pub tab_size: u32,
    pub insert_spaces: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspCompletionItem {
    pub label: String,
    pub kind: Option<u8>,
    pub detail: Option<String>,
    pub insert_text: String,
    pub text_edit: Option<LspTextEdit>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspLocation {
    pub path: PathBuf,
    pub range: LspRange,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspHover {
    pub contents: String,
    pub range: Option<LspRange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspSignatureParameter {
    pub label: String,
    pub documentation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspSignature {
    pub label: String,
    pub documentation: Option<String>,
    pub parameters: Vec<LspSignatureParameter>,
    pub active_parameter: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspSignatureHelp {
    pub signatures: Vec<LspSignature>,
    pub active_signature: Option<u32>,
    pub active_parameter: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LspSignatureTrigger {
    Invoked,
    TriggerCharacter(char),
    ContentChange,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspFileEdit {
    pub path: PathBuf,
    pub version: Option<i64>,
    pub edits: Vec<LspTextEdit>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspWorkspaceEdit {
    pub files: Vec<LspFileEdit>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspCodeAction {
    pub title: String,
    pub kind: Option<String>,
    pub preferred: bool,
    pub edit: LspWorkspaceEdit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LspEvent {
    Ready,
    Diagnostics {
        path: PathBuf,
        version: Option<i64>,
        diagnostics: Vec<LspDiagnostic>,
    },
    Completion {
        request_id: u64,
        path: PathBuf,
        version: i64,
        items: Vec<LspCompletionItem>,
    },
    Definition {
        request_id: u64,
        path: PathBuf,
        version: i64,
        locations: Vec<LspLocation>,
    },
    Hover {
        request_id: u64,
        path: PathBuf,
        version: i64,
        hover: Option<LspHover>,
    },
    SignatureHelp {
        request_id: u64,
        path: PathBuf,
        version: i64,
        help: Option<LspSignatureHelp>,
    },
    Formatting {
        request_id: u64,
        path: PathBuf,
        version: i64,
        edits: Vec<LspTextEdit>,
    },
    References {
        request_id: u64,
        path: PathBuf,
        version: i64,
        locations: Vec<LspLocation>,
    },
    Rename {
        request_id: u64,
        path: PathBuf,
        version: i64,
        edit: Option<LspWorkspaceEdit>,
    },
    CodeActions {
        request_id: u64,
        path: PathBuf,
        version: i64,
        actions: Vec<LspCodeAction>,
    },
    RequestError {
        request_id: u64,
        message: String,
    },
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LspCommand {
    DidOpen {
        path: PathBuf,
        language_id: String,
        version: i64,
        text: String,
    },
    DidChange {
        path: PathBuf,
        version: i64,
        text: String,
    },
    DidClose {
        path: PathBuf,
    },
    Completion {
        request_id: u64,
        path: PathBuf,
        version: i64,
        position: LspPosition,
    },
    Definition {
        request_id: u64,
        path: PathBuf,
        version: i64,
        position: LspPosition,
    },
    Hover {
        request_id: u64,
        path: PathBuf,
        version: i64,
        position: LspPosition,
    },
    SignatureHelp {
        request_id: u64,
        path: PathBuf,
        version: i64,
        position: LspPosition,
        trigger: Option<LspSignatureTrigger>,
    },
    Formatting {
        request_id: u64,
        path: PathBuf,
        version: i64,
        options: LspFormattingOptions,
    },
    References {
        request_id: u64,
        path: PathBuf,
        version: i64,
        position: LspPosition,
        include_declaration: bool,
    },
    Rename {
        request_id: u64,
        path: PathBuf,
        version: i64,
        position: LspPosition,
        new_name: String,
    },
    CodeActions {
        request_id: u64,
        path: PathBuf,
        version: i64,
        range: LspRange,
        diagnostics: Vec<LspDiagnostic>,
    },
    Shutdown,
}

/// Console children spawned from a GUI process open a visible console window
/// on Windows unless `CREATE_NO_WINDOW` is requested.
#[cfg(windows)]
fn hide_console_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn hide_console_window(_command: &mut Command) {}

pub struct LspRuntime {
    commands: Sender<LspCommand>,
    events: Receiver<LspEvent>,
    worker: Option<JoinHandle<()>>,
}

impl LspRuntime {
    pub fn launch(
        spec: &LspServerSpec,
        root: &Path,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, String> {
        let mut command = Command::new(&spec.command);
        command
            .args(&spec.args)
            .envs(&spec.env)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        hide_console_window(&mut command);
        let mut child = command.spawn().map_err(|error| {
            format!(
                "无法启动语言服务器 {} ({})：{error}",
                spec.name, spec.command
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法打开语言服务器 stdin".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法打开语言服务器 stdout".to_owned())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "无法打开语言服务器 stderr".to_owned())?;
        let (commands, command_rx) = mpsc::channel();
        let (event_tx, events) = mpsc::channel();
        let (incoming_tx, incoming) = mpsc::channel();
        let readers = vec![
            spawn_stdout_reader(stdout, incoming_tx.clone()),
            spawn_stderr_reader(stderr, incoming_tx),
        ];
        let worker_root = root.to_path_buf();
        let initialization_options = spec.initialization_options.clone();
        let worker = thread::Builder::new()
            .name("deveco-rune-lsp".to_owned())
            .spawn(move || {
                let mut worker = Worker {
                    child,
                    stdin: Some(stdin),
                    incoming,
                    commands: command_rx,
                    events: event_tx,
                    notify,
                    readers,
                    root: worker_root,
                    root_uri: String::new(),
                    initialization_options,
                    sequence: 0,
                    pending: HashMap::new(),
                    initialized: false,
                    queued: VecDeque::new(),
                    shutdown_at: None,
                    last_stderr: String::new(),
                };
                worker.root_uri = path_to_uri(&worker.root);
                if let Err(error) = worker.initialize() {
                    worker.emit(LspEvent::Failed(error));
                    worker.finish();
                    return;
                }
                worker.run();
                worker.finish();
            })
            .map_err(|error| format!("无法创建 LSP worker 线程：{error}"))?;
        Ok(Self {
            commands,
            events,
            worker: Some(worker),
        })
    }

    pub fn send(&self, command: LspCommand) {
        let _ = self.commands.send(command);
    }

    pub fn try_event(&self) -> Option<LspEvent> {
        self.events.try_recv().ok()
    }

    pub fn shutdown(&mut self) {
        if self.worker.is_none() {
            return;
        }
        let _ = self.commands.send(LspCommand::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for LspRuntime {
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

#[derive(Clone, Debug)]
enum Pending {
    Initialize,
    Completion {
        request_id: u64,
        path: PathBuf,
        version: i64,
    },
    Definition {
        request_id: u64,
        path: PathBuf,
        version: i64,
    },
    Hover {
        request_id: u64,
        path: PathBuf,
        version: i64,
    },
    SignatureHelp {
        request_id: u64,
        path: PathBuf,
        version: i64,
    },
    Formatting {
        request_id: u64,
        path: PathBuf,
        version: i64,
    },
    References {
        request_id: u64,
        path: PathBuf,
        version: i64,
    },
    Rename {
        request_id: u64,
        path: PathBuf,
        version: i64,
    },
    CodeActions {
        request_id: u64,
        path: PathBuf,
        version: i64,
    },
    Shutdown,
}

impl Pending {
    fn request_id(&self) -> Option<u64> {
        match self {
            Self::Completion { request_id, .. }
            | Self::Definition { request_id, .. }
            | Self::Hover { request_id, .. }
            | Self::SignatureHelp { request_id, .. }
            | Self::Formatting { request_id, .. }
            | Self::References { request_id, .. }
            | Self::Rename { request_id, .. }
            | Self::CodeActions { request_id, .. } => Some(*request_id),
            Self::Initialize | Self::Shutdown => None,
        }
    }
}

struct Worker {
    child: Child,
    stdin: Option<ChildStdin>,
    incoming: Receiver<Incoming>,
    commands: Receiver<LspCommand>,
    events: Sender<LspEvent>,
    notify: Emit,
    readers: Vec<JoinHandle<()>>,
    root: PathBuf,
    root_uri: String,
    initialization_options: Option<Value>,
    sequence: u64,
    pending: HashMap<u64, Pending>,
    initialized: bool,
    queued: VecDeque<LspCommand>,
    shutdown_at: Option<Instant>,
    last_stderr: String,
}

impl Worker {
    fn emit(&self, event: LspEvent) {
        let _ = self.events.send(event);
        (self.notify)();
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err("语言服务器输入通道已关闭".to_owned());
        };
        write_message(stdin, message)
    }

    fn request(&mut self, method: &str, params: Value, pending: Pending) -> Result<(), String> {
        if self.pending.len() >= MAX_PENDING_REQUESTS {
            return Err("语言服务器待处理请求过多".to_owned());
        }
        self.sequence = self.sequence.saturating_add(1);
        let sequence = self.sequence;
        let message = json!({
            "jsonrpc": "2.0",
            "id": sequence,
            "method": method,
            "params": params,
        });
        self.send(&message)?;
        self.pending.insert(sequence, pending);
        Ok(())
    }

    fn notify(&mut self, method: &str, params: Option<Value>) -> Result<(), String> {
        let mut message = json!({"jsonrpc": "2.0", "method": method});
        if let Some(params) = params {
            message["params"] = params;
        }
        self.send(&message)
    }

    fn respond(&mut self, id: &Value, result: Value) -> Result<(), String> {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn respond_error(&mut self, id: &Value, code: i64, message: &str) -> Result<(), String> {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message},
        }))
    }

    fn initialize(&mut self) -> Result<(), String> {
        let root_name = self
            .root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "workspace".to_owned());
        let mut params = json!({
            "processId": std::process::id(),
            "clientInfo": {
                "name": "DevEco Code Desktop",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "rootUri": self.root_uri,
            "rootPath": self.root.to_string_lossy(),
            "workspaceFolders": [{
                "uri": self.root_uri,
                "name": root_name,
            }],
            "capabilities": {
                "general": {
                    "positionEncodings": ["utf-16"],
                },
                "workspace": {
                    "configuration": true,
                    "workspaceFolders": true,
                    "applyEdit": false,
                },
                "textDocument": {
                    "synchronization": {
                        "dynamicRegistration": false,
                        "willSave": false,
                        "willSaveWaitUntil": false,
                        "didSave": false,
                    },
                    "publishDiagnostics": {
                        "relatedInformation": true,
                        "versionSupport": true,
                        "tagSupport": {"valueSet": [1, 2]},
                    },
                    "completion": {
                        "dynamicRegistration": false,
                        "contextSupport": true,
                        "completionItem": {
                            "snippetSupport": false,
                            "documentationFormat": ["markdown", "plaintext"],
                            "deprecatedSupport": true,
                            "preselectSupport": false,
                        },
                    },
                    "definition": {
                        "dynamicRegistration": false,
                        "linkSupport": true,
                    },
                    "hover": {
                        "dynamicRegistration": false,
                        "contentFormat": ["markdown", "plaintext"],
                    },
                    "signatureHelp": {
                        "dynamicRegistration": false,
                        "contextSupport": true,
                        "signatureInformation": {
                            "documentationFormat": ["markdown", "plaintext"],
                            "parameterInformation": {
                                "labelOffsetSupport": false,
                            },
                            "activeParameterSupport": true,
                        },
                    },
                    "references": {
                        "dynamicRegistration": false,
                    },
                    "rename": {
                        "dynamicRegistration": false,
                        "prepareSupport": false,
                    },
                    "codeAction": {
                        "dynamicRegistration": false,
                        "isPreferredSupport": true,
                        "disabledSupport": true,
                        "codeActionLiteralSupport": {
                            "codeActionKind": {
                                "valueSet": ["quickfix", "refactor", "source"]
                            }
                        }
                    },
                },
            },
        });
        if let Some(options) = self.initialization_options.take() {
            params["initializationOptions"] = options;
        }
        self.request("initialize", params, Pending::Initialize)
    }

    fn run(&mut self) {
        loop {
            while let Ok(command) = self.commands.try_recv() {
                if !self.process_command(command) {
                    return;
                }
            }
            if let Some(deadline) = self.shutdown_at
                && Instant::now() >= deadline
            {
                return;
            }
            match self.incoming.recv_timeout(Duration::from_millis(12)) {
                Ok(incoming) => {
                    if !self.process_incoming(incoming) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Ok(Some(status)) = self.child.try_wait() {
                        if self.shutdown_at.is_none() {
                            self.emit(LspEvent::Failed(format!(
                                "语言服务器已退出（{status}）{}",
                                self.stderr_suffix()
                            )));
                        }
                        return;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn process_command(&mut self, command: LspCommand) -> bool {
        if self.shutdown_at.is_some() {
            return false;
        }
        if !self.initialized {
            if matches!(command, LspCommand::Shutdown) {
                self.shutdown_at = Some(Instant::now() + SHUTDOWN_GRACE);
            } else {
                self.queued.push_back(command);
            }
            return true;
        }
        self.dispatch_command(command)
    }

    fn dispatch_command(&mut self, command: LspCommand) -> bool {
        match command {
            LspCommand::DidOpen {
                path,
                language_id,
                version,
                text,
            } => {
                let params = json!({
                    "textDocument": {
                        "uri": path_to_uri(&path),
                        "languageId": language_id,
                        "version": version,
                        "text": text,
                    }
                });
                if let Err(error) = self.notify("textDocument/didOpen", Some(params)) {
                    self.emit(LspEvent::Failed(error));
                    return false;
                }
            }
            LspCommand::DidChange {
                path,
                version,
                text,
            } => {
                let params = json!({
                    "textDocument": {
                        "uri": path_to_uri(&path),
                        "version": version,
                    },
                    "contentChanges": [{"text": text}],
                });
                if let Err(error) = self.notify("textDocument/didChange", Some(params)) {
                    self.emit(LspEvent::Failed(error));
                    return false;
                }
            }
            LspCommand::DidClose { path } => {
                let params = json!({
                    "textDocument": {"uri": path_to_uri(&path)}
                });
                if let Err(error) = self.notify("textDocument/didClose", Some(params)) {
                    self.emit(LspEvent::Failed(error));
                    return false;
                }
            }
            LspCommand::Completion {
                request_id,
                path,
                version,
                position,
            } => {
                let params = json!({
                    "textDocument": {"uri": path_to_uri(&path)},
                    "position": position_json(position),
                });
                if let Err(error) = self.request(
                    "textDocument/completion",
                    params,
                    Pending::Completion {
                        request_id,
                        path,
                        version,
                    },
                ) {
                    self.emit(LspEvent::RequestError {
                        request_id,
                        message: error,
                    });
                }
            }
            LspCommand::Definition {
                request_id,
                path,
                version,
                position,
            } => {
                let params = json!({
                    "textDocument": {"uri": path_to_uri(&path)},
                    "position": position_json(position),
                });
                if let Err(error) = self.request(
                    "textDocument/definition",
                    params,
                    Pending::Definition {
                        request_id,
                        path,
                        version,
                    },
                ) {
                    self.emit(LspEvent::RequestError {
                        request_id,
                        message: error,
                    });
                }
            }
            LspCommand::Hover {
                request_id,
                path,
                version,
                position,
            } => {
                let params = json!({
                    "textDocument": {"uri": path_to_uri(&path)},
                    "position": position_json(position),
                });
                if let Err(error) = self.request(
                    "textDocument/hover",
                    params,
                    Pending::Hover {
                        request_id,
                        path,
                        version,
                    },
                ) {
                    self.emit(LspEvent::RequestError {
                        request_id,
                        message: error,
                    });
                }
            }
            LspCommand::SignatureHelp {
                request_id,
                path,
                version,
                position,
                trigger,
            } => {
                let mut params = json!({
                    "textDocument": {"uri": path_to_uri(&path)},
                    "position": position_json(position),
                });
                if let Some(trigger) = trigger {
                    let mut context = json!({
                        "triggerKind": match trigger {
                            LspSignatureTrigger::Invoked => 1,
                            LspSignatureTrigger::TriggerCharacter(_) => 2,
                            LspSignatureTrigger::ContentChange => 3,
                        },
                    });
                    if let LspSignatureTrigger::TriggerCharacter(character) = trigger {
                        context["triggerCharacter"] = Value::String(character.to_string());
                    }
                    params["context"] = context;
                }
                if let Err(error) = self.request(
                    "textDocument/signatureHelp",
                    params,
                    Pending::SignatureHelp {
                        request_id,
                        path,
                        version,
                    },
                ) {
                    self.emit(LspEvent::RequestError {
                        request_id,
                        message: error,
                    });
                }
            }
            LspCommand::Formatting {
                request_id,
                path,
                version,
                options,
            } => {
                let params = json!({
                    "textDocument": {"uri": path_to_uri(&path)},
                    "options": {
                        "tabSize": options.tab_size,
                        "insertSpaces": options.insert_spaces,
                    },
                });
                if let Err(error) = self.request(
                    "textDocument/formatting",
                    params,
                    Pending::Formatting {
                        request_id,
                        path,
                        version,
                    },
                ) {
                    self.emit(LspEvent::RequestError {
                        request_id,
                        message: error,
                    });
                }
            }
            LspCommand::References {
                request_id,
                path,
                version,
                position,
                include_declaration,
            } => {
                let params = json!({
                    "textDocument": {"uri": path_to_uri(&path)},
                    "position": position_json(position),
                    "context": {"includeDeclaration": include_declaration},
                });
                if let Err(error) = self.request(
                    "textDocument/references",
                    params,
                    Pending::References {
                        request_id,
                        path,
                        version,
                    },
                ) {
                    self.emit(LspEvent::RequestError {
                        request_id,
                        message: error,
                    });
                }
            }
            LspCommand::Rename {
                request_id,
                path,
                version,
                position,
                new_name,
            } => {
                let params = json!({
                    "textDocument": {"uri": path_to_uri(&path)},
                    "position": position_json(position),
                    "newName": new_name,
                });
                if let Err(error) = self.request(
                    "textDocument/rename",
                    params,
                    Pending::Rename {
                        request_id,
                        path,
                        version,
                    },
                ) {
                    self.emit(LspEvent::RequestError {
                        request_id,
                        message: error,
                    });
                }
            }
            LspCommand::CodeActions {
                request_id,
                path,
                version,
                range,
                diagnostics,
            } => {
                let params = json!({
                    "textDocument": {"uri": path_to_uri(&path)},
                    "range": range_json(&range),
                    "context": {
                        "diagnostics": diagnostics
                            .iter()
                            .map(diagnostic_json)
                            .collect::<Vec<_>>(),
                    },
                });
                if let Err(error) = self.request(
                    "textDocument/codeAction",
                    params,
                    Pending::CodeActions {
                        request_id,
                        path,
                        version,
                    },
                ) {
                    self.emit(LspEvent::RequestError {
                        request_id,
                        message: error,
                    });
                }
            }
            LspCommand::Shutdown => {
                self.shutdown_at = Some(Instant::now() + SHUTDOWN_GRACE);
                if let Err(error) = self.request("shutdown", Value::Null, Pending::Shutdown) {
                    self.emit(LspEvent::Failed(error));
                    return false;
                }
            }
        }
        true
    }

    fn process_incoming(&mut self, incoming: Incoming) -> bool {
        match incoming {
            Incoming::Message(message) => self.process_message(message),
            Incoming::Stderr(text) => {
                self.last_stderr.push_str(&text);
                if self.last_stderr.len() > 4096 {
                    let remove = self.last_stderr.len() - 4096;
                    let remove = self
                        .last_stderr
                        .char_indices()
                        .find(|(index, _)| *index >= remove)
                        .map_or(self.last_stderr.len(), |(index, _)| index);
                    self.last_stderr.drain(..remove);
                }
                true
            }
            Incoming::ReaderError(error) => {
                self.emit(LspEvent::Failed(error));
                false
            }
            Incoming::EndOfStream => {
                if self.shutdown_at.is_none() {
                    self.emit(LspEvent::Failed(format!(
                        "语言服务器连接已关闭{}",
                        self.stderr_suffix()
                    )));
                }
                false
            }
        }
    }

    fn stderr_suffix(&self) -> String {
        let stderr = self.last_stderr.trim();
        if stderr.is_empty() {
            String::new()
        } else {
            format!("：{stderr}")
        }
    }

    fn process_message(&mut self, message: Value) -> bool {
        if message.get("method").is_some() && message.get("id").is_some() {
            return self.process_server_request(message);
        }
        if message.get("id").is_some() {
            return self.process_response(message);
        }
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            self.process_notification(method, message.get("params").unwrap_or(&Value::Null));
        }
        true
    }

    fn process_response(&mut self, message: Value) -> bool {
        let Some(sequence) = message.get("id").and_then(Value::as_u64) else {
            return true;
        };
        let Some(pending) = self.pending.remove(&sequence) else {
            return true;
        };
        let success = message.get("error").is_none();
        if !success {
            let error = extract_error(&message);
            return match pending {
                Pending::Initialize => {
                    self.emit(LspEvent::Failed(format!("语言服务器初始化失败：{error}")));
                    false
                }
                Pending::Shutdown => {
                    self.emit(LspEvent::Failed(format!("语言服务器关闭失败：{error}")));
                    false
                }
                request => {
                    if let Some(request_id) = request.request_id() {
                        self.emit(LspEvent::RequestError {
                            request_id,
                            message: error,
                        });
                    }
                    true
                }
            };
        }
        let result = message.get("result").unwrap_or(&Value::Null);
        match pending {
            Pending::Initialize => {
                self.initialized = true;
                self.emit(LspEvent::Ready);
                if let Err(error) = self.notify("initialized", Some(json!({}))) {
                    self.emit(LspEvent::Failed(error));
                    return false;
                }
                while let Some(command) = self.queued.pop_front() {
                    if !self.dispatch_command(command) {
                        return false;
                    }
                }
            }
            Pending::Completion {
                request_id,
                path,
                version,
            } => {
                self.emit(LspEvent::Completion {
                    request_id,
                    path,
                    version,
                    items: parse_completion_items(result),
                });
            }
            Pending::Definition {
                request_id,
                path,
                version,
            } => {
                self.emit(LspEvent::Definition {
                    request_id,
                    path,
                    version,
                    locations: parse_locations(result),
                });
            }
            Pending::Hover {
                request_id,
                path,
                version,
            } => {
                self.emit(LspEvent::Hover {
                    request_id,
                    path,
                    version,
                    hover: parse_hover(result),
                });
            }
            Pending::SignatureHelp {
                request_id,
                path,
                version,
            } => {
                self.emit(LspEvent::SignatureHelp {
                    request_id,
                    path,
                    version,
                    help: parse_signature_help(result),
                });
            }
            Pending::Formatting {
                request_id,
                path,
                version,
            } => match parse_text_edits(result) {
                Ok(edits) => self.emit(LspEvent::Formatting {
                    request_id,
                    path,
                    version,
                    edits,
                }),
                Err(message) => self.emit(LspEvent::RequestError {
                    request_id,
                    message,
                }),
            },
            Pending::References {
                request_id,
                path,
                version,
            } => {
                self.emit(LspEvent::References {
                    request_id,
                    path,
                    version,
                    locations: parse_locations(result),
                });
            }
            Pending::Rename {
                request_id,
                path,
                version,
            } => {
                let edit = match parse_workspace_edit(result) {
                    Ok(edit) => edit,
                    Err(message) => {
                        self.emit(LspEvent::RequestError {
                            request_id,
                            message,
                        });
                        return true;
                    }
                };
                self.emit(LspEvent::Rename {
                    request_id,
                    path,
                    version,
                    edit,
                });
            }
            Pending::CodeActions {
                request_id,
                path,
                version,
            } => {
                self.emit(LspEvent::CodeActions {
                    request_id,
                    path,
                    version,
                    actions: parse_code_actions(result),
                });
            }
            Pending::Shutdown => {
                let _ = self.notify("exit", None);
                return false;
            }
        }
        true
    }

    fn process_notification(&mut self, method: &str, params: &Value) {
        if method != "textDocument/publishDiagnostics" {
            return;
        }
        let Some(path) = params
            .get("uri")
            .and_then(Value::as_str)
            .and_then(uri_to_path)
        else {
            return;
        };
        let version = params.get("version").and_then(Value::as_i64);
        let diagnostics = params
            .get("diagnostics")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .take(MAX_DIAGNOSTICS)
                    .filter_map(parse_diagnostic)
                    .collect()
            })
            .unwrap_or_default();
        self.emit(LspEvent::Diagnostics {
            path,
            version,
            diagnostics,
        });
    }

    fn process_server_request(&mut self, message: Value) -> bool {
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let params = message.get("params").unwrap_or(&Value::Null);
        let result = match method {
            "workspace/configuration" => {
                let count = params
                    .get("items")
                    .and_then(Value::as_array)
                    .map_or(0, |items| items.len().min(64));
                json!(vec![Value::Null; count])
            }
            "workspace/workspaceFolders" => json!([{
                "uri": self.root_uri,
                "name": self
                    .root
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "workspace".to_owned()),
            }]),
            "workspace/applyEdit" => json!({
                "applied": false,
                "failureReason": "DevEco Code Desktop does not accept server initiated edits yet",
            }),
            "window/showMessageRequest" => Value::Null,
            "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create"
            | "workspace/semanticTokens/refresh"
            | "workspace/inlayHint/refresh"
            | "workspace/codeLens/refresh"
            | "workspace/diagnostic/refresh" => Value::Null,
            _ => {
                if let Err(error) = self.respond_error(&id, -32601, "Method not supported") {
                    self.emit(LspEvent::Failed(error));
                    return false;
                }
                return true;
            }
        };
        if let Err(error) = self.respond(&id, result) {
            self.emit(LspEvent::Failed(error));
            return false;
        }
        true
    }

    fn finish(mut self) {
        self.stdin.take();
        if let Ok(Some(_)) = self.child.try_wait() {
        } else {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
}

fn position_json(position: LspPosition) -> Value {
    json!({"line": position.line, "character": position.character})
}

fn range_json(range: &LspRange) -> Value {
    json!({
        "start": position_json(range.start.clone()),
        "end": position_json(range.end.clone()),
    })
}

fn diagnostic_json(diagnostic: &LspDiagnostic) -> Value {
    let severity = match diagnostic.severity {
        LspDiagnosticSeverity::Error => 1,
        LspDiagnosticSeverity::Warning => 2,
        LspDiagnosticSeverity::Information => 3,
        LspDiagnosticSeverity::Hint => 4,
    };
    let mut value = json!({
        "range": range_json(&diagnostic.range),
        "severity": severity,
        "message": diagnostic.message,
    });
    if let Some(code) = diagnostic.code.as_ref() {
        value["code"] = Value::String(code.clone());
    }
    if let Some(source) = diagnostic.source.as_ref() {
        value["source"] = Value::String(source.clone());
    }
    value
}

fn parse_position(value: &Value) -> Option<LspPosition> {
    Some(LspPosition {
        line: u32::try_from(value.get("line")?.as_u64()?).ok()?,
        character: u32::try_from(value.get("character")?.as_u64()?).ok()?,
    })
}

fn parse_range(value: &Value) -> Option<LspRange> {
    Some(LspRange {
        start: parse_position(value.get("start")?)?,
        end: parse_position(value.get("end")?)?,
    })
}

fn parse_diagnostic(value: &Value) -> Option<LspDiagnostic> {
    let range = parse_range(value.get("range")?)?;
    let message = value.get("message")?.as_str()?.to_owned();
    let severity = match value.get("severity").and_then(Value::as_u64) {
        Some(1) => LspDiagnosticSeverity::Error,
        Some(2) => LspDiagnosticSeverity::Warning,
        Some(4) => LspDiagnosticSeverity::Hint,
        _ => LspDiagnosticSeverity::Information,
    };
    let code = value.get("code").and_then(|code| match code {
        Value::String(code) => Some(code.clone()),
        Value::Number(code) => Some(code.to_string()),
        _ => None,
    });
    let source = value
        .get("source")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some(LspDiagnostic {
        range,
        severity,
        code,
        source,
        message,
    })
}

fn parse_text_edit(value: &Value) -> Option<LspTextEdit> {
    let new_text = value.get("newText")?.as_str()?.to_owned();
    let range = value
        .get("range")
        .or_else(|| value.get("replace"))
        .or_else(|| value.get("insert"))
        .and_then(parse_range)?;
    Some(LspTextEdit { range, new_text })
}

fn parse_text_edits(value: &Value) -> Result<Vec<LspTextEdit>, String> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(values) = value.as_array() else {
        return Err("语言服务器返回了无效的格式化结果".to_owned());
    };
    if values.len() > MAX_FORMATTING_EDITS {
        return Err("语言服务器返回的格式化编辑过多".to_owned());
    }
    values
        .iter()
        .map(|value| {
            parse_text_edit(value).ok_or_else(|| "格式化结果包含无效的文本编辑".to_owned())
        })
        .collect()
}

fn parse_workspace_edit(value: &Value) -> Result<Option<LspWorkspaceEdit>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let object = value
        .as_object()
        .ok_or_else(|| "语言服务器返回了无效的 WorkspaceEdit".to_owned())?;
    let mut files = Vec::new();
    let mut edit_count = 0usize;
    if let Some(document_changes) = object
        .get("documentChanges")
        .filter(|changes| !changes.is_null())
    {
        let changes = document_changes
            .as_array()
            .ok_or_else(|| "WorkspaceEdit.documentChanges 不是数组".to_owned())?;
        for change in changes {
            if change.get("kind").is_some_and(|kind| !kind.is_null()) {
                return Err("暂不接受创建、重命名或删除文件的语言服务器编辑".to_owned());
            }
            if files.len() >= MAX_WORKSPACE_EDIT_FILES {
                return Err("语言服务器工作区编辑涉及的文件过多，已拒绝应用".to_owned());
            }
            let document = change
                .get("textDocument")
                .and_then(Value::as_object)
                .ok_or_else(|| "WorkspaceEdit 文本编辑缺少 textDocument".to_owned())?;
            let uri = document
                .get("uri")
                .and_then(Value::as_str)
                .ok_or_else(|| "WorkspaceEdit 文本编辑缺少 URI".to_owned())?;
            let path =
                uri_to_path(uri).ok_or_else(|| "WorkspaceEdit 包含无效文件 URI".to_owned())?;
            let edits = parse_workspace_text_edits(
                change
                    .get("edits")
                    .ok_or_else(|| "WorkspaceEdit 文本编辑缺少 edits".to_owned())?,
                &mut edit_count,
            )?;
            files.push(LspFileEdit {
                path,
                version: document.get("version").and_then(Value::as_i64),
                edits,
            });
        }
    } else if let Some(changes) = object.get("changes").filter(|changes| !changes.is_null()) {
        let changes = changes
            .as_object()
            .ok_or_else(|| "WorkspaceEdit.changes 不是对象".to_owned())?;
        for (uri, edits) in changes {
            if files.len() >= MAX_WORKSPACE_EDIT_FILES {
                return Err("语言服务器工作区编辑涉及的文件过多，已拒绝应用".to_owned());
            }
            let path =
                uri_to_path(uri).ok_or_else(|| "WorkspaceEdit 包含无效文件 URI".to_owned())?;
            files.push(LspFileEdit {
                path,
                version: None,
                edits: parse_workspace_text_edits(edits, &mut edit_count)?,
            });
        }
    }
    Ok(Some(LspWorkspaceEdit { files }))
}

fn parse_workspace_text_edits(
    value: &Value,
    edit_count: &mut usize,
) -> Result<Vec<LspTextEdit>, String> {
    let values = value
        .as_array()
        .ok_or_else(|| "WorkspaceEdit.edits 不是数组".to_owned())?;
    let mut edits = Vec::with_capacity(values.len());
    for value in values {
        *edit_count = edit_count.saturating_add(1);
        if *edit_count > MAX_WORKSPACE_EDIT_TEXT_EDITS {
            return Err("语言服务器工作区编辑的文本编辑过多，已拒绝应用".to_owned());
        }
        edits.push(
            parse_text_edit(value).ok_or_else(|| "WorkspaceEdit 包含无效的文本编辑".to_owned())?,
        );
    }
    Ok(edits)
}

fn parse_code_actions(value: &Value) -> Vec<LspCodeAction> {
    let Some(values) = value.as_array() else {
        return Vec::new();
    };
    values
        .iter()
        .take(MAX_CODE_ACTIONS)
        .filter_map(parse_code_action)
        .collect()
}

fn parse_code_action(value: &Value) -> Option<LspCodeAction> {
    let title = value
        .get("title")
        .and_then(Value::as_str)
        .filter(|title| !title.trim().is_empty())?
        .to_owned();
    if value
        .get("disabled")
        .is_some_and(|disabled| !disabled.is_null())
    {
        return None;
    }
    if value
        .get("command")
        .is_some_and(|command| !command.is_null())
    {
        return None;
    }
    let edit = parse_workspace_edit(value.get("edit")?).ok()??;
    if edit.files.is_empty() {
        return None;
    }
    let kind = value
        .get("kind")
        .and_then(Value::as_str)
        .filter(|kind| !kind.trim().is_empty())
        .map(str::to_owned);
    let preferred = value
        .get("isPreferred")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(LspCodeAction {
        title,
        kind,
        preferred,
        edit,
    })
}

fn parse_completion_items(value: &Value) -> Vec<LspCompletionItem> {
    let items = value
        .as_array()
        .or_else(|| value.get("items").and_then(Value::as_array));
    items
        .into_iter()
        .flatten()
        .take(MAX_COMPLETION_ITEMS)
        .filter_map(parse_completion_item)
        .collect()
}

fn parse_completion_item(value: &Value) -> Option<LspCompletionItem> {
    let label = value.get("label")?.as_str()?.to_owned();
    if label.is_empty() {
        return None;
    }
    if value
        .get("additionalTextEdits")
        .and_then(Value::as_array)
        .is_some_and(|edits| !edits.is_empty())
    {
        return None;
    }
    let kind = value
        .get("kind")
        .and_then(Value::as_u64)
        .and_then(|kind| u8::try_from(kind).ok());
    let detail = value
        .get("detail")
        .and_then(Value::as_str)
        .filter(|detail| !detail.trim().is_empty())
        .or_else(|| {
            value
                .get("labelDetails")
                .and_then(|details| details.get("detail"))
                .and_then(Value::as_str)
                .filter(|detail| !detail.trim().is_empty())
        })
        .map(str::to_owned);
    let snippet = value.get("insertTextFormat").and_then(Value::as_u64) == Some(2);
    let text_edit = value.get("textEdit").and_then(parse_text_edit);
    let raw_insert = text_edit
        .as_ref()
        .map(|edit| edit.new_text.clone())
        .or_else(|| {
            value
                .get("insertText")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| label.clone());
    let insert_text = if snippet {
        expand_snippet(&raw_insert)
    } else {
        raw_insert
    };
    let text_edit = text_edit.map(|mut edit| {
        edit.new_text = insert_text.clone();
        edit
    });
    Some(LspCompletionItem {
        label,
        kind,
        detail,
        insert_text,
        text_edit,
    })
}

fn parse_locations(value: &Value) -> Vec<LspLocation> {
    let values: Vec<&Value> = match value {
        Value::Array(values) => values.iter().collect(),
        Value::Object(_) => vec![value],
        _ => Vec::new(),
    };
    values
        .into_iter()
        .take(MAX_LOCATIONS)
        .filter_map(|value| {
            let (uri, range) = if let Some(uri) = value.get("targetUri").and_then(Value::as_str) {
                let range = value
                    .get("targetSelectionRange")
                    .or_else(|| value.get("targetRange"))?;
                (uri, parse_range(range)?)
            } else {
                (
                    value.get("uri")?.as_str()?,
                    parse_range(value.get("range")?)?,
                )
            };
            Some(LspLocation {
                path: uri_to_path(uri)?,
                range,
            })
        })
        .collect()
}

fn parse_hover(value: &Value) -> Option<LspHover> {
    let contents_value = value.get("contents")?;
    let contents = hover_text(contents_value);
    (!contents.trim().is_empty()).then(|| LspHover {
        contents,
        range: value.get("range").and_then(parse_range),
    })
}

fn hover_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Object(object) => object
            .get("value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        Value::Array(values) => values
            .iter()
            .map(hover_text)
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

fn parse_signature_help(value: &Value) -> Option<LspSignatureHelp> {
    let signatures = value
        .get("signatures")
        .and_then(Value::as_array)?
        .iter()
        .take(MAX_SIGNATURES)
        .filter_map(parse_signature)
        .collect::<Vec<_>>();
    if signatures.is_empty() {
        return None;
    }
    let active_signature = value
        .get("activeSignature")
        .and_then(Value::as_u64)
        .and_then(|index| u32::try_from(index).ok());
    let active_parameter = value
        .get("activeParameter")
        .and_then(Value::as_u64)
        .and_then(|index| u32::try_from(index).ok());
    Some(LspSignatureHelp {
        signatures,
        active_signature,
        active_parameter,
    })
}

fn parse_signature(value: &Value) -> Option<LspSignature> {
    let label = value.get("label")?.as_str()?.to_owned();
    if label.trim().is_empty() {
        return None;
    }
    let documentation = value
        .get("documentation")
        .map(hover_text)
        .filter(|text| !text.trim().is_empty());
    let parameters = value
        .get("parameters")
        .and_then(Value::as_array)
        .map(|parameters| {
            parameters
                .iter()
                .take(MAX_SIGNATURE_PARAMETERS)
                .filter_map(|parameter| {
                    let label = signature_parameter_label(&label, parameter.get("label")?)?;
                    let documentation = parameter
                        .get("documentation")
                        .map(hover_text)
                        .filter(|text| !text.trim().is_empty());
                    Some(LspSignatureParameter {
                        label,
                        documentation,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let active_parameter = value
        .get("activeParameter")
        .and_then(Value::as_u64)
        .and_then(|index| u32::try_from(index).ok());
    Some(LspSignature {
        label,
        documentation,
        parameters,
        active_parameter,
    })
}

fn signature_parameter_label(signature: &str, value: &Value) -> Option<String> {
    if let Some(label) = value.as_str() {
        return Some(label.to_owned());
    }
    let offsets = value.as_array()?;
    let start = usize::try_from(offsets.first()?.as_u64()?).ok()?;
    let end = usize::try_from(offsets.get(1)?.as_u64()?).ok()?;
    if start >= end {
        return None;
    }
    let mut units = 0usize;
    let mut start_byte = (start == 0).then_some(0);
    let mut end_byte = None;
    for (byte, character) in signature.char_indices() {
        if units == start {
            start_byte = Some(byte);
        }
        if units == end {
            end_byte = Some(byte);
            break;
        }
        units += character.len_utf16();
    }
    if end_byte.is_none() && units == end {
        end_byte = Some(signature.len());
    }
    Some(signature[start_byte?..end_byte?].to_owned())
}

fn extract_error(message: &Value) -> String {
    message
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| "语言服务器请求失败".to_owned())
}

fn expand_snippet(input: &str) -> String {
    let chars = input.chars().collect::<Vec<_>>();
    expand_snippet_chars(&chars)
}

fn expand_snippet_chars(chars: &[char]) -> String {
    let mut output = String::new();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] == '\\'
            && let Some(next) = chars.get(index + 1)
            && matches!(next, '$' | '}' | '\\')
        {
            output.push(*next);
            index += 2;
            continue;
        }
        if chars[index] != '$' {
            output.push(chars[index]);
            index += 1;
            continue;
        }
        let Some(next) = chars.get(index + 1) else {
            output.push('$');
            break;
        };
        if next.is_ascii_digit() {
            index += 2;
            while chars.get(index).is_some_and(char::is_ascii_digit) {
                index += 1;
            }
            continue;
        }
        if next.is_ascii_alphabetic() || *next == '_' {
            index += 2;
            while chars
                .get(index)
                .is_some_and(|character| character.is_ascii_alphanumeric() || *character == '_')
            {
                index += 1;
            }
            continue;
        }
        if *next != '{' {
            output.push('$');
            index += 1;
            continue;
        }
        let Some(end) = snippet_placeholder_end(chars, index + 2) else {
            output.push_str(&chars[index..].iter().collect::<String>());
            break;
        };
        let inner = &chars[index + 2..end];
        output.push_str(&placeholder_text(inner));
        index = end + 1;
    }
    output
}

fn snippet_placeholder_end(chars: &[char], start: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = start;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '{' => {
                depth += 1;
                index += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

fn placeholder_text(inner: &[char]) -> String {
    let mut index = 0usize;
    while inner.get(index).is_some_and(char::is_ascii_digit) {
        index += 1;
    }
    if index == 0 {
        while inner
            .get(index)
            .is_some_and(|character| character.is_ascii_alphanumeric() || *character == '_')
        {
            index += 1;
        }
    }
    let remainder = &inner[index..];
    match remainder.first() {
        Some(':') => expand_snippet_chars(&remainder[1..]),
        Some('|') => {
            let end = remainder
                .iter()
                .rposition(|character| *character == '|')
                .filter(|end| *end > 0)
                .unwrap_or(remainder.len());
            let choices = &remainder[1..end];
            let first_end = choices
                .iter()
                .position(|character| *character == ',')
                .unwrap_or(choices.len());
            expand_snippet_chars(&choices[..first_end])
        }
        _ => String::new(),
    }
}

fn spawn_stdout_reader(stdout: ChildStdout, incoming: Sender<Incoming>) -> JoinHandle<()> {
    thread::Builder::new()
        .name("deveco-rune-lsp-stdout".to_owned())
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
        .name("deveco-rune-lsp-stderr".to_owned())
        .spawn(move || {
            let mut buffer = [0u8; 2048];
            loop {
                match stderr.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        let text = String::from_utf8_lossy(&buffer[..read]).into_owned();
                        if incoming.send(Incoming::Stderr(text)).is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .unwrap_or_else(|_| thread::spawn(|| {}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_common_snippet_placeholders_to_plain_text() {
        assert_eq!(expand_snippet("print(${1:value})"), "print(value)");
        assert_eq!(expand_snippet("${1|alpha,beta|}"), "alpha");
        assert_eq!(expand_snippet("name = ${TM_FILENAME:main}"), "name = main");
        assert_eq!(expand_snippet("escape \\$1 and $0"), "escape $1 and ");
        assert_eq!(
            expand_snippet("outer(${1:inner(${2:x})})"),
            "outer(inner(x))"
        );
    }

    #[test]
    fn parses_completion_definition_and_hover_payloads() {
        let completion = parse_completion_items(&json!({
            "items": [
                {
                    "label": "print",
                    "kind": 3,
                    "detail": "(value)",
                    "textEdit": {
                        "range": {
                            "start": {"line": 0, "character": 0},
                            "end": {"line": 0, "character": 3}
                        },
                        "newText": "print(${1:value})"
                    },
                    "insertTextFormat": 2
                },
                {
                    "label": "imported",
                    "kind": 6,
                    "additionalTextEdits": [{}]
                }
            ]
        }));
        assert_eq!(completion.len(), 1);
        assert_eq!(completion[0].insert_text, "print(value)");
        assert_eq!(
            completion[0]
                .text_edit
                .as_ref()
                .map(|edit| edit.new_text.as_str()),
            Some("print(value)")
        );

        let locations = parse_locations(&json!([{
            "targetUri": "file:///tmp/other.ts",
            "targetRange": {
                "start": {"line": 2, "character": 0},
                "end": {"line": 2, "character": 5}
            },
            "targetSelectionRange": {
                "start": {"line": 2, "character": 1},
                "end": {"line": 2, "character": 4}
            }
        }]));
        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].path, PathBuf::from("/tmp/other.ts"));
        assert_eq!(locations[0].range.start.character, 1);

        let hover = parse_hover(&json!({
            "contents": {"kind": "markdown", "value": "```ts\\nconst x: number\\n```"},
            "range": {
                "start": {"line": 1, "character": 2},
                "end": {"line": 1, "character": 3}
            }
        }))
        .expect("hover");
        assert!(hover.contents.contains("const x"));
        assert_eq!(hover.range.expect("range").start.line, 1);
    }

    #[test]
    fn parses_signature_help_labels_documentation_and_active_parameter() {
        let help = parse_signature_help(&json!({
            "signatures": [
                {
                    "label": "format(value: string, width?: number): string",
                    "documentation": {"kind": "markdown", "value": "格式化文本"},
                    "parameters": [
                        {"label": "value: string", "documentation": "要格式化的文本"},
                        {"label": [22, 36]}
                    ],
                    "activeParameter": 1
                },
                {
                    "label": "format(pattern: RegExp): string",
                    "parameters": [{"label": [7, 22], "documentation": {"kind": "plaintext", "value": "匹配模式"}}]
                },
                {"label": "   "}
            ],
            "activeSignature": 1,
            "activeParameter": 0
        }))
        .expect("signature help");
        assert_eq!(help.signatures.len(), 2);
        assert_eq!(help.active_signature, Some(1));
        assert_eq!(help.active_parameter, Some(0));
        assert_eq!(
            help.signatures[0].documentation.as_deref(),
            Some("格式化文本")
        );
        assert_eq!(help.signatures[0].active_parameter, Some(1));
        assert_eq!(help.signatures[0].parameters[0].label, "value: string");
        assert_eq!(
            help.signatures[0].parameters[0].documentation.as_deref(),
            Some("要格式化的文本")
        );
        assert_eq!(help.signatures[0].parameters[1].label, "width?: number");
        assert_eq!(help.signatures[1].parameters[0].label, "pattern: RegExp");
        assert_eq!(
            help.signatures[1].parameters[0].documentation.as_deref(),
            Some("匹配模式")
        );

        let emoji = parse_signature_help(&json!({
            "signatures": [{
                "label": "😀(x)",
                "parameters": [{"label": [3, 4]}]
            }]
        }))
        .expect("emoji signature");
        assert_eq!(emoji.signatures[0].parameters[0].label, "x");
        assert!(parse_signature_help(&Value::Null).is_none());
        assert!(parse_signature_help(&json!({"signatures": []})).is_none());
        assert!(parse_signature_help(&json!({"signatures": [{"label": ""}]})).is_none());
    }

    #[test]
    fn code_actions_keep_only_safe_applyable_workspace_edits() {
        let actions = parse_code_actions(&json!([
            {
                "title": "Fix mock diagnostic",
                "kind": "quickfix",
                "isPreferred": true,
                "edit": {
                    "changes": {
                        "file:///tmp/main.ts": [{
                            "range": {
                                "start": {"line": 0, "character": 0},
                                "end": {"line": 0, "character": 3}
                            },
                            "newText": "print"
                        }]
                    }
                }
            },
            {
                "title": "Run a server command",
                "command": "mock.apply"
            },
            {
                "title": "Create a file",
                "edit": {
                    "documentChanges": [{
                        "kind": "create",
                        "uri": "file:///tmp/generated.ts"
                    }]
                }
            },
            {
                "title": "Disabled action",
                "disabled": {"reason": "not available"},
                "edit": {
                    "changes": {
                        "file:///tmp/main.ts": [{
                            "range": {
                                "start": {"line": 0, "character": 0},
                                "end": {"line": 0, "character": 3}
                            },
                            "newText": "print"
                        }]
                    }
                }
            },
            {
                "title": "Edit with post-command",
                "command": "mock.followUp",
                "edit": {
                    "changes": {
                        "file:///tmp/main.ts": [{
                            "range": {
                                "start": {"line": 0, "character": 0},
                                "end": {"line": 0, "character": 3}
                            },
                            "newText": "print"
                        }]
                    }
                }
            }
        ]));

        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].title, "Fix mock diagnostic");
        assert_eq!(actions[0].kind.as_deref(), Some("quickfix"));
        assert!(actions[0].preferred);
        assert_eq!(actions[0].edit.files.len(), 1);
        assert_eq!(actions[0].edit.files[0].path, PathBuf::from("/tmp/main.ts"));
    }

    #[test]
    fn formatting_parses_null_and_text_edit_arrays_and_rejects_invalid_results() {
        assert!(parse_text_edits(&Value::Null).expect("null").is_empty());

        let edits = parse_text_edits(&json!([{
            "range": {
                "start": {"line": 0, "character": 0},
                "end": {"line": 1, "character": 0}
            },
            "newText": "print\n"
        }]))
        .expect("formatting edits");
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].new_text, "print\n");
        assert_eq!(edits[0].range.start.line, 0);
        assert_eq!(edits[0].range.end.line, 1);

        assert!(
            parse_text_edits(&json!({"edits": []}))
                .expect_err("object result")
                .contains("无效")
        );
        assert!(
            parse_text_edits(&json!([{"newText": "print"}]))
                .expect_err("edit without range")
                .contains("无效")
        );
    }
}
