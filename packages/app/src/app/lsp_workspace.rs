use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use deveco_core::{
    CompletionItem, CompletionKind, DefinitionTarget, DiagnosticSeverity, SourceDiagnostic,
    identifier_at,
};
use deveco_lsp::{
    LspCommand, LspCompletionItem, LspDiagnostic, LspDiagnosticSeverity, LspEvent,
    LspFormattingOptions, LspPosition, LspRange, LspRuntime, LspServerConfig, LspServerSpec,
    LspSignatureHelp, LspSignatureTrigger, LspWorkspaceEdit, discover_server_config,
};

type Notify = Arc<dyn Fn() + Send + Sync>;

const MAX_COMPLETION_RESULTS: usize = 120;
const MAX_REFERENCES: usize = 1_000;
const MAX_CODE_ACTIONS: usize = 100;
const MAX_CODE_ACTION_DIAGNOSTICS: usize = 100;
const MAX_RENAME_EDITS: usize = 20_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LspStatus {
    Disabled,
    Standby,
    Starting,
    Ready,
    Degraded,
    Failed,
}

impl LspStatus {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Disabled => "LSP 未配置",
            Self::Standby => "LSP 待启动",
            Self::Starting => "LSP 启动中",
            Self::Ready => "LSP 就绪",
            Self::Degraded => "LSP 部分可用",
            Self::Failed => "LSP 不可用",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ServerPhase {
    Idle,
    Starting,
    Ready,
    Failed(String),
}

struct ServerSlot {
    spec: LspServerSpec,
    runtime: Option<LspRuntime>,
    phase: ServerPhase,
}

#[derive(Clone, Debug)]
struct DocumentState {
    server_index: usize,
    version: i64,
    fingerprint: u64,
}

#[derive(Clone, Debug)]
struct CompletionContext {
    path: PathBuf,
    version: i64,
    focus_byte: usize,
    prefix_start: usize,
}

#[derive(Clone, Debug)]
struct DefinitionContext {
    path: PathBuf,
    version: i64,
    focus_byte: usize,
}

#[derive(Clone, Debug)]
struct PositionContext {
    path: PathBuf,
    version: i64,
    focus_byte: usize,
}

#[derive(Clone, Debug)]
struct CodeActionContext {
    path: PathBuf,
    version: i64,
    focus_byte: usize,
}

#[derive(Clone, Debug)]
struct FormattingContext {
    path: PathBuf,
    version: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LspReference {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub byte_start: usize,
    pub byte_end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LspDocumentEdit {
    pub byte_start: usize,
    pub byte_end: usize,
    pub new_text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LspFileEdits {
    pub path: PathBuf,
    pub edits: Vec<LspDocumentEdit>,
    fingerprint: u64,
}

impl LspFileEdits {
    pub(super) fn matches_text(&self, text: &str) -> bool {
        self.fingerprint == text_fingerprint(text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LspCodeAction {
    pub title: String,
    pub kind: Option<String>,
    pub preferred: bool,
    pub files: Vec<LspFileEdits>,
}

#[derive(Clone, Debug)]
pub(super) enum LspUiEvent {
    StatusChanged,
    DiagnosticsChanged,
    Completion {
        request_id: u64,
        path: PathBuf,
        focus_byte: usize,
        items: Vec<CompletionItem>,
    },
    CompletionFailed {
        request_id: u64,
        message: String,
    },
    Definition {
        request_id: u64,
        source_path: PathBuf,
        focus_byte: usize,
        target: Option<DefinitionTarget>,
    },
    DefinitionFailed {
        request_id: u64,
        source_path: PathBuf,
        focus_byte: usize,
        message: String,
    },
    References {
        request_id: u64,
        source_path: PathBuf,
        focus_byte: usize,
        references: Vec<LspReference>,
    },
    ReferencesFailed {
        request_id: u64,
        source_path: PathBuf,
        focus_byte: usize,
        message: String,
    },
    Hover {
        request_id: u64,
        source_path: PathBuf,
        focus_byte: usize,
        contents: String,
        range: Option<(usize, usize)>,
    },
    HoverFailed {
        request_id: u64,
    },
    SignatureHelp {
        request_id: u64,
        source_path: PathBuf,
        focus_byte: usize,
        help: Option<LspSignatureHelp>,
    },
    SignatureHelpFailed {
        request_id: u64,
    },
    Formatting {
        request_id: u64,
        source_path: PathBuf,
        edits: Vec<LspDocumentEdit>,
    },
    FormattingFailed {
        request_id: u64,
        source_path: PathBuf,
        message: String,
    },
    Rename {
        request_id: u64,
        source_path: PathBuf,
        focus_byte: usize,
        files: Vec<LspFileEdits>,
    },
    RenameFailed {
        request_id: u64,
        source_path: PathBuf,
        focus_byte: usize,
        message: String,
    },
    CodeActions {
        request_id: u64,
        source_path: PathBuf,
        focus_byte: usize,
        actions: Vec<LspCodeAction>,
    },
    CodeActionsFailed {
        request_id: u64,
        source_path: PathBuf,
        focus_byte: usize,
        message: String,
    },
}

#[derive(Default)]
pub(super) struct LspWorkspace {
    root: Option<PathBuf>,
    config: LspServerConfig,
    servers: Vec<ServerSlot>,
    documents: BTreeMap<PathBuf, DocumentState>,
    diagnostics: BTreeMap<PathBuf, Vec<SourceDiagnostic>>,
    raw_diagnostics: BTreeMap<PathBuf, Vec<LspDiagnostic>>,
    completion_requests: HashMap<u64, CompletionContext>,
    definition_requests: HashMap<u64, DefinitionContext>,
    hover_requests: HashMap<u64, PositionContext>,
    signature_requests: HashMap<u64, PositionContext>,
    formatting_requests: HashMap<u64, FormattingContext>,
    reference_requests: HashMap<u64, PositionContext>,
    rename_requests: HashMap<u64, PositionContext>,
    code_action_requests: HashMap<u64, CodeActionContext>,
    next_request_id: u64,
    last_error: Option<String>,
}

impl LspWorkspace {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn load_workspace(&mut self, root: &Path) {
        self.shutdown();
        let root = canonical_path(root);
        let config = discover_server_config(&root);
        let servers = config
            .servers
            .iter()
            .cloned()
            .map(|spec| ServerSlot {
                spec,
                runtime: None,
                phase: ServerPhase::Idle,
            })
            .collect();
        self.root = Some(root);
        self.last_error = config.warnings.first().cloned();
        self.config = config;
        self.servers = servers;
        self.documents.clear();
        self.diagnostics.clear();
        self.raw_diagnostics.clear();
        self.completion_requests.clear();
        self.definition_requests.clear();
        self.hover_requests.clear();
        self.signature_requests.clear();
        self.formatting_requests.clear();
        self.reference_requests.clear();
        self.rename_requests.clear();
        self.code_action_requests.clear();
    }

    pub(super) fn shutdown(&mut self) {
        for server in &mut self.servers {
            if let Some(mut runtime) = server.runtime.take() {
                runtime.shutdown();
            }
        }
        self.documents.clear();
        self.diagnostics.clear();
        self.raw_diagnostics.clear();
        self.completion_requests.clear();
        self.definition_requests.clear();
        self.hover_requests.clear();
        self.signature_requests.clear();
        self.formatting_requests.clear();
        self.reference_requests.clear();
        self.rename_requests.clear();
        self.code_action_requests.clear();
    }

    pub(super) fn sync_open_documents(&mut self, documents: &[(PathBuf, String)], notify: &Notify) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let desired = documents
            .iter()
            .map(|(path, text)| (canonical_path(path), text.clone()))
            .collect::<BTreeMap<_, _>>();
        let stale = self
            .documents
            .keys()
            .filter(|path| !desired.contains_key(*path))
            .cloned()
            .collect::<Vec<_>>();
        for path in stale {
            if let Some(state) = self.documents.remove(&path)
                && let Some(runtime) = self
                    .servers
                    .get(state.server_index)
                    .and_then(|server| server.runtime.as_ref())
            {
                runtime.send(LspCommand::DidClose { path: path.clone() });
            }
            self.diagnostics.remove(&path);
            self.raw_diagnostics.remove(&path);
        }
        for (path, text) in desired {
            let relative = path.strip_prefix(&root).unwrap_or(&path);
            self.sync_document(relative, &text, notify);
        }
        self.diagnostics
            .retain(|path, _| self.documents.contains_key(path));
        self.raw_diagnostics
            .retain(|path, _| self.documents.contains_key(path));
    }

    pub(super) fn sync_document(&mut self, relative: &Path, text: &str, notify: &Notify) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let path = canonical_path(&root.join(relative));
        let Some((server_index, language_id)) = self.server_for_path(&path) else {
            return;
        };
        let fingerprint = text_fingerprint(text);
        if let Some(state) = self.documents.get(&path).cloned() {
            if state.server_index == server_index {
                if state.fingerprint == fingerprint {
                    return;
                }
                let runtime_available = self
                    .servers
                    .get(server_index)
                    .and_then(|server| server.runtime.as_ref())
                    .is_some();
                if runtime_available {
                    let version = state.version.saturating_add(1);
                    if let Some(state) = self.documents.get_mut(&path) {
                        state.version = version;
                        state.fingerprint = fingerprint;
                    }
                    if let Some(runtime) = self
                        .servers
                        .get(server_index)
                        .and_then(|server| server.runtime.as_ref())
                    {
                        runtime.send(LspCommand::DidChange {
                            path,
                            version,
                            text: text.to_owned(),
                        });
                    }
                    return;
                }
                self.documents.remove(&path);
                self.diagnostics.remove(&path);
                self.raw_diagnostics.remove(&path);
            } else {
                if let Some(runtime) = self
                    .servers
                    .get(state.server_index)
                    .and_then(|server| server.runtime.as_ref())
                {
                    runtime.send(LspCommand::DidClose { path: path.clone() });
                }
                self.documents.remove(&path);
                self.diagnostics.remove(&path);
                self.raw_diagnostics.remove(&path);
            }
        }
        if !self.ensure_runtime(server_index, notify) {
            return;
        }
        let version = 1;
        let Some(runtime) = self
            .servers
            .get(server_index)
            .and_then(|server| server.runtime.as_ref())
        else {
            return;
        };
        runtime.send(LspCommand::DidOpen {
            path: path.clone(),
            language_id: language_id.clone(),
            version,
            text: text.to_owned(),
        });
        self.documents.insert(
            path,
            DocumentState {
                server_index,
                version,
                fingerprint,
            },
        );
    }

    pub(super) fn request_completion(
        &mut self,
        relative: &Path,
        text: &str,
        focus_byte: usize,
        prefix_start: usize,
        notify: &Notify,
    ) -> Option<u64> {
        self.ensure_live_document(relative, text, notify);
        let root = self.root.as_ref()?;
        let path = canonical_path(&root.join(relative));
        let (server_index, version) = {
            let state = self.documents.get(&path)?;
            (state.server_index, state.version)
        };
        let focus_byte = focus_byte.min(text.len());
        let (line, character) = lsp_position_for_byte(text, focus_byte);
        let request_id = self.next_request_id();
        self.completion_requests.insert(
            request_id,
            CompletionContext {
                path: path.clone(),
                version,
                focus_byte,
                prefix_start: prefix_start.min(focus_byte),
            },
        );
        let runtime = self.servers.get(server_index)?.runtime.as_ref()?;
        runtime.send(LspCommand::Completion {
            request_id,
            path,
            version,
            position: LspPosition { line, character },
        });
        Some(request_id)
    }

    pub(super) fn cancel_completion(&mut self) {
        self.completion_requests.clear();
    }

    fn ensure_live_document(&mut self, relative: &Path, text: &str, notify: &Notify) {
        self.sync_document(relative, text, notify);
        let Some(root) = self.root.as_ref() else {
            return;
        };
        let path = canonical_path(&root.join(relative));
        let runtime_missing = self
            .documents
            .get(&path)
            .and_then(|state| self.servers.get(state.server_index))
            .is_some_and(|server| server.runtime.is_none());
        if !runtime_missing {
            return;
        }
        self.documents.remove(&path);
        self.diagnostics.remove(&path);
        self.raw_diagnostics.remove(&path);
        self.sync_document(relative, text, notify);
    }

    pub(super) fn request_definition(
        &mut self,
        relative: &Path,
        text: &str,
        focus_byte: usize,
        notify: &Notify,
    ) -> Option<u64> {
        self.ensure_live_document(relative, text, notify);
        let root = self.root.as_ref()?;
        let path = canonical_path(&root.join(relative));
        let (server_index, version) = {
            let state = self.documents.get(&path)?;
            (state.server_index, state.version)
        };
        let focus_byte = focus_byte.min(text.len());
        let (line, character) = lsp_position_for_byte(text, focus_byte);
        let request_id = self.next_request_id();
        self.definition_requests.insert(
            request_id,
            DefinitionContext {
                path: path.clone(),
                version,
                focus_byte,
            },
        );
        let runtime = self.servers.get(server_index)?.runtime.as_ref()?;
        runtime.send(LspCommand::Definition {
            request_id,
            path,
            version,
            position: LspPosition { line, character },
        });
        Some(request_id)
    }

    pub(super) fn request_hover(
        &mut self,
        relative: &Path,
        text: &str,
        focus_byte: usize,
        notify: &Notify,
    ) -> Option<u64> {
        self.hover_requests.clear();
        self.ensure_live_document(relative, text, notify);
        let root = self.root.as_ref()?;
        let path = canonical_path(&root.join(relative));
        let (server_index, version) = {
            let state = self.documents.get(&path)?;
            (state.server_index, state.version)
        };
        let focus_byte = floor_char_boundary(text, focus_byte.min(text.len()));
        let (line, character) = lsp_position_for_byte(text, focus_byte);
        let request_id = self.next_request_id();
        self.hover_requests.insert(
            request_id,
            PositionContext {
                path: path.clone(),
                version,
                focus_byte,
            },
        );
        let runtime = self.servers.get(server_index)?.runtime.as_ref()?;
        runtime.send(LspCommand::Hover {
            request_id,
            path,
            version,
            position: LspPosition { line, character },
        });
        Some(request_id)
    }

    pub(super) fn request_signature_help(
        &mut self,
        relative: &Path,
        text: &str,
        focus_byte: usize,
        trigger: Option<LspSignatureTrigger>,
        notify: &Notify,
    ) -> Option<u64> {
        self.signature_requests.clear();
        self.ensure_live_document(relative, text, notify);
        let root = self.root.as_ref()?;
        let path = canonical_path(&root.join(relative));
        let (server_index, version) = {
            let state = self.documents.get(&path)?;
            (state.server_index, state.version)
        };
        let focus_byte = floor_char_boundary(text, focus_byte.min(text.len()));
        let (line, character) = lsp_position_for_byte(text, focus_byte);
        let request_id = self.next_request_id();
        self.signature_requests.insert(
            request_id,
            PositionContext {
                path: path.clone(),
                version,
                focus_byte,
            },
        );
        let runtime = self.servers.get(server_index)?.runtime.as_ref()?;
        runtime.send(LspCommand::SignatureHelp {
            request_id,
            path,
            version,
            position: LspPosition { line, character },
            trigger,
        });
        Some(request_id)
    }

    pub(super) fn request_formatting(
        &mut self,
        relative: &Path,
        text: &str,
        tab_width: usize,
        use_tabs: bool,
        notify: &Notify,
    ) -> Option<u64> {
        self.formatting_requests.clear();
        self.ensure_live_document(relative, text, notify);
        let root = self.root.as_ref()?;
        let path = canonical_path(&root.join(relative));
        let (server_index, version) = {
            let state = self.documents.get(&path)?;
            (state.server_index, state.version)
        };
        let request_id = self.next_request_id();
        self.formatting_requests.insert(
            request_id,
            FormattingContext {
                path: path.clone(),
                version,
            },
        );
        let runtime = self.servers.get(server_index)?.runtime.as_ref()?;
        runtime.send(LspCommand::Formatting {
            request_id,
            path,
            version,
            options: LspFormattingOptions {
                tab_size: tab_width.clamp(1, 8) as u32,
                insert_spaces: !use_tabs,
            },
        });
        Some(request_id)
    }

    pub(super) fn request_references(
        &mut self,
        relative: &Path,
        text: &str,
        focus_byte: usize,
        notify: &Notify,
    ) -> Option<u64> {
        self.reference_requests.clear();
        self.ensure_live_document(relative, text, notify);
        let root = self.root.as_ref()?;
        let path = canonical_path(&root.join(relative));
        let (server_index, version) = {
            let state = self.documents.get(&path)?;
            (state.server_index, state.version)
        };
        let focus_byte = focus_byte.min(text.len());
        let (line, character) = lsp_position_for_byte(text, focus_byte);
        let request_id = self.next_request_id();
        self.servers
            .get(server_index)
            .and_then(|server| server.runtime.as_ref())?;
        self.reference_requests.insert(
            request_id,
            PositionContext {
                path: path.clone(),
                version,
                focus_byte,
            },
        );
        let runtime = self.servers.get(server_index)?.runtime.as_ref()?;
        runtime.send(LspCommand::References {
            request_id,
            path,
            version,
            position: LspPosition { line, character },
            include_declaration: true,
        });
        Some(request_id)
    }

    pub(super) fn request_rename(
        &mut self,
        relative: &Path,
        text: &str,
        focus_byte: usize,
        new_name: &str,
        notify: &Notify,
    ) -> Option<u64> {
        self.rename_requests.clear();
        if new_name.trim().is_empty() {
            return None;
        }
        self.ensure_live_document(relative, text, notify);
        let root = self.root.as_ref()?;
        let path = canonical_path(&root.join(relative));
        let (server_index, version) = {
            let state = self.documents.get(&path)?;
            (state.server_index, state.version)
        };
        let focus_byte = focus_byte.min(text.len());
        let (line, character) = lsp_position_for_byte(text, focus_byte);
        let request_id = self.next_request_id();
        self.servers
            .get(server_index)
            .and_then(|server| server.runtime.as_ref())?;
        self.rename_requests.insert(
            request_id,
            PositionContext {
                path: path.clone(),
                version,
                focus_byte,
            },
        );
        let runtime = self.servers.get(server_index)?.runtime.as_ref()?;
        runtime.send(LspCommand::Rename {
            request_id,
            path,
            version,
            position: LspPosition { line, character },
            new_name: new_name.to_owned(),
        });
        Some(request_id)
    }

    pub(super) fn request_code_actions(
        &mut self,
        relative: &Path,
        text: &str,
        anchor_byte: usize,
        focus_byte: usize,
        notify: &Notify,
    ) -> Option<u64> {
        self.code_action_requests.clear();
        self.ensure_live_document(relative, text, notify);
        let root = self.root.as_ref()?;
        let path = canonical_path(&root.join(relative));
        let (server_index, version) = {
            let state = self.documents.get(&path)?;
            (state.server_index, state.version)
        };
        self.servers
            .get(server_index)
            .and_then(|server| server.runtime.as_ref())?;
        let focus_byte = floor_char_boundary(text, focus_byte.min(text.len()));
        let anchor_byte = floor_char_boundary(text, anchor_byte.min(text.len()));
        let range = code_action_range(text, anchor_byte, focus_byte);
        let diagnostics = self
            .raw_diagnostics
            .get(&path)
            .map(|items| {
                items
                    .iter()
                    .filter(|diagnostic| {
                        diagnostic.range.end.line >= range.start.line
                            && diagnostic.range.start.line <= range.end.line
                    })
                    .take(MAX_CODE_ACTION_DIAGNOSTICS)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let request_id = self.next_request_id();
        self.code_action_requests.insert(
            request_id,
            CodeActionContext {
                path: path.clone(),
                version,
                focus_byte,
            },
        );
        let runtime = self.servers.get(server_index)?.runtime.as_ref()?;
        runtime.send(LspCommand::CodeActions {
            request_id,
            path,
            version,
            range,
            diagnostics,
        });
        Some(request_id)
    }

    pub(super) fn cancel_reference_requests(&mut self) {
        self.reference_requests.clear();
    }

    pub(super) fn cancel_hover_requests(&mut self) {
        self.hover_requests.clear();
    }

    pub(super) fn cancel_signature_help_requests(&mut self) {
        self.signature_requests.clear();
    }

    pub(super) fn cancel_formatting_requests(&mut self) {
        self.formatting_requests.clear();
    }

    pub(super) fn cancel_rename_requests(&mut self) {
        self.rename_requests.clear();
    }

    pub(super) fn cancel_code_action_requests(&mut self) {
        self.code_action_requests.clear();
    }

    pub(super) fn poll<'a>(
        &mut self,
        text_for: impl Fn(&Path) -> Option<&'a str>,
    ) -> Vec<LspUiEvent> {
        let mut runtime_events = Vec::new();
        for (server_index, server) in self.servers.iter().enumerate() {
            let Some(runtime) = server.runtime.as_ref() else {
                continue;
            };
            while let Some(event) = runtime.try_event() {
                runtime_events.push((server_index, event));
            }
        }
        let mut ui_events = Vec::new();
        for (server_index, event) in runtime_events {
            match event {
                LspEvent::Ready => {
                    if let Some(server) = self.servers.get_mut(server_index) {
                        server.phase = ServerPhase::Ready;
                    }
                    ui_events.push(LspUiEvent::StatusChanged);
                }
                LspEvent::Failed(error) => {
                    self.last_error = Some(error);
                    let message = self
                        .last_error
                        .clone()
                        .unwrap_or_else(|| "语言服务器异常退出".to_owned());
                    if let Some(server) = self.servers.get_mut(server_index) {
                        server.phase = ServerPhase::Failed(message.clone());
                        server.runtime = None;
                    }
                    ui_events.push(LspUiEvent::StatusChanged);
                    let failed_paths = self
                        .documents
                        .iter()
                        .filter(|(_, state)| state.server_index == server_index)
                        .map(|(path, _)| path.clone())
                        .collect::<Vec<_>>();
                    for path in &failed_paths {
                        self.diagnostics.remove(path);
                        self.raw_diagnostics.remove(path);
                    }
                    let completion_requests = self
                        .completion_requests
                        .iter()
                        .filter(|(_, context)| failed_paths.contains(&context.path))
                        .map(|(request_id, _)| *request_id)
                        .collect::<Vec<_>>();
                    for request_id in completion_requests {
                        self.completion_requests.remove(&request_id);
                        ui_events.push(LspUiEvent::CompletionFailed {
                            request_id,
                            message: message.clone(),
                        });
                    }
                    let definition_requests = self
                        .definition_requests
                        .iter()
                        .filter(|(_, context)| failed_paths.contains(&context.path))
                        .map(|(request_id, _)| *request_id)
                        .collect::<Vec<_>>();
                    for request_id in definition_requests {
                        let Some(context) = self.definition_requests.remove(&request_id) else {
                            continue;
                        };
                        let relative = self
                            .root
                            .as_ref()
                            .and_then(|root| context.path.strip_prefix(root).ok())
                            .unwrap_or(&context.path)
                            .to_path_buf();
                        ui_events.push(LspUiEvent::DefinitionFailed {
                            request_id,
                            source_path: relative,
                            focus_byte: context.focus_byte,
                            message: message.clone(),
                        });
                    }
                    let reference_requests = self
                        .reference_requests
                        .iter()
                        .filter(|(_, context)| failed_paths.contains(&context.path))
                        .map(|(request_id, _)| *request_id)
                        .collect::<Vec<_>>();
                    for request_id in reference_requests {
                        let Some(context) = self.reference_requests.remove(&request_id) else {
                            continue;
                        };
                        let relative = self.relative_path(&context.path);
                        ui_events.push(LspUiEvent::ReferencesFailed {
                            request_id,
                            source_path: relative,
                            focus_byte: context.focus_byte,
                            message: message.clone(),
                        });
                    }
                    let rename_requests = self
                        .rename_requests
                        .iter()
                        .filter(|(_, context)| failed_paths.contains(&context.path))
                        .map(|(request_id, _)| *request_id)
                        .collect::<Vec<_>>();
                    for request_id in rename_requests {
                        let Some(context) = self.rename_requests.remove(&request_id) else {
                            continue;
                        };
                        let relative = self.relative_path(&context.path);
                        ui_events.push(LspUiEvent::RenameFailed {
                            request_id,
                            source_path: relative,
                            focus_byte: context.focus_byte,
                            message: message.clone(),
                        });
                    }
                    let code_action_requests = self
                        .code_action_requests
                        .iter()
                        .filter(|(_, context)| failed_paths.contains(&context.path))
                        .map(|(request_id, _)| *request_id)
                        .collect::<Vec<_>>();
                    for request_id in code_action_requests {
                        let Some(context) = self.code_action_requests.remove(&request_id) else {
                            continue;
                        };
                        ui_events.push(LspUiEvent::CodeActionsFailed {
                            request_id,
                            source_path: self.relative_path(&context.path),
                            focus_byte: context.focus_byte,
                            message: message.clone(),
                        });
                    }
                    let formatting_requests = self
                        .formatting_requests
                        .iter()
                        .filter(|(_, context)| failed_paths.contains(&context.path))
                        .map(|(request_id, _)| *request_id)
                        .collect::<Vec<_>>();
                    for request_id in formatting_requests {
                        let Some(context) = self.formatting_requests.remove(&request_id) else {
                            continue;
                        };
                        ui_events.push(LspUiEvent::FormattingFailed {
                            request_id,
                            source_path: self.relative_path(&context.path),
                            message: message.clone(),
                        });
                    }
                    let signature_requests = self
                        .signature_requests
                        .iter()
                        .filter(|(_, context)| failed_paths.contains(&context.path))
                        .map(|(request_id, _)| *request_id)
                        .collect::<Vec<_>>();
                    for request_id in signature_requests {
                        self.signature_requests.remove(&request_id);
                        ui_events.push(LspUiEvent::SignatureHelpFailed { request_id });
                    }
                }
                LspEvent::Diagnostics {
                    path,
                    version,
                    diagnostics,
                } => {
                    let path = canonical_path(&path);
                    let Some(state) = self.documents.get(&path) else {
                        continue;
                    };
                    if version.is_some_and(|version| version != state.version) {
                        continue;
                    }
                    let Some(text) = text_for(&path) else {
                        continue;
                    };
                    let relative = self
                        .root
                        .as_ref()
                        .and_then(|root| path.strip_prefix(root).ok())
                        .unwrap_or(&path)
                        .to_path_buf();
                    let converted = diagnostics
                        .iter()
                        .map(|diagnostic| convert_diagnostic(&relative, text, diagnostic))
                        .collect::<Vec<_>>();
                    if converted.is_empty() {
                        self.diagnostics.remove(&path);
                        self.raw_diagnostics.remove(&path);
                    } else {
                        self.diagnostics.insert(path.clone(), converted);
                        self.raw_diagnostics.insert(path, diagnostics);
                    }
                    ui_events.push(LspUiEvent::DiagnosticsChanged);
                }
                LspEvent::Completion {
                    request_id,
                    path,
                    version,
                    items,
                } => {
                    let Some(context) = self.completion_requests.remove(&request_id) else {
                        continue;
                    };
                    let path = canonical_path(&path);
                    let current_version = self.documents.get(&path).map(|state| state.version);
                    if context.path != path
                        || context.version != version
                        || current_version != Some(version)
                    {
                        continue;
                    }
                    let Some(text) = text_for(&path) else {
                        continue;
                    };
                    let relative = self
                        .root
                        .as_ref()
                        .and_then(|root| path.strip_prefix(root).ok())
                        .unwrap_or(&path)
                        .to_path_buf();
                    let items = convert_completion_items(text, &context, items);
                    ui_events.push(LspUiEvent::Completion {
                        request_id,
                        path: relative,
                        focus_byte: context.focus_byte,
                        items,
                    });
                }
                LspEvent::Definition {
                    request_id,
                    path,
                    version,
                    locations,
                } => {
                    let Some(context) = self.definition_requests.remove(&request_id) else {
                        continue;
                    };
                    let path = canonical_path(&path);
                    let current_version = self.documents.get(&path).map(|state| state.version);
                    if context.path != path
                        || context.version != version
                        || current_version != Some(version)
                    {
                        continue;
                    }
                    let target = self
                        .root
                        .as_ref()
                        .and_then(|root| location_target(root, &locations, &text_for));
                    let relative = self
                        .root
                        .as_ref()
                        .and_then(|root| context.path.strip_prefix(root).ok())
                        .unwrap_or(&context.path)
                        .to_path_buf();
                    ui_events.push(LspUiEvent::Definition {
                        request_id,
                        source_path: relative,
                        focus_byte: context.focus_byte,
                        target,
                    });
                }
                LspEvent::References {
                    request_id,
                    path,
                    version,
                    locations,
                } => {
                    let Some(context) = self.reference_requests.remove(&request_id) else {
                        continue;
                    };
                    let path = canonical_path(&path);
                    let current_version = self.documents.get(&path).map(|state| state.version);
                    if context.path != path
                        || context.version != version
                        || current_version != Some(version)
                    {
                        continue;
                    }
                    let references = self
                        .root
                        .as_ref()
                        .map(|root| convert_references(root, &locations, &text_for))
                        .unwrap_or_default();
                    ui_events.push(LspUiEvent::References {
                        request_id,
                        source_path: self.relative_path(&context.path),
                        focus_byte: context.focus_byte,
                        references,
                    });
                }
                LspEvent::Rename {
                    request_id,
                    path,
                    version,
                    edit,
                } => {
                    let Some(context) = self.rename_requests.remove(&request_id) else {
                        continue;
                    };
                    let path = canonical_path(&path);
                    let current_version = self.documents.get(&path).map(|state| state.version);
                    if context.path != path
                        || context.version != version
                        || current_version != Some(version)
                    {
                        continue;
                    }
                    let source_path = self.relative_path(&context.path);
                    let result = match edit {
                        Some(edit) => self.convert_workspace_edit(edit, &text_for),
                        None => Err("语言服务器未返回重命名编辑".to_owned()),
                    };
                    match result {
                        Ok(files) if !files.is_empty() => {
                            ui_events.push(LspUiEvent::Rename {
                                request_id,
                                source_path,
                                focus_byte: context.focus_byte,
                                files,
                            });
                        }
                        Ok(_) => {
                            ui_events.push(LspUiEvent::RenameFailed {
                                request_id,
                                source_path,
                                focus_byte: context.focus_byte,
                                message: "语言服务器没有产生实际文本修改".to_owned(),
                            });
                        }
                        Err(message) => {
                            ui_events.push(LspUiEvent::RenameFailed {
                                request_id,
                                source_path,
                                focus_byte: context.focus_byte,
                                message,
                            });
                        }
                    }
                }
                LspEvent::CodeActions {
                    request_id,
                    path,
                    version,
                    actions,
                } => {
                    let Some(context) = self.code_action_requests.remove(&request_id) else {
                        continue;
                    };
                    let path = canonical_path(&path);
                    let current_version = self.documents.get(&path).map(|state| state.version);
                    if context.path != path
                        || context.version != version
                        || current_version != Some(version)
                    {
                        continue;
                    }
                    let source_path = self.relative_path(&context.path);
                    let mut converted = Vec::new();
                    let mut first_error = None;
                    for action in actions {
                        match self.convert_workspace_edit(action.edit, &text_for) {
                            Ok(files) if !files.is_empty() => converted.push(LspCodeAction {
                                title: action.title,
                                kind: action.kind,
                                preferred: action.preferred,
                                files,
                            }),
                            Ok(_) => {
                                first_error
                                    .get_or_insert_with(|| "语言服务器返回了空代码操作".to_owned());
                            }
                            Err(message) => {
                                first_error.get_or_insert(message);
                            }
                        }
                        if converted.len() >= MAX_CODE_ACTIONS {
                            break;
                        }
                    }
                    if converted.is_empty()
                        && let Some(message) = first_error
                    {
                        ui_events.push(LspUiEvent::CodeActionsFailed {
                            request_id,
                            source_path,
                            focus_byte: context.focus_byte,
                            message,
                        });
                    } else {
                        ui_events.push(LspUiEvent::CodeActions {
                            request_id,
                            source_path,
                            focus_byte: context.focus_byte,
                            actions: converted,
                        });
                    }
                }
                LspEvent::Hover {
                    request_id,
                    path,
                    version,
                    hover,
                } => {
                    let Some(context) = self.hover_requests.remove(&request_id) else {
                        continue;
                    };
                    let path = canonical_path(&path);
                    let current_version = self.documents.get(&path).map(|state| state.version);
                    if context.path != path
                        || context.version != version
                        || current_version != Some(version)
                    {
                        continue;
                    }
                    let source_path = self.relative_path(&context.path);
                    let (contents, range) = match hover {
                        Some(hover) => {
                            let range = text_for(&path).and_then(|text| {
                                hover
                                    .range
                                    .as_ref()
                                    .and_then(|range| hover_range_bytes(text, range))
                            });
                            (hover.contents, range)
                        }
                        None => (String::new(), None),
                    };
                    ui_events.push(LspUiEvent::Hover {
                        request_id,
                        source_path,
                        focus_byte: context.focus_byte,
                        contents,
                        range,
                    });
                }
                LspEvent::SignatureHelp {
                    request_id,
                    path,
                    version,
                    help,
                } => {
                    let Some(context) = self.signature_requests.remove(&request_id) else {
                        continue;
                    };
                    let path = canonical_path(&path);
                    let current_version = self.documents.get(&path).map(|state| state.version);
                    if context.path != path
                        || context.version != version
                        || current_version != Some(version)
                    {
                        continue;
                    }
                    ui_events.push(LspUiEvent::SignatureHelp {
                        request_id,
                        source_path: self.relative_path(&context.path),
                        focus_byte: context.focus_byte,
                        help,
                    });
                }
                LspEvent::Formatting {
                    request_id,
                    path,
                    version,
                    edits,
                } => {
                    let Some(context) = self.formatting_requests.remove(&request_id) else {
                        continue;
                    };
                    let path = canonical_path(&path);
                    let current_version = self.documents.get(&path).map(|state| state.version);
                    if context.path != path
                        || context.version != version
                        || current_version != Some(version)
                    {
                        continue;
                    }
                    let Some(text) = text_for(&path) else {
                        continue;
                    };
                    let source_path = self.relative_path(&context.path);
                    match convert_text_edits(text, edits) {
                        Ok(edits) => ui_events.push(LspUiEvent::Formatting {
                            request_id,
                            source_path,
                            edits,
                        }),
                        Err(message) => ui_events.push(LspUiEvent::FormattingFailed {
                            request_id,
                            source_path,
                            message,
                        }),
                    }
                }
                LspEvent::RequestError {
                    request_id,
                    message,
                } => {
                    if self.completion_requests.remove(&request_id).is_some() {
                        ui_events.push(LspUiEvent::CompletionFailed {
                            request_id,
                            message,
                        });
                    } else if let Some(context) = self.definition_requests.remove(&request_id) {
                        let relative = self
                            .root
                            .as_ref()
                            .and_then(|root| context.path.strip_prefix(root).ok())
                            .unwrap_or(&context.path)
                            .to_path_buf();
                        ui_events.push(LspUiEvent::DefinitionFailed {
                            request_id,
                            source_path: relative,
                            focus_byte: context.focus_byte,
                            message,
                        });
                    } else if let Some(context) = self.reference_requests.remove(&request_id) {
                        ui_events.push(LspUiEvent::ReferencesFailed {
                            request_id,
                            source_path: self.relative_path(&context.path),
                            focus_byte: context.focus_byte,
                            message,
                        });
                    } else if self.hover_requests.remove(&request_id).is_some() {
                        ui_events.push(LspUiEvent::HoverFailed { request_id });
                    } else if self.signature_requests.remove(&request_id).is_some() {
                        ui_events.push(LspUiEvent::SignatureHelpFailed { request_id });
                    } else if let Some(context) = self.rename_requests.remove(&request_id) {
                        ui_events.push(LspUiEvent::RenameFailed {
                            request_id,
                            source_path: self.relative_path(&context.path),
                            focus_byte: context.focus_byte,
                            message,
                        });
                    } else if let Some(context) = self.code_action_requests.remove(&request_id) {
                        ui_events.push(LspUiEvent::CodeActionsFailed {
                            request_id,
                            source_path: self.relative_path(&context.path),
                            focus_byte: context.focus_byte,
                            message,
                        });
                    } else if let Some(context) = self.formatting_requests.remove(&request_id) {
                        ui_events.push(LspUiEvent::FormattingFailed {
                            request_id,
                            source_path: self.relative_path(&context.path),
                            message,
                        });
                    }
                }
            }
        }
        ui_events
    }

    pub(super) fn diagnostics(&self) -> impl Iterator<Item = &SourceDiagnostic> {
        self.diagnostics.values().flatten()
    }

    pub(super) fn supports_path(&self, relative: &Path) -> bool {
        let Some(root) = self.root.as_ref() else {
            return false;
        };
        self.server_for_path(&canonical_path(&root.join(relative)))
            .is_some()
    }

    pub(super) fn diagnostics_for_path(&self, relative: &Path) -> &[SourceDiagnostic] {
        let path = self
            .root
            .as_ref()
            .map(|root| canonical_path(&root.join(relative)))
            .unwrap_or_else(|| relative.to_path_buf());
        self.diagnostics
            .get(&path)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(super) fn status(&self) -> LspStatus {
        if self.servers.is_empty() {
            return if self.config.source.is_some() {
                LspStatus::Failed
            } else {
                LspStatus::Disabled
            };
        }
        let ready = self
            .servers
            .iter()
            .filter(|server| server.phase == ServerPhase::Ready)
            .count();
        let starting = self
            .servers
            .iter()
            .any(|server| server.phase == ServerPhase::Starting);
        let failed = self
            .servers
            .iter()
            .filter(|server| matches!(server.phase, ServerPhase::Failed(_)))
            .count();
        if ready == self.servers.len() {
            LspStatus::Ready
        } else if failed == self.servers.len() {
            LspStatus::Failed
        } else if failed > 0 || ready > 0 {
            LspStatus::Degraded
        } else if starting {
            LspStatus::Starting
        } else {
            LspStatus::Standby
        }
    }

    pub(super) fn status_detail(&self) -> String {
        let mut lines = Vec::new();
        if let Some(source) = self.config.source.as_ref() {
            lines.push(format!("配置文件：{}", source.display()));
        }
        for server in &self.servers {
            let state = match &server.phase {
                ServerPhase::Idle => "未启动",
                ServerPhase::Starting => "启动中",
                ServerPhase::Ready => "就绪",
                ServerPhase::Failed(error) => error.as_str(),
            };
            lines.push(format!(
                "{} ({})：{state}",
                server.spec.name, server.spec.command
            ));
        }
        for warning in &self.config.warnings {
            lines.push(format!("警告：{warning}"));
        }
        if self.servers.is_empty()
            && self.config.source.is_none()
            && self.config.warnings.is_empty()
        {
            lines.push(
                "未发现 rust-analyzer、typescript-language-server、clangd、gopls 等语言服务器。"
                    .to_owned(),
            );
        }
        lines.join("\n")
    }

    fn next_request_id(&mut self) -> u64 {
        self.next_request_id = self.next_request_id.wrapping_add(1).max(1);
        self.next_request_id
    }

    fn relative_path(&self, path: &Path) -> PathBuf {
        self.root
            .as_ref()
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path)
            .to_path_buf()
    }

    fn convert_workspace_edit<'a>(
        &self,
        edit: LspWorkspaceEdit,
        text_for: &impl Fn(&Path) -> Option<&'a str>,
    ) -> Result<Vec<LspFileEdits>, String> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| "尚未打开工作区".to_owned())?;
        let mut grouped: BTreeMap<PathBuf, (Option<i64>, Vec<deveco_lsp::LspTextEdit>)> =
            BTreeMap::new();
        let mut edit_count = 0usize;
        for file in edit.files {
            let path = canonical_path(&file.path);
            if path.strip_prefix(root).is_err() {
                return Err("语言服务器返回了工作区外的文件编辑，已拒绝应用".to_owned());
            }
            if let Some(expected) = file.version {
                let current = self.documents.get(&path).map(|state| state.version);
                if current != Some(expected) {
                    return Err("文档在工作区编辑期间发生变化，已拒绝过期编辑".to_owned());
                }
            }
            edit_count = edit_count.saturating_add(file.edits.len());
            if edit_count > MAX_RENAME_EDITS {
                return Err("语言服务器返回的工作区编辑过多，已拒绝应用".to_owned());
            }
            let entry = grouped.entry(path).or_insert((None, Vec::new()));
            if let Some(version) = file.version {
                if entry.0.is_some_and(|existing| existing != version) {
                    return Err("语言服务器对同一文件返回了冲突版本".to_owned());
                }
                entry.0 = Some(version);
            }
            entry.1.extend(file.edits);
        }

        let mut files = Vec::new();
        for (absolute, (_, raw_edits)) in grouped {
            let Ok(relative) = absolute.strip_prefix(root) else {
                continue;
            };
            let text = text_for(&absolute)
                .map(str::to_owned)
                .or_else(|| read_bounded_text(&absolute))
                .ok_or_else(|| format!("无法读取编辑目标 {}，已拒绝应用", relative.display()))?;
            let edits = convert_text_edits(&text, raw_edits)?;
            if !edits.is_empty() {
                files.push(LspFileEdits {
                    path: relative.to_path_buf(),
                    edits,
                    fingerprint: text_fingerprint(&text),
                });
            }
        }
        Ok(files)
    }

    fn server_for_path(&self, path: &Path) -> Option<(usize, String)> {
        self.servers.iter().enumerate().find_map(|(index, server)| {
            server
                .spec
                .language_id_for(path)
                .map(|language_id| (index, language_id.to_owned()))
        })
    }

    fn ensure_runtime(&mut self, index: usize, notify: &Notify) -> bool {
        let Some(server) = self.servers.get_mut(index) else {
            return false;
        };
        if server.runtime.is_some() {
            return true;
        }
        let root = self.root.clone().unwrap_or_else(|| PathBuf::from("."));
        server.phase = ServerPhase::Starting;
        match LspRuntime::launch(&server.spec, &root, Arc::clone(notify)) {
            Ok(runtime) => {
                server.runtime = Some(runtime);
                true
            }
            Err(error) => {
                self.last_error = Some(error.clone());
                server.phase = ServerPhase::Failed(error);
                false
            }
        }
    }
}

fn canonical_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn read_bounded_text(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > deveco_core::workspace::MAX_TEXT_FILE_BYTES {
        return None;
    }
    fs::read_to_string(path)
        .ok()
        .filter(|text| text.len() as u64 <= deveco_core::workspace::MAX_TEXT_FILE_BYTES)
}

fn convert_text_edits(
    text: &str,
    raw_edits: Vec<deveco_lsp::LspTextEdit>,
) -> Result<Vec<LspDocumentEdit>, String> {
    let mut edits = Vec::new();
    for edit in raw_edits {
        let Some(start) = checked_byte_offset_for_lsp_position(text, &edit.range.start) else {
            return Err("语言服务器返回了越界的编辑范围".to_owned());
        };
        let Some(end) = checked_byte_offset_for_lsp_position(text, &edit.range.end) else {
            return Err("语言服务器返回了越界的编辑范围".to_owned());
        };
        if start > end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            return Err("语言服务器返回了无效的编辑范围".to_owned());
        }
        let original = text
            .get(start..end)
            .ok_or_else(|| "语言服务器返回了无效的字符边界".to_owned())?;
        if original != edit.new_text {
            edits.push(LspDocumentEdit {
                byte_start: start,
                byte_end: end,
                new_text: edit.new_text,
            });
        }
    }
    edits.sort_by_key(|edit| (edit.byte_start, edit.byte_end));
    if edits.windows(2).any(|pair| {
        pair[1].byte_start < pair[0].byte_end
            || (pair[1].byte_start == pair[0].byte_start
                && (pair[1].byte_end > pair[1].byte_start || pair[0].byte_end > pair[0].byte_start))
    }) {
        return Err("语言服务器返回了重叠的编辑，已拒绝应用".to_owned());
    }
    Ok(edits)
}

fn convert_references<'a>(
    root: &Path,
    locations: &[deveco_lsp::LspLocation],
    text_for: &impl Fn(&Path) -> Option<&'a str>,
) -> Vec<LspReference> {
    let mut texts = HashMap::<PathBuf, Option<String>>::new();
    let mut seen = HashSet::<(PathBuf, usize, usize)>::new();
    let mut references = Vec::new();
    for location in locations {
        let absolute = canonical_path(&location.path);
        let Ok(relative) = absolute.strip_prefix(root) else {
            continue;
        };
        let text = texts.entry(absolute.clone()).or_insert_with(|| {
            text_for(&absolute)
                .map(str::to_owned)
                .or_else(|| read_bounded_text(&absolute))
        });
        let Some(text) = text.as_deref() else {
            continue;
        };
        let Some(byte_start) = checked_byte_offset_for_lsp_position(text, &location.range.start)
        else {
            continue;
        };
        let Some(byte_end) = checked_byte_offset_for_lsp_position(text, &location.range.end) else {
            continue;
        };
        if byte_start > byte_end
            || !text.is_char_boundary(byte_start)
            || !text.is_char_boundary(byte_end)
        {
            continue;
        }
        if !seen.insert((absolute.clone(), byte_start, byte_end)) {
            continue;
        }
        let (line, column) = line_column(text, byte_start);
        references.push(LspReference {
            path: relative.to_path_buf(),
            line,
            column,
            byte_start,
            byte_end,
        });
        if references.len() >= MAX_REFERENCES {
            break;
        }
    }
    references.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.byte_start.cmp(&right.byte_start))
            .then_with(|| left.byte_end.cmp(&right.byte_end))
    });
    references
}

fn text_fingerprint(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

pub(super) fn lsp_position_for_byte(text: &str, byte: usize) -> (u32, u32) {
    let byte = floor_char_boundary(text, byte.min(text.len()));
    let before = &text[..byte];
    let line = before.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let line_start = before.rfind('\n').map_or(0, |index| index + 1);
    let character = before[line_start..]
        .chars()
        .map(|character| character.len_utf16() as u32)
        .sum();
    (line, character)
}

fn code_action_range(text: &str, anchor: usize, focus: usize) -> LspRange {
    let anchor = floor_char_boundary(text, anchor.min(text.len()));
    let focus = floor_char_boundary(text, focus.min(text.len()));
    let (start, end) = if anchor == focus {
        let line_start = text[..focus].rfind('\n').map_or(0, |index| index + 1);
        let mut line_end = text[focus..]
            .find('\n')
            .map_or(text.len(), |index| focus + index);
        if line_end > line_start && text.as_bytes()[line_end - 1] == b'\r' {
            line_end -= 1;
        }
        (line_start, line_end)
    } else if anchor < focus {
        (anchor, focus)
    } else {
        (focus, anchor)
    };
    let (start_line, start_character) = lsp_position_for_byte(text, start);
    let (end_line, end_character) = lsp_position_for_byte(text, end);
    LspRange {
        start: LspPosition {
            line: start_line,
            character: start_character,
        },
        end: LspPosition {
            line: end_line,
            character: end_character,
        },
    }
}

fn byte_offset_for_lsp_position(text: &str, position: LspPosition) -> usize {
    let mut line = 0u32;
    let mut line_start = 0usize;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            if line == position.line {
                return offset_in_line(text, line_start, index, position.character);
            }
            line += 1;
            line_start = index + 1;
        }
    }
    if line == position.line {
        offset_in_line(text, line_start, text.len(), position.character)
    } else {
        text.len()
    }
}

fn hover_range_bytes(text: &str, range: &LspRange) -> Option<(usize, usize)> {
    let start = checked_byte_offset_for_lsp_position(text, &range.start)?;
    let end = checked_byte_offset_for_lsp_position(text, &range.end)?;
    (start < end && text.is_char_boundary(start) && text.is_char_boundary(end))
        .then_some((start, end))
}

fn checked_byte_offset_for_lsp_position(text: &str, position: &LspPosition) -> Option<usize> {
    let mut line = 0u32;
    let mut line_start = 0usize;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            if line == position.line {
                let content_end = if index > line_start && text.as_bytes()[index - 1] == b'\r' {
                    index - 1
                } else {
                    index
                };
                return checked_offset_in_line(text, line_start, content_end, position.character);
            }
            line += 1;
            line_start = index + 1;
        }
    }
    if line == position.line {
        checked_offset_in_line(text, line_start, text.len(), position.character)
    } else {
        None
    }
}

fn checked_offset_in_line(
    text: &str,
    start: usize,
    end: usize,
    target_units: u32,
) -> Option<usize> {
    let mut units = 0u32;
    for (offset, character) in text[start..end].char_indices() {
        if units == target_units {
            return Some(start + offset);
        }
        let next = units.checked_add(character.len_utf16() as u32)?;
        if target_units < next {
            return None;
        }
        units = next;
    }
    (units == target_units).then_some(end)
}

fn offset_in_line(text: &str, start: usize, end: usize, target_units: u32) -> usize {
    let mut units = 0u32;
    for (offset, character) in text[start..end].char_indices() {
        if units >= target_units {
            return start + offset;
        }
        let next = units + character.len_utf16() as u32;
        if next > target_units {
            return start + offset;
        }
        units = next;
    }
    end
}

fn floor_char_boundary(text: &str, mut byte: usize) -> usize {
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

fn line_column(text: &str, byte: usize) -> (usize, usize) {
    let byte = floor_char_boundary(text, byte.min(text.len()));
    let before = &text[..byte];
    let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let line_start = before.rfind('\n').map_or(0, |index| index + 1);
    let column = before[line_start..].chars().count() + 1;
    (line, column)
}

fn convert_diagnostic(path: &Path, text: &str, diagnostic: &LspDiagnostic) -> SourceDiagnostic {
    let start = byte_offset_for_lsp_position(text, diagnostic.range.start.clone());
    let end = byte_offset_for_lsp_position(text, diagnostic.range.end.clone());
    let (line, column) = line_column(text, start);
    let (end_line, end_column) = line_column(text, end);
    let severity = match diagnostic.severity {
        LspDiagnosticSeverity::Error => DiagnosticSeverity::Error,
        LspDiagnosticSeverity::Warning => DiagnosticSeverity::Warning,
        LspDiagnosticSeverity::Information | LspDiagnosticSeverity::Hint => {
            DiagnosticSeverity::Information
        }
    };
    SourceDiagnostic {
        path: path.to_path_buf(),
        line,
        column,
        end_line,
        end_column,
        severity,
        code: diagnostic.code.clone().unwrap_or_default(),
        message: diagnostic.message.clone(),
    }
}

fn convert_completion_items(
    text: &str,
    context: &CompletionContext,
    items: Vec<LspCompletionItem>,
) -> Vec<CompletionItem> {
    let mut converted = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        if converted.len() >= MAX_COMPLETION_RESULTS {
            break;
        }
        let (start, end) =
            item.text_edit
                .as_ref()
                .map_or((context.prefix_start, context.focus_byte), |edit| {
                    let start = byte_offset_for_lsp_position(text, edit.range.start.clone())
                        .min(text.len());
                    let end =
                        byte_offset_for_lsp_position(text, edit.range.end.clone()).min(text.len());
                    if start <= end {
                        (start, end)
                    } else {
                        (context.prefix_start, context.focus_byte)
                    }
                });
        let insert_text = item.insert_text.trim_end_matches(['\r', '\n']).to_owned();
        if insert_text.is_empty() || !seen.insert((item.label.clone(), start, end)) {
            continue;
        }
        converted.push(CompletionItem {
            label: item.label,
            kind: completion_kind(item.kind),
            detail: item.detail.unwrap_or_default(),
            insert_text,
            replacement_start: start,
            replacement_end: end,
        });
    }
    converted
}

fn completion_kind(kind: Option<u8>) -> CompletionKind {
    match kind {
        Some(1) => CompletionKind::Word,
        Some(2 | 5) => CompletionKind::Member,
        Some(6 | 12 | 21) => CompletionKind::Variable,
        Some(9) => CompletionKind::ModulePath,
        Some(10 | 20) => CompletionKind::Property,
        Some(14 | 24) => CompletionKind::Keyword,
        Some(17 | 19) => CompletionKind::Path,
        Some(3 | 4 | 7 | 8 | 11 | 13 | 15 | 18 | 22 | 23 | 25) => CompletionKind::Symbol,
        _ => CompletionKind::Word,
    }
}

fn location_target<'a>(
    root: &Path,
    locations: &[deveco_lsp::LspLocation],
    text_for: &impl Fn(&Path) -> Option<&'a str>,
) -> Option<DefinitionTarget> {
    for location in locations {
        let canonical = canonical_path(&location.path);
        let Ok(relative) = canonical.strip_prefix(root) else {
            continue;
        };
        let metadata = fs::metadata(&canonical).ok()?;
        if !metadata.is_file() || metadata.len() > deveco_core::workspace::MAX_TEXT_FILE_BYTES {
            continue;
        }
        let owned = text_for(&canonical).map(str::to_owned).or_else(|| {
            fs::read_to_string(&canonical)
                .ok()
                .filter(|text| text.len() as u64 <= deveco_core::workspace::MAX_TEXT_FILE_BYTES)
        });
        let Some(text) = owned else {
            continue;
        };
        let byte_start = byte_offset_for_lsp_position(&text, location.range.start.clone());
        let byte_end = byte_offset_for_lsp_position(&text, location.range.end.clone());
        let identifier = identifier_at(&text, byte_start);
        let (name, byte_start, byte_end) = identifier.unwrap_or_else(|| {
            (
                "符号".to_owned(),
                byte_start.min(text.len()),
                byte_end.max(byte_start).min(text.len()),
            )
        });
        let (line, column) = line_column(&text, byte_start);
        return Some(DefinitionTarget {
            path: relative.to_path_buf(),
            name,
            line,
            column,
            byte_start,
            byte_end,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use deveco_lsp::{LspFileEdit, LspHover, LspLocation, LspRange, LspTextEdit, LspWorkspaceEdit};

    use super::*;

    static TEST_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    const MOCK_SERVER: &str = include_str!("../../tests/fixtures/mock_lsp.py");

    #[test]
    fn converts_utf16_lsp_positions_to_utf8_byte_offsets() {
        let text = "a😀b\nsecond";
        assert_eq!(lsp_position_for_byte(text, "a😀".len()), (0, 3));
        assert_eq!(
            byte_offset_for_lsp_position(
                text,
                LspPosition {
                    line: 0,
                    character: 3
                }
            ),
            "a😀".len()
        );
        assert_eq!(
            byte_offset_for_lsp_position(
                text,
                LspPosition {
                    line: 1,
                    character: 0
                }
            ),
            text.find("sec").expect("second line")
        );
        assert_eq!(
            byte_offset_for_lsp_position(
                text,
                LspPosition {
                    line: 1,
                    character: 3
                }
            ),
            text.find("sec").expect("second line") + 3
        );
    }

    #[test]
    fn converts_lsp_completion_edits_to_byte_ranges_and_deduplicates() {
        let text = "pri\n";
        let context = CompletionContext {
            path: PathBuf::from("/tmp/main.ts"),
            version: 1,
            focus_byte: 3,
            prefix_start: 0,
        };
        let items = vec![LspCompletionItem {
            label: "print".to_owned(),
            kind: Some(3),
            detail: Some("(value)".to_owned()),
            insert_text: "print(value)".to_owned(),
            text_edit: Some(deveco_lsp::LspTextEdit {
                range: LspRange {
                    start: LspPosition {
                        line: 0,
                        character: 0,
                    },
                    end: LspPosition {
                        line: 0,
                        character: 3,
                    },
                },
                new_text: "print(value)".to_owned(),
            }),
        }];
        let converted = convert_completion_items(text, &context, items);
        assert_eq!(converted.len(), 1);
        assert_eq!(converted[0].kind, CompletionKind::Symbol);
        assert_eq!(converted[0].replacement_start, 0);
        assert_eq!(converted[0].replacement_end, 3);
        assert_eq!(converted[0].insert_text, "print(value)");
    }

    #[test]
    fn converts_lsp_diagnostics_to_character_columns() {
        let text = "😀 error\n";
        let diagnostic = LspDiagnostic {
            range: LspRange {
                start: LspPosition {
                    line: 0,
                    character: 3,
                },
                end: LspPosition {
                    line: 0,
                    character: 8,
                },
            },
            severity: LspDiagnosticSeverity::Error,
            code: Some("E1".to_owned()),
            source: None,
            message: "bad".to_owned(),
        };
        let converted = convert_diagnostic(Path::new("/tmp/workspace/main.ts"), text, &diagnostic);
        assert_eq!(converted.line, 1);
        assert_eq!(converted.column, 3);
        assert_eq!(converted.end_column, 8);
        assert_eq!(converted.severity, DiagnosticSeverity::Error);
        assert_eq!(converted.code, "E1");
    }

    #[test]
    fn code_action_ranges_use_the_current_line_or_explicit_selection() {
        let text = "first\r\nsecond value\r\nthird";
        let second_line = text.find("second").expect("second line");
        assert_eq!(
            code_action_range(text, second_line + 3, second_line + 3),
            LspRange {
                start: LspPosition {
                    line: 1,
                    character: 0,
                },
                end: LspPosition {
                    line: 1,
                    character: 12,
                },
            }
        );
        assert_eq!(
            code_action_range(text, second_line + 7, second_line),
            LspRange {
                start: LspPosition {
                    line: 1,
                    character: 0,
                },
                end: LspPosition {
                    line: 1,
                    character: 7,
                },
            }
        );
    }

    #[test]
    fn hover_ranges_convert_utf16_positions_and_reject_invalid_bounds() {
        let text = "a😀b\nvalue\n";
        assert_eq!(
            hover_range_bytes(
                text,
                &LspRange {
                    start: LspPosition {
                        line: 0,
                        character: 1,
                    },
                    end: LspPosition {
                        line: 0,
                        character: 3,
                    },
                }
            ),
            Some((1, 5))
        );
        assert_eq!(
            hover_range_bytes(
                text,
                &LspRange {
                    start: LspPosition {
                        line: 0,
                        character: 2,
                    },
                    end: LspPosition {
                        line: 0,
                        character: 3,
                    },
                }
            ),
            None
        );
        assert_eq!(
            hover_range_bytes(
                text,
                &LspRange {
                    start: LspPosition {
                        line: 1,
                        character: 4,
                    },
                    end: LspPosition {
                        line: 1,
                        character: 1,
                    },
                }
            ),
            None
        );
    }

    #[test]
    fn converts_references_with_utf16_positions_deduplicates_sorts_and_filters_outside_files() {
        let root = unique_test_root("references");
        fs::create_dir_all(&root).expect("create workspace");
        let root = fs::canonicalize(&root).expect("canonical workspace");
        let source = root.join("a.ts");
        let other = root.join("b.ts");
        fs::write(&source, "const 😀foo = foo;\n").expect("write source");
        fs::write(&other, "export const foo = 1;\n").expect("write other");
        let outside = unique_test_root("outside-reference");
        fs::create_dir_all(&outside).expect("create outside directory");
        let outside = fs::canonicalize(&outside).expect("canonical outside");
        let outside_file = outside.join("outside.ts");
        fs::write(&outside_file, "const foo = 1;\n").expect("write outside file");
        let documents = BTreeMap::from([
            (source.clone(), "const 😀foo = foo;\n".to_owned()),
            (other.clone(), "export const foo = 1;\n".to_owned()),
        ]);
        let locations = vec![
            reference_location(&other, 0, 13, 0, 16),
            reference_location(&outside_file, 0, 6, 0, 9),
            reference_location(&source, 0, 8, 0, 11),
            reference_location(&source, 0, 8, 0, 11),
        ];

        let references = convert_references(&root, &locations, &|path| {
            documents.get(path).map(String::as_str)
        });

        assert_eq!(references.len(), 2);
        assert_eq!(references[0].path, Path::new("a.ts"));
        assert_eq!(references[0].line, 1);
        assert_eq!(references[0].column, 8);
        assert_eq!((references[0].byte_start, references[0].byte_end), (10, 13));
        assert_eq!(references[1].path, Path::new("b.ts"));
        assert_eq!(references[1].column, 14);
        assert_eq!((references[1].byte_start, references[1].byte_end), (13, 16));
    }

    #[test]
    fn workspace_edits_convert_utf16_ranges_and_keep_non_overlapping_edits_in_order() {
        let root = unique_test_root("workspace-edit");
        fs::create_dir_all(&root).expect("create workspace");
        let root = fs::canonicalize(&root).expect("canonical workspace");
        let source = root.join("main.ts");
        let other = root.join("other.ts");
        let source_text = "const 😀foo = foo;\n";
        let other_text = "export const foo = 1;\n";
        fs::write(&source, source_text).expect("write source");
        fs::write(&other, other_text).expect("write other");
        let documents = BTreeMap::from([
            (source.clone(), source_text.to_owned()),
            (other.clone(), other_text.to_owned()),
        ]);
        let mut workspace = LspWorkspace::new();
        workspace.root = Some(root.clone());
        workspace.documents.insert(
            source.clone(),
            DocumentState {
                server_index: 0,
                version: 7,
                fingerprint: text_fingerprint(source_text),
            },
        );
        let edit = LspWorkspaceEdit {
            files: vec![
                LspFileEdit {
                    path: other.clone(),
                    version: None,
                    edits: vec![text_edit(0, 13, 0, 16, "renamed")],
                },
                LspFileEdit {
                    path: source.clone(),
                    version: Some(7),
                    edits: vec![
                        text_edit(0, 8, 0, 11, "renamed"),
                        text_edit(0, 14, 0, 17, "renamed"),
                    ],
                },
            ],
        };

        let converted = workspace
            .convert_workspace_edit(edit, &|path| documents.get(path).map(String::as_str))
            .expect("convert workspace edit");

        assert_eq!(converted.len(), 2);
        assert_eq!(converted[0].path, Path::new("main.ts"));
        assert!(converted[0].matches_text(source_text));
        assert!(!converted[0].matches_text("changed source"));
        assert_eq!(
            converted[0].edits,
            vec![
                LspDocumentEdit {
                    byte_start: 10,
                    byte_end: 13,
                    new_text: "renamed".to_owned(),
                },
                LspDocumentEdit {
                    byte_start: 16,
                    byte_end: 19,
                    new_text: "renamed".to_owned(),
                },
            ]
        );
        assert_eq!(converted[1].path, Path::new("other.ts"));
        assert_eq!(
            converted[1].edits,
            vec![LspDocumentEdit {
                byte_start: 13,
                byte_end: 16,
                new_text: "renamed".to_owned(),
            }]
        );
    }

    #[test]
    fn workspace_edits_reject_stale_overlapping_outside_and_invalid_ranges() {
        let root = unique_test_root("workspace-edit-reject");
        fs::create_dir_all(&root).expect("create workspace");
        let root = fs::canonicalize(&root).expect("canonical workspace");
        let source = root.join("main.ts");
        let source_text = "const 😀foo = foo;\n";
        fs::write(&source, source_text).expect("write source");
        let outside = unique_test_root("workspace-edit-outside");
        fs::create_dir_all(&outside).expect("create outside directory");
        let outside = fs::canonicalize(&outside).expect("canonical outside");
        let outside_file = outside.join("outside.ts");
        fs::write(&outside_file, "const foo = 1;\n").expect("write outside file");
        let documents = BTreeMap::from([(source.clone(), source_text.to_owned())]);
        let mut workspace = LspWorkspace::new();
        workspace.root = Some(root);
        workspace.documents.insert(
            source.clone(),
            DocumentState {
                server_index: 0,
                version: 7,
                fingerprint: text_fingerprint(source_text),
            },
        );
        let text_for = |path: &Path| documents.get(path).map(String::as_str);
        let edit =
            |path: PathBuf, version: Option<i64>, edits: Vec<LspTextEdit>| LspWorkspaceEdit {
                files: vec![LspFileEdit {
                    path,
                    version,
                    edits,
                }],
            };

        let stale = workspace
            .convert_workspace_edit(
                edit(
                    source.clone(),
                    Some(6),
                    vec![text_edit(0, 8, 0, 11, "renamed")],
                ),
                &text_for,
            )
            .expect_err("stale version");
        assert!(stale.contains("过期"));
        let outside_error = workspace
            .convert_workspace_edit(
                edit(outside_file, None, vec![text_edit(0, 6, 0, 9, "renamed")]),
                &text_for,
            )
            .expect_err("outside workspace");
        assert!(outside_error.contains("工作区外"));
        let overlap = workspace
            .convert_workspace_edit(
                edit(
                    source.clone(),
                    Some(7),
                    vec![
                        text_edit(0, 8, 0, 11, "renamed"),
                        text_edit(0, 8, 0, 9, "renamed"),
                    ],
                ),
                &text_for,
            )
            .expect_err("overlapping edits");
        assert!(overlap.contains("重叠"));
        let beyond_eof = workspace
            .convert_workspace_edit(
                edit(
                    source.clone(),
                    Some(7),
                    vec![text_edit(0, 8, 0, 999, "renamed")],
                ),
                &text_for,
            )
            .expect_err("out of bounds");
        assert!(beyond_eof.contains("越界"));
        let split_surrogate = workspace
            .convert_workspace_edit(
                edit(source, Some(7), vec![text_edit(0, 7, 0, 8, "renamed")]),
                &text_for,
            )
            .expect_err("split surrogate pair");
        assert!(split_surrogate.contains("越界"));
    }

    #[test]
    fn workspace_edit_conversion_filters_noop_edits() {
        let root = unique_test_root("workspace-edit-noop");
        fs::create_dir_all(&root).expect("create workspace");
        let root = fs::canonicalize(&root).expect("canonical workspace");
        let source = root.join("main.ts");
        let source_text = "const foo = 1;\n";
        fs::write(&source, source_text).expect("write source");
        let documents = BTreeMap::from([(source.clone(), source_text.to_owned())]);
        let mut workspace = LspWorkspace::new();
        workspace.root = Some(root);
        workspace.documents.insert(
            source.clone(),
            DocumentState {
                server_index: 0,
                version: 1,
                fingerprint: text_fingerprint(source_text),
            },
        );
        let edit = LspWorkspaceEdit {
            files: vec![LspFileEdit {
                path: source,
                version: Some(1),
                edits: vec![text_edit(0, 6, 0, 9, "foo")],
            }],
        };
        let converted = workspace
            .convert_workspace_edit(edit, &|path| documents.get(path).map(String::as_str))
            .expect("convert no-op edit");
        assert!(converted.is_empty());
    }

    #[test]
    fn formatting_edits_validate_ranges_and_filter_noop_edits() {
        let text = "const 😀foo = foo;\n";
        let converted = convert_text_edits(text, vec![text_edit(0, 8, 0, 11, "bar")])
            .expect("convert formatting edit");
        assert_eq!(
            converted,
            vec![LspDocumentEdit {
                byte_start: 10,
                byte_end: 13,
                new_text: "bar".to_owned(),
            }]
        );

        let filtered = convert_text_edits(text, vec![text_edit(0, 8, 0, 11, "foo")])
            .expect("filter no-op formatting edit");
        assert!(filtered.is_empty());

        let overlap = convert_text_edits(
            "abcdef\n",
            vec![text_edit(0, 0, 0, 3, "x"), text_edit(0, 2, 0, 4, "y")],
        )
        .expect_err("overlapping formatting edits");
        assert!(overlap.contains("重叠"));

        let out_of_bounds = convert_text_edits("abc\n", vec![text_edit(0, 0, 0, 99, "x")])
            .expect_err("out-of-bounds formatting edit");
        assert!(out_of_bounds.contains("越界"));

        let split_surrogate = convert_text_edits(text, vec![text_edit(0, 6, 0, 7, "x")])
            .expect_err("split surrogate pair");
        assert!(split_surrogate.contains("越界"));
    }

    #[test]
    fn hover_text_is_decoded_from_lsp_shape() {
        let hover = LspHover {
            contents: "const x: number".to_owned(),
            range: None,
        };
        assert!(hover.contents.contains("number"));
    }

    #[test]
    fn status_distinguishes_standby_partial_and_terminal_failures() {
        let mut workspace = LspWorkspace::new();
        assert_eq!(workspace.status(), LspStatus::Disabled);
        workspace.config.source = Some(PathBuf::from(".deveco/lsp.json"));
        assert_eq!(workspace.status(), LspStatus::Failed);

        let spec = || LspServerSpec {
            name: "Mock".to_owned(),
            command: "mock".to_owned(),
            args: Vec::new(),
            env: BTreeMap::new(),
            extensions: BTreeMap::from([(".ts".to_owned(), "typescript".to_owned())]),
            initialization_options: None,
        };
        let slot = |phase| ServerSlot {
            spec: spec(),
            runtime: None,
            phase,
        };
        workspace.servers = vec![slot(ServerPhase::Idle)];
        assert_eq!(workspace.status(), LspStatus::Standby);
        workspace.servers = vec![slot(ServerPhase::Starting)];
        assert_eq!(workspace.status(), LspStatus::Starting);
        workspace.servers = vec![
            slot(ServerPhase::Ready),
            slot(ServerPhase::Failed("crashed".to_owned())),
        ];
        assert_eq!(workspace.status(), LspStatus::Degraded);
        workspace.servers = vec![
            slot(ServerPhase::Failed("crashed".to_owned())),
            slot(ServerPhase::Idle),
        ];
        assert_eq!(workspace.status(), LspStatus::Degraded);
        workspace.servers = vec![slot(ServerPhase::Failed("crashed".to_owned()))];
        assert_eq!(workspace.status(), LspStatus::Failed);
    }

    #[test]
    fn location_target_rejects_files_outside_the_workspace() {
        let root = unique_test_root("escape");
        fs::create_dir_all(&root).expect("create workspace");
        let root = fs::canonicalize(&root).expect("canonical workspace");
        let outside = unique_test_root("outside");
        fs::create_dir_all(&outside).expect("create outside directory");
        let outside = fs::canonicalize(&outside).expect("canonical outside directory");
        let outside_file = outside.join("outside.ts");
        fs::write(&outside_file, "export const outside = 1;\n").expect("write outside file");
        let locations = vec![LspLocation {
            path: outside_file,
            range: LspRange {
                start: LspPosition {
                    line: 0,
                    character: 13,
                },
                end: LspPosition {
                    line: 0,
                    character: 20,
                },
            },
        }];
        assert!(location_target(&root, &locations, &|_| None).is_none());
    }

    #[test]
    fn real_language_server_drives_diagnostics_completion_definition_and_document_changes() {
        if !Command::new("python3")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
        {
            return;
        }
        let root = unique_test_root("session");
        fs::create_dir_all(root.join(".deveco")).expect("create config directory");
        let root = fs::canonicalize(&root).expect("canonical workspace");
        let server = root.join("mock_lsp.py");
        let source = root.join("main.ts");
        let other = root.join("other.ts");
        fs::write(&server, MOCK_SERVER).expect("write mock server");
        fs::write(&source, "pri\n").expect("write source");
        fs::write(&other, "export const target = 1;\n").expect("write target");
        let config = serde_json::json!({
            "servers": [{
                "name": "Mock LSP",
                "command": "python3",
                "args": [
                    server.display().to_string(),
                    source.display().to_string(),
                    other.display().to_string(),
                ],
                "extensions": { ".ts": "typescript" }
            }]
        });
        fs::write(root.join(".deveco/lsp.json"), config.to_string()).expect("write config");

        let notify: Notify = Arc::new(|| {});
        let mut workspace = LspWorkspace::new();
        workspace.load_workspace(&root);
        let mut documents = BTreeMap::from([(source.clone(), "pri\n".to_owned())]);
        workspace.sync_open_documents(
            &documents
                .iter()
                .map(|(path, text)| (path.clone(), text.clone()))
                .collect::<Vec<_>>(),
            &notify,
        );

        wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| matches!(event, LspUiEvent::DiagnosticsChanged),
            "diagnostics",
        );
        assert_eq!(workspace.status(), LspStatus::Ready);
        let diagnostics = workspace.diagnostics_for_path(Path::new("main.ts"));
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].path, Path::new("main.ts"));
        assert_eq!(diagnostics[0].message, "mock diagnostic");

        let completion_request = workspace
            .request_completion(Path::new("main.ts"), "pri\n", 3, 0, &notify)
            .expect("completion request");
        let completion_events = wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| {
                matches!(
                    event,
                    LspUiEvent::Completion { request_id, .. }
                        if *request_id == completion_request
                )
            },
            "completion",
        );
        let completion = completion_events
            .into_iter()
            .find_map(|event| match event {
                LspUiEvent::Completion { path, items, .. } => Some((path, items)),
                _ => None,
            })
            .expect("completion event");
        assert_eq!(completion.0, Path::new("main.ts"));
        assert_eq!(completion.1.len(), 1);
        assert_eq!(completion.1[0].label, "print");
        assert_eq!(completion.1[0].insert_text, "print(value)");
        assert_eq!(
            (
                completion.1[0].replacement_start,
                completion.1[0].replacement_end
            ),
            (0, 3)
        );

        let definition_request = workspace
            .request_definition(Path::new("main.ts"), "pri\n", 2, &notify)
            .expect("definition request");
        let definition_events = wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| {
                matches!(
                    event,
                    LspUiEvent::Definition { request_id, .. }
                        if *request_id == definition_request
                )
            },
            "definition",
        );
        let target = definition_events
            .into_iter()
            .find_map(|event| match event {
                LspUiEvent::Definition { target, .. } => target,
                _ => None,
            })
            .expect("definition target");
        assert_eq!(target.path, Path::new("other.ts"));
        assert_eq!(target.name, "target");
        assert_eq!((target.line, target.column), (1, 14));

        let hover_request = workspace
            .request_hover(Path::new("main.ts"), "pri\n", 2, &notify)
            .expect("hover request");
        let hover_events = wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| {
                matches!(
                    event,
                    LspUiEvent::Hover { request_id, .. } if *request_id == hover_request
                )
            },
            "hover",
        );
        let hover = hover_events
            .into_iter()
            .find_map(|event| match event {
                LspUiEvent::Hover {
                    contents, range, ..
                } => Some((contents, range)),
                _ => None,
            })
            .expect("hover event");
        assert!(hover.0.contains("const value: number"));
        assert_eq!(hover.1, Some((0, 3)));

        let signature_request = workspace
            .request_signature_help(
                Path::new("main.ts"),
                "pri\n",
                2,
                Some(LspSignatureTrigger::Invoked),
                &notify,
            )
            .expect("signature help request");
        let signature_events = wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| {
                matches!(
                    event,
                    LspUiEvent::SignatureHelp { request_id, .. }
                        if *request_id == signature_request
                )
            },
            "signature help",
        );
        let signature = signature_events
            .into_iter()
            .find_map(|event| match event {
                LspUiEvent::SignatureHelp {
                    source_path,
                    focus_byte,
                    help,
                    ..
                } => Some((source_path, focus_byte, help)),
                _ => None,
            })
            .expect("signature help event");
        assert_eq!(signature.0, Path::new("main.ts"));
        assert_eq!(signature.1, 2);
        let signature = signature.2.expect("signature help payload");
        assert_eq!(signature.signatures.len(), 2);
        assert_eq!(
            signature.signatures[0].label,
            "print(value: string, count?: number): void"
        );
        assert_eq!(
            signature.signatures[1].label,
            "print(values: string[]): void"
        );
        assert_eq!(signature.active_parameter, Some(0));
        assert_eq!(signature.signatures[0].parameters[0].label, "value: string");

        let signature_request = workspace
            .request_signature_help(
                Path::new("main.ts"),
                "pri\n",
                2,
                Some(LspSignatureTrigger::TriggerCharacter(',')),
                &notify,
            )
            .expect("signature help trigger request");
        let signature_events = wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| {
                matches!(
                    event,
                    LspUiEvent::SignatureHelp { request_id, .. }
                        if *request_id == signature_request
                )
            },
            "signature help trigger",
        );
        assert!(signature_events.iter().any(|event| matches!(
            event,
            LspUiEvent::SignatureHelp {
                help: Some(help),
                ..
            } if help.active_parameter == Some(1)
        )));

        let formatting_request = workspace
            .request_formatting(Path::new("main.ts"), "pri\n", 2, false, &notify)
            .expect("formatting request");
        let formatting_events = wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| {
                matches!(
                    event,
                    LspUiEvent::Formatting { request_id, .. }
                        if *request_id == formatting_request
                )
            },
            "formatting",
        );
        let formatting = formatting_events
            .into_iter()
            .find_map(|event| match event {
                LspUiEvent::Formatting {
                    source_path, edits, ..
                } => Some((source_path, edits)),
                _ => None,
            })
            .expect("formatting event");
        assert_eq!(formatting.0, Path::new("main.ts"));
        assert_eq!(
            formatting.1,
            vec![LspDocumentEdit {
                byte_start: 0,
                byte_end: 4,
                new_text: "print\n".to_owned(),
            }]
        );

        let code_action_request = workspace
            .request_code_actions(Path::new("main.ts"), "pri\n", 2, 2, &notify)
            .expect("code action request");
        let code_action_events = wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| {
                matches!(
                    event,
                    LspUiEvent::CodeActions { request_id, .. }
                        if *request_id == code_action_request
                )
            },
            "code actions",
        );
        let actions = code_action_events
            .into_iter()
            .find_map(|event| match event {
                LspUiEvent::CodeActions { actions, .. } => Some(actions),
                _ => None,
            })
            .expect("code actions event");
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].title, "Fix mock diagnostic");
        assert_eq!(actions[0].kind.as_deref(), Some("quickfix"));
        assert!(actions[0].preferred);
        assert_eq!(actions[0].files.len(), 1);
        assert_eq!(actions[0].files[0].path, Path::new("main.ts"));
        assert_eq!(
            actions[0].files[0].edits,
            vec![LspDocumentEdit {
                byte_start: 0,
                byte_end: 3,
                new_text: "print".to_owned(),
            }]
        );

        let references_request = workspace
            .request_references(Path::new("main.ts"), "pri\n", 2, &notify)
            .expect("references request");
        let reference_events = wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| {
                matches!(
                    event,
                    LspUiEvent::References { request_id, .. }
                        if *request_id == references_request
                )
            },
            "references",
        );
        let references = reference_events
            .into_iter()
            .find_map(|event| match event {
                LspUiEvent::References { references, .. } => Some(references),
                _ => None,
            })
            .expect("references event");
        assert_eq!(references.len(), 2);
        assert_eq!(references[0].path, Path::new("main.ts"));
        assert_eq!((references[0].line, references[0].column), (1, 1));
        assert_eq!((references[0].byte_start, references[0].byte_end), (0, 3));
        assert_eq!(references[1].path, Path::new("other.ts"));
        assert_eq!((references[1].line, references[1].column), (1, 14));
        assert_eq!((references[1].byte_start, references[1].byte_end), (13, 19));

        let rename_request = workspace
            .request_rename(Path::new("main.ts"), "pri\n", 2, "done", &notify)
            .expect("rename request");
        let rename_events = wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| {
                matches!(
                    event,
                    LspUiEvent::Rename { request_id, .. } if *request_id == rename_request
                )
            },
            "rename",
        );
        let rename_files = rename_events
            .into_iter()
            .find_map(|event| match event {
                LspUiEvent::Rename { files, .. } => Some(files),
                _ => None,
            })
            .expect("rename event");
        assert_eq!(rename_files.len(), 2);
        assert_eq!(rename_files[0].path, Path::new("main.ts"));
        assert_eq!(
            rename_files[0].edits,
            vec![LspDocumentEdit {
                byte_start: 0,
                byte_end: 3,
                new_text: "done".to_owned(),
            }]
        );
        assert_eq!(rename_files[1].path, Path::new("other.ts"));
        assert_eq!(
            rename_files[1].edits,
            vec![LspDocumentEdit {
                byte_start: 13,
                byte_end: 19,
                new_text: "done".to_owned(),
            }]
        );

        let changed = "print\n";
        documents.insert(source.clone(), changed.to_owned());
        workspace.sync_document(Path::new("main.ts"), changed, &notify);
        wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| matches!(event, LspUiEvent::DiagnosticsChanged),
            "cleared diagnostics",
        );
        assert!(
            workspace
                .diagnostics_for_path(Path::new("main.ts"))
                .is_empty()
        );
        workspace.shutdown();
    }

    #[test]
    fn unsupported_workspace_file_operations_surface_as_rename_failures() {
        if !Command::new("python3")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
        {
            return;
        }
        let root = unique_test_root("rename-unsupported");
        fs::create_dir_all(root.join(".deveco")).expect("create config directory");
        let root = fs::canonicalize(&root).expect("canonical workspace");
        let server = root.join("mock_lsp.py");
        let source = root.join("main.ts");
        let other = root.join("other.ts");
        fs::write(&server, MOCK_SERVER).expect("write mock server");
        fs::write(&source, "foo\n").expect("write source");
        fs::write(&other, "export const foo = 1;\n").expect("write other");
        let config = serde_json::json!({
            "servers": [{
                "name": "Unsupported Rename LSP",
                "command": "python3",
                "args": [
                    server.display().to_string(),
                    source.display().to_string(),
                    other.display().to_string(),
                ],
                "env": { "MOCK_RENAME_MODE": "unsupported" },
                "extensions": { ".ts": "typescript" }
            }]
        });
        fs::write(root.join(".deveco/lsp.json"), config.to_string()).expect("write config");

        let notify: Notify = Arc::new(|| {});
        let mut workspace = LspWorkspace::new();
        workspace.load_workspace(&root);
        let documents = BTreeMap::from([(source.clone(), "foo\n".to_owned())]);
        workspace.sync_document(Path::new("main.ts"), "foo\n", &notify);
        wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| matches!(event, LspUiEvent::DiagnosticsChanged),
            "initial diagnostics",
        );

        let request_id = workspace
            .request_rename(Path::new("main.ts"), "foo\n", 1, "bar", &notify)
            .expect("rename request");
        let events = wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| {
                matches!(
                    event,
                    LspUiEvent::RenameFailed { request_id: id, .. } if *id == request_id
                )
            },
            "unsupported rename failure",
        );
        let message = events
            .into_iter()
            .find_map(|event| match event {
                LspUiEvent::RenameFailed { message, .. } => Some(message),
                _ => None,
            })
            .expect("rename failure message");
        assert!(message.contains("暂不接受"));
        workspace.shutdown();
    }

    #[test]
    fn a_crashed_language_server_restarts_on_the_next_document_change() {
        if !Command::new("python3")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
        {
            return;
        }
        let root = unique_test_root("restart");
        fs::create_dir_all(root.join(".deveco")).expect("create config directory");
        let root = fs::canonicalize(&root).expect("canonical workspace");
        let server = root.join("mock_lsp.py");
        let source = root.join("main.ts");
        let other = root.join("other.ts");
        fs::write(&server, MOCK_SERVER).expect("write mock server");
        fs::write(&source, "pri\n").expect("write source");
        fs::write(&other, "export const target = 1;\n").expect("write target");
        let config = serde_json::json!({
            "servers": [{
                "name": "Crashing LSP",
                "command": "python3",
                "args": [
                    server.display().to_string(),
                    source.display().to_string(),
                    other.display().to_string(),
                ],
                "env": { "MOCK_CRASH_ON_CHANGE": "1" },
                "extensions": { ".ts": "typescript" }
            }]
        });
        fs::write(root.join(".deveco/lsp.json"), config.to_string()).expect("write config");

        let notify: Notify = Arc::new(|| {});
        let mut workspace = LspWorkspace::new();
        workspace.load_workspace(&root);
        let mut documents = BTreeMap::from([(source.clone(), "pri\n".to_owned())]);
        workspace.sync_document(Path::new("main.ts"), "pri\n", &notify);
        wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| matches!(event, LspUiEvent::DiagnosticsChanged),
            "initial diagnostics",
        );
        assert_eq!(workspace.status(), LspStatus::Ready);

        let edited = "print\n";
        documents.insert(source.clone(), edited.to_owned());
        workspace.sync_document(Path::new("main.ts"), edited, &notify);
        wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| matches!(event, LspUiEvent::StatusChanged),
            "server failure",
        );
        assert_eq!(workspace.status(), LspStatus::Failed);
        assert!(
            workspace
                .diagnostics_for_path(Path::new("main.ts"))
                .is_empty()
        );

        let edited_again = "print(1)\n";
        documents.insert(source.clone(), edited_again.to_owned());
        workspace.sync_document(Path::new("main.ts"), edited_again, &notify);
        wait_for_ui_event(
            &mut workspace,
            &documents,
            |event| matches!(event, LspUiEvent::DiagnosticsChanged),
            "restarted server diagnostics",
        );
        assert_eq!(workspace.status(), LspStatus::Ready);
        assert_eq!(
            workspace.diagnostics_for_path(Path::new("main.ts")).len(),
            1
        );
        workspace.shutdown();
    }

    fn unique_test_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "deveco-rune-app-lsp-{label}-{}-{}",
            std::process::id(),
            TEST_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn text_edit(
        start_line: u32,
        start_character: u32,
        end_line: u32,
        end_character: u32,
        new_text: &str,
    ) -> LspTextEdit {
        LspTextEdit {
            range: LspRange {
                start: LspPosition {
                    line: start_line,
                    character: start_character,
                },
                end: LspPosition {
                    line: end_line,
                    character: end_character,
                },
            },
            new_text: new_text.to_owned(),
        }
    }

    fn reference_location(
        path: &Path,
        start_line: u32,
        start_character: u32,
        end_line: u32,
        end_character: u32,
    ) -> LspLocation {
        LspLocation {
            path: path.to_path_buf(),
            range: LspRange {
                start: LspPosition {
                    line: start_line,
                    character: start_character,
                },
                end: LspPosition {
                    line: end_line,
                    character: end_character,
                },
            },
        }
    }

    fn wait_for_ui_event(
        workspace: &mut LspWorkspace,
        documents: &BTreeMap<PathBuf, String>,
        mut matches: impl FnMut(&LspUiEvent) -> bool,
        label: &str,
    ) -> Vec<LspUiEvent> {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let events = workspace.poll(|path| documents.get(path).map(String::as_str));
            if events.iter().any(&mut matches) {
                return events;
            }
            if Instant::now() >= deadline {
                panic!("timed out waiting for {label}");
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}
