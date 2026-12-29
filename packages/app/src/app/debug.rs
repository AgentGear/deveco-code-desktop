use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use deveco_debug::{
    Breakpoint, DebugCommand, DebugConfiguration, DebugEvent, DebugRuntime, DebugState, Scope,
    SourceBreakpoint, StackFrame, Variable, discover_configurations,
};
use rune::{Color, El, Key, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, TextInput};
use serde::{Deserialize, Serialize};

use super::{
    App, WorkspaceMode, amber, blue_soft, byte_offset_for_line_column, green, line, mono, own,
    panel, red, text_hi, text_low, text_mid, theme, ui,
};

const MAX_CONSOLE_ENTRIES: usize = 800;
const MAX_VISIBLE_BREAKPOINTS: usize = 120;
const MAX_RENDERED_VARIABLES: usize = 240;
const MAX_VARIABLE_DEPTH: usize = 6;
const MAX_WATCHES: usize = 64;
const MAX_WATCH_EXPRESSION_BYTES: usize = 512;

static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DebugStatus {
    Idle,
    Starting,
    Running,
    Stopped,
    Terminated,
    Failed(String),
}

#[derive(Clone, Debug)]
struct ConsoleEntry {
    category: String,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum WatchResult {
    Unavailable,
    Pending,
    Value {
        text: String,
        value_type: Option<String>,
    },
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WatchEntry {
    expression: String,
    request_id: Option<u64>,
    result: WatchResult,
}

impl WatchEntry {
    fn new(expression: String) -> Self {
        Self {
            expression,
            request_id: None,
            result: WatchResult::Unavailable,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_response(
        &mut self,
        request_id: u64,
        frame_id: Option<u64>,
        selected_frame: Option<u64>,
        result: String,
        value_type: Option<String>,
        error: Option<String>,
    ) -> bool {
        if self.request_id != Some(request_id) || frame_id != selected_frame {
            return false;
        }
        self.result = match error {
            Some(error) => WatchResult::Error(error),
            None => WatchResult::Value {
                text: result,
                value_type: value_type.filter(|value_type| !value_type.trim().is_empty()),
            },
        };
        true
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct StoredDebugState {
    #[serde(default)]
    selected: BTreeMap<String, String>,
    #[serde(default)]
    breakpoints: BTreeMap<String, BTreeMap<String, Vec<u64>>>,
    #[serde(default)]
    watches: BTreeMap<String, Vec<String>>,
}

pub(super) struct DebugUi {
    runtime: Option<DebugRuntime>,
    status: DebugStatus,
    stop_reason: Option<String>,
    configurations: Vec<DebugConfiguration>,
    configuration_source: Option<PathBuf>,
    configuration_warning: Option<String>,
    selected_configuration: usize,
    root: Option<PathBuf>,
    breakpoints: BTreeMap<PathBuf, BTreeSet<u64>>,
    verified: BTreeMap<PathBuf, Vec<Breakpoint>>,
    active_thread: Option<u64>,
    frames: Vec<StackFrame>,
    selected_frame: Option<u64>,
    scopes: Vec<Scope>,
    variables: HashMap<u64, Vec<Variable>>,
    expanded_variables: HashSet<u64>,
    output: VecDeque<ConsoleEntry>,
    console_input: TextEdit,
    watches: Vec<WatchEntry>,
    watch_input: TextEdit,
    next_watch_request_id: u64,
    last_error: Option<String>,
    store_path: Option<PathBuf>,
    store: StoredDebugState,
    storage_warning: Option<String>,
    breakpoints_synced: bool,
}

impl DebugUi {
    pub(super) fn new() -> Self {
        let (store_path, store, storage_warning) = load_store();
        Self {
            runtime: None,
            status: DebugStatus::Idle,
            stop_reason: None,
            configurations: Vec::new(),
            configuration_source: None,
            configuration_warning: None,
            selected_configuration: 0,
            root: None,
            breakpoints: BTreeMap::new(),
            verified: BTreeMap::new(),
            active_thread: None,
            frames: Vec::new(),
            selected_frame: None,
            scopes: Vec::new(),
            variables: HashMap::new(),
            expanded_variables: HashSet::new(),
            output: VecDeque::new(),
            console_input: TextEdit::new(""),
            watches: Vec::new(),
            watch_input: TextEdit::new(""),
            next_watch_request_id: 0,
            last_error: None,
            store_path,
            store,
            storage_warning,
            breakpoints_synced: false,
        }
    }

    pub(super) fn load_workspace(&mut self, root: &Path) {
        self.stop();
        self.root = Some(root.to_path_buf());
        self.status = DebugStatus::Idle;
        self.stop_reason = None;
        self.output.clear();
        self.last_error = None;
        self.console_input.replace_text("");
        self.watch_input.replace_text("");
        self.clear_stopped_state();
        self.refresh_configurations(root);
        self.breakpoints.clear();
        self.verified.clear();
        let root_key = root.to_string_lossy().into_owned();
        if let Some(stored) = self.store.breakpoints.get(&root_key) {
            for (relative, lines) in stored {
                let path = root.join(relative);
                let set = self.breakpoints.entry(path).or_default();
                set.extend(lines.iter().copied().filter(|line| *line > 0));
            }
        }
        self.breakpoints.retain(|_, lines| !lines.is_empty());
        self.watches = self
            .store
            .watches
            .get(&root_key)
            .map(|watches| normalize_watch_expressions(watches))
            .unwrap_or_default()
            .into_iter()
            .map(WatchEntry::new)
            .collect();
        self.reset_watch_results();
    }

    fn refresh_configurations(&mut self, root: &Path) {
        let previous = self
            .configurations
            .get(self.selected_configuration)
            .map(|configuration| configuration.name.clone());
        let discovered = discover_configurations(root);
        self.configurations = discovered.configurations;
        self.configuration_source = discovered.source;
        let root_key = root.to_string_lossy().into_owned();
        let preferred = previous.or_else(|| self.store.selected.get(&root_key).cloned());
        self.selected_configuration = preferred
            .and_then(|name| {
                self.configurations
                    .iter()
                    .position(|configuration| configuration.name == name)
            })
            .unwrap_or(0)
            .min(self.configurations.len().saturating_sub(1));
        self.configuration_warning = if discovered.warnings.is_empty() {
            None
        } else {
            Some(discovered.warnings.join("\n"))
        };
    }

    pub(super) fn refresh_workspace_configs(&mut self, root: &Path) {
        self.refresh_configurations(root);
    }

    pub(super) fn is_active(&self) -> bool {
        matches!(
            self.status,
            DebugStatus::Starting | DebugStatus::Running | DebugStatus::Stopped
        )
    }

    pub(super) fn selected_configuration(&self) -> Option<&DebugConfiguration> {
        self.configurations.get(
            self.selected_configuration
                .min(self.configurations.len().saturating_sub(1)),
        )
    }

    pub(super) fn configurations(&self) -> &[DebugConfiguration] {
        &self.configurations
    }

    pub(super) fn select_configuration(&mut self, index: usize) {
        if index >= self.configurations.len() {
            return;
        }
        self.selected_configuration = index;
        self.persist_current_workspace();
    }

    pub(super) fn breakpoint_lines(&self, absolute: &Path) -> Option<&BTreeSet<u64>> {
        self.breakpoints.get(absolute)
    }

    pub(super) fn is_breakpoint(&self, absolute: &Path, line: u64) -> bool {
        self.breakpoints
            .get(absolute)
            .is_some_and(|lines| lines.contains(&line))
    }

    pub(super) fn toggle_breakpoint(&mut self, root: &Path, absolute: PathBuf, line: u64) -> bool {
        if line == 0 {
            return false;
        }
        let inserted = {
            let lines = self.breakpoints.entry(absolute.clone()).or_default();
            if lines.remove(&line) {
                false
            } else {
                lines.insert(line);
                true
            }
        };
        self.breakpoints.retain(|_, lines| !lines.is_empty());
        self.persist_current_workspace();
        if self.is_active() && self.breakpoints_synced {
            let source_breakpoints = self
                .breakpoints
                .get(&absolute)
                .map(|lines| {
                    lines
                        .iter()
                        .copied()
                        .map(SourceBreakpoint::line)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if let Some(runtime) = self.runtime.as_ref() {
                runtime.send(DebugCommand::SetBreakpoints {
                    path: absolute,
                    breakpoints: source_breakpoints,
                });
            }
        }
        let _ = root;
        inserted
    }

    fn persist_current_workspace(&mut self) {
        let Some(root) = self.root.as_ref() else {
            return;
        };
        let root_key = root.to_string_lossy().into_owned();
        let mut stored = BTreeMap::new();
        for (absolute, lines) in &self.breakpoints {
            let Ok(relative) = absolute.strip_prefix(root) else {
                continue;
            };
            if lines.is_empty() {
                continue;
            }
            stored.insert(
                relative.to_string_lossy().into_owned(),
                lines.iter().copied().collect::<Vec<_>>(),
            );
        }
        self.store.breakpoints.insert(root_key.clone(), stored);
        let watches = self
            .watches
            .iter()
            .map(|watch| watch.expression.clone())
            .collect::<Vec<_>>();
        if watches.is_empty() {
            self.store.watches.remove(&root_key);
        } else {
            self.store.watches.insert(root_key.clone(), watches);
        }
        if let Some(configuration) = self
            .configurations
            .get(self.selected_configuration)
            .filter(|configuration| !configuration.name.trim().is_empty())
        {
            self.store
                .selected
                .insert(root_key, configuration.name.clone());
        }
        if let Some(path) = self.store_path.as_ref()
            && let Err(error) = save_store(path, &self.store)
        {
            self.storage_warning = Some(error);
        }
    }

    fn push_output(&mut self, category: impl Into<String>, text: impl Into<String>) {
        let category = category.into();
        let text = text.into();
        if text.is_empty() {
            return;
        }
        self.output.push_back(ConsoleEntry { category, text });
        while self.output.len() > MAX_CONSOLE_ENTRIES {
            self.output.pop_front();
        }
    }

    fn clear_stopped_state(&mut self) {
        self.active_thread = None;
        self.frames.clear();
        self.selected_frame = None;
        self.scopes.clear();
        self.variables.clear();
        self.expanded_variables.clear();
        self.reset_watch_results();
    }

    fn reset_watch_results(&mut self) {
        for watch in &mut self.watches {
            watch.request_id = None;
            watch.result = WatchResult::Unavailable;
        }
    }

    fn invalidate_watch_results(&mut self, pending: bool) {
        for watch in &mut self.watches {
            watch.request_id = None;
            watch.result = if pending {
                WatchResult::Pending
            } else {
                WatchResult::Unavailable
            };
        }
    }

    fn next_watch_request(&mut self) -> u64 {
        self.next_watch_request_id = self.next_watch_request_id.wrapping_add(1).max(1);
        self.next_watch_request_id
    }

    fn issue_watch_evaluation(&mut self, index: usize, frame_id: u64) -> Option<DebugCommand> {
        let request_id = self.next_watch_request();
        let watch = self.watches.get_mut(index)?;
        watch.request_id = Some(request_id);
        watch.result = WatchResult::Pending;
        Some(DebugCommand::Evaluate {
            request_id: Some(request_id),
            expression: watch.expression.clone(),
            frame_id: Some(frame_id),
        })
    }

    fn evaluate_watches(&mut self) {
        let frame_id = self.selected_frame;
        let can_evaluate = matches!(self.status, DebugStatus::Stopped)
            && frame_id.is_some()
            && self.runtime.is_some();
        if !can_evaluate {
            self.reset_watch_results();
            return;
        }
        let Some(frame_id) = frame_id else {
            return;
        };
        let mut commands = Vec::with_capacity(self.watches.len());
        for index in 0..self.watches.len() {
            if let Some(command) = self.issue_watch_evaluation(index, frame_id) {
                commands.push(command);
            }
        }
        if let Some(runtime) = self.runtime.as_ref() {
            for command in commands {
                runtime.send(command);
            }
        }
    }

    fn refresh_watch(&mut self, index: usize) -> bool {
        if !matches!(self.status, DebugStatus::Stopped)
            || self.selected_frame.is_none()
            || self.runtime.is_none()
        {
            if let Some(watch) = self.watches.get_mut(index) {
                watch.request_id = None;
                watch.result = WatchResult::Unavailable;
            }
            return false;
        }
        let frame_id = self.selected_frame.expect("checked above");
        let Some(command) = self.issue_watch_evaluation(index, frame_id) else {
            return false;
        };
        if let Some(runtime) = self.runtime.as_ref() {
            runtime.send(command);
        }
        true
    }

    fn remove_watch(&mut self, index: usize) -> bool {
        if index >= self.watches.len() {
            return false;
        }
        self.watches.remove(index);
        true
    }

    pub(super) fn stop(&mut self) {
        if let Some(mut runtime) = self.runtime.take() {
            runtime.shutdown();
            if matches!(
                self.status,
                DebugStatus::Starting | DebugStatus::Running | DebugStatus::Stopped
            ) {
                self.status = DebugStatus::Terminated;
            }
        }
        self.breakpoints_synced = false;
        self.clear_stopped_state();
    }

    fn source_breakpoints(&self) -> BTreeMap<PathBuf, Vec<SourceBreakpoint>> {
        self.breakpoints
            .iter()
            .filter_map(|(path, lines)| {
                let breakpoints = lines
                    .iter()
                    .copied()
                    .map(SourceBreakpoint::line)
                    .collect::<Vec<_>>();
                (!breakpoints.is_empty()).then(|| (path.clone(), breakpoints))
            })
            .collect()
    }

    fn sync_breakpoints(&mut self) {
        if self.breakpoints_synced {
            return;
        }
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        for (path, breakpoints) in self.source_breakpoints() {
            runtime.send(DebugCommand::SetBreakpoints { path, breakpoints });
        }
        self.breakpoints_synced = true;
    }

    fn breakpoint_verified(&self, path: &Path, line: u64) -> bool {
        self.verified.get(path).is_some_and(|breakpoints| {
            breakpoints
                .iter()
                .any(|breakpoint| breakpoint.verified && breakpoint.line == Some(line))
        })
    }

    pub(super) fn status_label(&self) -> (&'static str, Color) {
        match &self.status {
            DebugStatus::Idle => ("未启动", text_low()),
            DebugStatus::Starting => ("正在启动", amber()),
            DebugStatus::Running => ("运行中", green()),
            DebugStatus::Stopped => ("已暂停", amber()),
            DebugStatus::Terminated => ("已结束", text_low()),
            DebugStatus::Failed(_) => ("启动失败", red()),
        }
    }

    fn execution_frame(&self) -> Option<&StackFrame> {
        let selected = self.selected_frame?;
        self.frames.iter().find(|frame| frame.id == selected)
    }

    fn reset_output_for_launch(&mut self) {
        self.output.clear();
        self.last_error = None;
        self.stop_reason = None;
        self.clear_stopped_state();
        self.verified.clear();
        self.breakpoints_synced = false;
    }

    fn apply_event(&mut self, event: DebugEvent) -> (bool, Option<(PathBuf, u64, u64)>) {
        let mut open_file = None;
        match event {
            DebugEvent::State(state) => match state {
                DebugState::Starting | DebugState::Launching => {
                    self.status = DebugStatus::Starting;
                }
                DebugState::Running => {
                    self.status = DebugStatus::Running;
                    self.stop_reason = None;
                    self.scopes.clear();
                    self.variables.clear();
                    self.expanded_variables.clear();
                    self.sync_breakpoints();
                }
                DebugState::Stopped => self.status = DebugStatus::Stopped,
                DebugState::Terminated => {
                    if !matches!(self.status, DebugStatus::Failed(_)) {
                        self.status = DebugStatus::Terminated;
                    }
                    self.clear_stopped_state();
                }
                DebugState::Failed => {
                    if !matches!(self.status, DebugStatus::Failed(_)) {
                        self.status = DebugStatus::Failed(
                            self.last_error
                                .clone()
                                .unwrap_or_else(|| "调试适配器异常退出".to_owned()),
                        );
                    }
                    self.clear_stopped_state();
                }
            },
            DebugEvent::Output { category, text } => self.push_output(category, text),
            DebugEvent::Evaluated {
                request_id,
                frame_id,
                result,
                value_type,
                variables_reference: _,
                error,
            } => {
                if let Some(request_id) = request_id {
                    let selected_frame = self.selected_frame;
                    if let Some(watch) = self
                        .watches
                        .iter_mut()
                        .find(|watch| watch.request_id == Some(request_id))
                    {
                        watch.apply_response(
                            request_id,
                            frame_id,
                            selected_frame,
                            result,
                            value_type,
                            error,
                        );
                    }
                } else if let Some(error) = error {
                    self.last_error = Some(error.clone());
                    self.push_output("error", format!("错误：{error}"));
                } else {
                    self.push_output(
                        "console",
                        if result.ends_with('\n') {
                            result
                        } else {
                            format!("{result}\n")
                        },
                    );
                }
            }
            DebugEvent::Breakpoints { path, breakpoints } => {
                self.verified.insert(path, breakpoints);
            }
            DebugEvent::Stopped { reason, thread_id } => {
                self.status = DebugStatus::Stopped;
                self.stop_reason = Some(reason);
                self.active_thread = thread_id;
                self.frames.clear();
                self.selected_frame = None;
                self.scopes.clear();
                self.variables.clear();
                self.expanded_variables.clear();
            }
            DebugEvent::Continued => {
                self.status = DebugStatus::Running;
                self.clear_stopped_state();
            }
            DebugEvent::StackTrace { frames } => {
                self.frames = frames;
                self.selected_frame = self.frames.first().map(|frame| frame.id);
                self.scopes.clear();
                self.variables.clear();
                self.expanded_variables.clear();
                self.reset_watch_results();
                if let Some(source) = self.frames.first().and_then(|frame| frame.source.as_ref()) {
                    let frame = self.frames.first();
                    open_file = Some((
                        source.clone(),
                        frame.map_or(1, |frame| frame.line.max(1)),
                        frame.map_or(1, |frame| frame.column.max(1)),
                    ));
                }
            }
            DebugEvent::Scopes { frame_id, scopes } => {
                self.selected_frame = Some(frame_id);
                self.scopes = scopes;
                self.variables.clear();
                self.expanded_variables.clear();
                self.evaluate_watches();
            }
            DebugEvent::Variables {
                reference,
                variables,
            } => {
                self.variables.insert(reference, variables);
            }
            DebugEvent::Terminated { exit_code } => {
                let message = exit_code.map_or_else(
                    || "调试会话已终止".to_owned(),
                    |code| format!("调试目标已退出，退出码 {code}"),
                );
                self.push_output("system", message);
                if !matches!(self.status, DebugStatus::Failed(_)) {
                    self.status = DebugStatus::Terminated;
                }
                self.clear_stopped_state();
                self.breakpoints_synced = false;
            }
            DebugEvent::Error(message) => {
                self.last_error = Some(message.clone());
                self.push_output("error", format!("错误：{message}"));
            }
        }
        (true, open_file)
    }
}

fn validate_watch_expression(raw: &str) -> Result<String, &'static str> {
    let expression = raw.trim();
    if expression.is_empty() {
        return Err("监视表达式不能为空");
    }
    if expression.contains(['\n', '\r']) {
        return Err("监视表达式必须为单行");
    }
    if expression.len() > MAX_WATCH_EXPRESSION_BYTES {
        return Err("监视表达式过长（最多 512 字节）");
    }
    Ok(expression.to_owned())
}

fn normalize_watch_expressions(values: &[String]) -> Vec<String> {
    let mut normalized = Vec::new();
    for value in values {
        let Ok(expression) = validate_watch_expression(value) else {
            continue;
        };
        if normalized.contains(&expression) {
            continue;
        }
        normalized.push(expression);
        if normalized.len() == MAX_WATCHES {
            break;
        }
    }
    normalized
}

fn load_store() -> (Option<PathBuf>, StoredDebugState, Option<String>) {
    let path = match debug_state_path() {
        Ok(path) => path,
        Err(error) => return (None, StoredDebugState::default(), Some(error)),
    };
    if !path.exists() {
        return (Some(path), StoredDebugState::default(), None);
    }
    match fs::read_to_string(&path)
        .map_err(|error| format!("无法读取调试状态 {}：{error}", path.display()))
        .and_then(|text| {
            serde_json::from_str::<StoredDebugState>(&text)
                .map_err(|error| format!("无法解析调试状态 {}：{error}", path.display()))
        }) {
        Ok(store) => (Some(path), store, None),
        Err(error) => (Some(path), StoredDebugState::default(), Some(error)),
    }
}

fn debug_state_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_DEBUG_STATE_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_DEBUG_STATE_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    Ok(deveco_core::user_session_path()?.with_file_name("debug-state.json"))
}

fn save_store(path: &Path, store: &StoredDebugState) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("调试状态路径无效：{}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建调试状态目录 {}：{error}", parent.display()))?;
    let mut encoded = serde_json::to_string_pretty(store)
        .map_err(|error| format!("无法序列化调试状态：{error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".debug-{}-{nonce}-{sequence}.tmp",
        std::process::id()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| format!("无法创建临时调试状态 {}：{error}", temporary.display()))?;
    if let Err(error) = file
        .write_all(encoded.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时调试状态 {}：{error}",
            temporary.display()
        ));
    }
    drop(file);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换调试状态 {}：{error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法保存调试状态 {}：{error}", path.display())
    })
}

impl App {
    pub(super) fn poll_debug(&mut self) -> bool {
        let mut events = Vec::new();
        if let Some(runtime) = self.debug.runtime.as_ref() {
            while let Some(event) = runtime.try_event() {
                events.push(event);
            }
        }
        if events.is_empty() {
            return false;
        }
        let mut changed = false;
        let mut open_files = Vec::new();
        for event in events {
            let (event_changed, open_file) = self.debug.apply_event(event);
            changed |= event_changed;
            if let Some(path) = open_file {
                open_files.push(path);
            }
        }
        if matches!(
            self.debug.status,
            DebugStatus::Terminated | DebugStatus::Failed(_)
        ) {
            self.debug.runtime = None;
        }
        if let Some((source, line, column)) = open_files.into_iter().next() {
            self.open_debug_source(&source, line, column, false);
        }
        changed
    }

    pub(super) fn debug_start_or_continue(&mut self) {
        if matches!(self.debug.status, DebugStatus::Stopped) && self.debug.runtime.is_some() {
            self.debug_continue();
            return;
        }
        if self.debug.is_active() {
            self.notice = Some("调试会话已在运行".to_owned());
            return;
        }
        let Some(root) = self.workspace_root().map(Path::to_path_buf) else {
            self.notice = Some("请先打开一个工作区再启动调试".to_owned());
            return;
        };
        let configuration = self.debug.selected_configuration().cloned();
        let Some(configuration) = configuration else {
            self.show_debug_panel();
            self.notice = Some(
                "没有调试配置。请在 .deveco/launch.json 或 .vscode/launch.json 中添加配置"
                    .to_owned(),
            );
            return;
        };
        let active_file = self
            .active_document()
            .map(|document| root.join(&document.relative_path));
        let launch = match configuration.resolve(&root, active_file.as_deref()) {
            Ok(launch) => launch,
            Err(error) => {
                self.debug.last_error = Some(error.clone());
                self.debug
                    .push_output("error", format!("无法启动调试：{error}"));
                self.debug.status = DebugStatus::Failed(error.clone());
                self.show_debug_panel();
                self.notice = Some(error);
                return;
            }
        };
        if let Some(mut existing) = self.debug.runtime.take() {
            existing.shutdown();
        }
        self.debug.reset_output_for_launch();
        self.debug.push_output(
            "system",
            format!("启动配置：{}", configuration.display_name(0)),
        );
        self.debug
            .push_output("system", format!("适配器：{}", launch.adapter.command));
        self.debug.status = DebugStatus::Starting;
        self.show_debug_panel();
        let breakpoints = self.debug.source_breakpoints();
        let notify = self.notify();
        self.debug.runtime = Some(DebugRuntime::launch(launch, breakpoints, notify));
        self.notice = Some(format!("正在启动调试：{}", configuration.display_name(0)));
    }

    pub(super) fn debug_stop(&mut self) {
        if self.debug.runtime.is_none() {
            self.notice = Some("当前没有正在运行的调试会话".to_owned());
            return;
        }
        self.debug.stop();
        self.debug.push_output("system", "调试会话已停止");
        self.notice = Some("已停止调试".to_owned());
    }

    pub(super) fn debug_pause(&mut self) {
        if !matches!(self.debug.status, DebugStatus::Running) {
            return;
        }
        if let Some(runtime) = self.debug.runtime.as_ref() {
            runtime.send(DebugCommand::Pause {
                thread_id: self.debug.active_thread,
            });
        }
    }

    pub(super) fn debug_continue(&mut self) {
        if !matches!(self.debug.status, DebugStatus::Stopped) {
            return;
        }
        if let Some(runtime) = self.debug.runtime.as_ref() {
            runtime.send(DebugCommand::Continue {
                thread_id: self.debug.active_thread,
            });
        }
    }

    pub(super) fn debug_step_over(&mut self) {
        if !matches!(self.debug.status, DebugStatus::Stopped) {
            return;
        }
        if let Some(runtime) = self.debug.runtime.as_ref() {
            runtime.send(DebugCommand::Next {
                thread_id: self.debug.active_thread,
            });
        }
    }

    pub(super) fn debug_step_into(&mut self) {
        if !matches!(self.debug.status, DebugStatus::Stopped) {
            return;
        }
        if let Some(runtime) = self.debug.runtime.as_ref() {
            runtime.send(DebugCommand::StepIn {
                thread_id: self.debug.active_thread,
            });
        }
    }

    pub(super) fn debug_step_out(&mut self) {
        if !matches!(self.debug.status, DebugStatus::Stopped) {
            return;
        }
        if let Some(runtime) = self.debug.runtime.as_ref() {
            runtime.send(DebugCommand::StepOut {
                thread_id: self.debug.active_thread,
            });
        }
    }

    pub(super) fn debug_select_frame(&mut self, index: usize) {
        let Some(frame) = self.debug.frames.get(index) else {
            return;
        };
        let frame_id = frame.id;
        self.debug.selected_frame = Some(frame_id);
        self.debug.variables.clear();
        self.debug.expanded_variables.clear();
        self.debug.invalidate_watch_results(true);
        if let Some(runtime) = self.debug.runtime.as_ref() {
            runtime.send(DebugCommand::SelectFrame { frame_id });
        }
    }

    pub(super) fn debug_open_frame(
        &mut self,
        index: usize,
        switch_view: bool,
        tx: Option<&mut Tx>,
    ) {
        self.debug_select_frame(index);
        let Some(frame) = self.debug.frames.get(index).cloned() else {
            return;
        };
        let Some(source) = frame.source.as_ref() else {
            self.notice = Some("该栈帧没有源文件位置".to_owned());
            return;
        };
        if self.open_debug_source(source, frame.line, frame.column, switch_view)
            && switch_view
            && let Some(tx) = tx
        {
            super::focus_active_editor(self, tx);
        }
    }

    pub(super) fn debug_toggle_active_breakpoint(&mut self) {
        let Some(root) = self.workspace_root().map(Path::to_path_buf) else {
            self.notice = Some("请先打开一个工作区".to_owned());
            return;
        };
        let Some(document) = self.active_document() else {
            self.notice = Some("请先打开要设置断点的文件".to_owned());
            return;
        };
        let caret = document.edit.focus.min(document.edit.text.len());
        let line = document.edit.text.as_bytes()[..caret]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count() as u64
            + 1;
        let relative = document.relative_path.clone();
        let absolute = root.join(&relative);
        let inserted = self.debug.toggle_breakpoint(&root, absolute, line);
        self.notice = Some(format!(
            "{} {}:{}",
            if inserted {
                "已添加断点"
            } else {
                "已移除断点"
            },
            relative.display(),
            line
        ));
    }

    pub(super) fn debug_toggle_breakpoint_at(&mut self, relative: &Path, line: u64) {
        let Some(root) = self.workspace_root().map(Path::to_path_buf) else {
            return;
        };
        let absolute = root.join(relative);
        let inserted = self.debug.toggle_breakpoint(&root, absolute, line);
        self.notice = Some(format!(
            "{} {}:{}",
            if inserted {
                "已添加断点"
            } else {
                "已移除断点"
            },
            relative.display(),
            line
        ));
    }

    pub(super) fn debug_remove_breakpoint(&mut self, absolute: PathBuf, line: u64) {
        let Some(root) = self.workspace_root().map(Path::to_path_buf) else {
            return;
        };
        if self.debug.is_breakpoint(&absolute, line) {
            self.debug.toggle_breakpoint(&root, absolute, line);
        }
    }

    pub(super) fn debug_open_breakpoint(
        &mut self,
        absolute: &Path,
        line: u64,
        switch_view: bool,
        tx: Option<&mut Tx>,
    ) {
        if self.open_debug_source(absolute, line, 1, switch_view)
            && switch_view
            && let Some(tx) = tx
        {
            super::focus_active_editor(self, tx);
        }
    }

    fn open_debug_source(
        &mut self,
        source: &Path,
        line: u64,
        column: u64,
        switch_view: bool,
    ) -> bool {
        let Some(root) = self.workspace_root().map(Path::to_path_buf) else {
            return false;
        };
        let relative = source
            .strip_prefix(&root)
            .ok()
            .map(Path::to_path_buf)
            .or_else(|| {
                let canonical = fs::canonicalize(source).ok()?;
                canonical.strip_prefix(&root).ok().map(Path::to_path_buf)
            });
        let Some(relative) = relative else {
            self.notice = Some(format!("栈帧文件不在当前工作区：{}", source.display()));
            return false;
        };
        let byte = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.read_text(&relative).ok())
            .map(|text| {
                byte_offset_for_line_column(&text, line.max(1) as usize, column.max(1) as usize)
            });
        if !self.open_relative_path(relative, byte) {
            return false;
        }
        if switch_view {
            self.workspace_mode = WorkspaceMode::Editor;
        }
        true
    }

    pub(super) fn debug_toggle_variable(&mut self, reference: u64) {
        if reference == 0 {
            return;
        }
        if self.debug.expanded_variables.remove(&reference) {
            return;
        }
        self.debug.expanded_variables.insert(reference);
        if !self.debug.variables.contains_key(&reference)
            && let Some(runtime) = self.debug.runtime.as_ref()
        {
            runtime.send(DebugCommand::LoadVariables { reference });
        }
    }

    pub(super) fn submit_debug_watch(&mut self) {
        let expression = match validate_watch_expression(&self.debug.watch_input.text) {
            Ok(expression) => expression,
            Err(error) => {
                self.notice = Some(error.to_owned());
                return;
            }
        };
        if let Some(index) = self
            .debug
            .watches
            .iter()
            .position(|watch| watch.expression == expression)
        {
            self.debug.watch_input.replace_text("");
            self.debug.refresh_watch(index);
            self.notice = Some("该监视表达式已存在".to_owned());
            return;
        }
        if self.debug.watches.len() >= MAX_WATCHES {
            self.notice = Some(format!("最多添加 {MAX_WATCHES} 个监视表达式"));
            return;
        }
        let index = self.debug.watches.len();
        self.debug.watches.push(WatchEntry::new(expression.clone()));
        self.debug.watch_input.replace_text("");
        self.debug.persist_current_workspace();
        self.debug.refresh_watch(index);
        self.notice = Some(format!("已添加监视：{expression}"));
    }

    pub(super) fn debug_remove_watch(&mut self, index: usize) {
        if self.debug.remove_watch(index) {
            self.debug.persist_current_workspace();
        }
    }

    pub(super) fn debug_refresh_watch(&mut self, index: usize) {
        if !self.debug.refresh_watch(index) {
            self.notice = Some("暂停调试后才能求值监视表达式".to_owned());
        }
    }

    pub(super) fn submit_debug_console(&mut self) {
        let expression = self.debug.console_input.text.trim().to_owned();
        if expression.is_empty() {
            return;
        }
        if self.debug.runtime.is_none() {
            self.notice = Some("启动调试后才能计算表达式".to_owned());
            return;
        }
        self.debug
            .push_output("console-input", format!("> {expression}"));
        self.debug.console_input.replace_text("");
        if let Some(runtime) = self.debug.runtime.as_ref() {
            runtime.send(DebugCommand::Evaluate {
                request_id: None,
                expression,
                frame_id: self.debug.selected_frame,
            });
        }
    }

    pub(super) fn debug_refresh_configurations(&mut self) {
        let Some(root) = self.workspace_root().map(Path::to_path_buf) else {
            return;
        };
        self.debug.refresh_configurations(&root);
        self.notice = Some(if self.debug.configurations.is_empty() {
            "未发现调试配置".to_owned()
        } else {
            format!("已读取 {} 个调试配置", self.debug.configurations.len())
        });
    }
}

pub(super) fn breakpoint_fills(
    app: &App,
    document: &super::Document,
    line_starts: &[usize],
    seen_lines: &mut Vec<usize>,
) -> Vec<rune::LineFill> {
    let Some(root) = app.workspace_root() else {
        return Vec::new();
    };
    let absolute = root.join(&document.relative_path);
    let execution_line = app
        .debug
        .execution_frame()
        .filter(|_| app.debug.status == DebugStatus::Stopped)
        .and_then(|frame| frame.source.as_ref().map(|source| (source, frame.line)))
        .and_then(|(source, line)| {
            let relative = source
                .strip_prefix(root)
                .ok()
                .map(Path::to_path_buf)
                .or_else(|| {
                    fs::canonicalize(source).ok().and_then(|canonical| {
                        canonical.strip_prefix(root).ok().map(Path::to_path_buf)
                    })
                })?;
            (relative == document.relative_path).then_some(line)
        });
    let mut fills = Vec::new();
    for line_number in app.debug.breakpoint_lines(&absolute).into_iter().flatten() {
        let line = (*line_number as usize).saturating_sub(1);
        if line >= line_starts.len() || seen_lines.contains(&line) {
            continue;
        }
        seen_lines.push(line);
        let (start, end) = line_bounds(&document.edit.text, line_starts, line);
        let execution = execution_line == Some(*line_number);
        fills.push(
            rune::LineFill::new(start, end)
                .bg(if execution {
                    amber().alpha(0.13)
                } else {
                    red().alpha(0.055)
                })
                .left_bar(3.0, if execution { amber() } else { red() })
                .radius(0.0),
        );
    }
    if let Some(line_number) = execution_line {
        let line = (line_number as usize).saturating_sub(1);
        if line < line_starts.len() {
            let (start, end) = line_bounds(&document.edit.text, line_starts, line);
            if !seen_lines.contains(&line) {
                fills.push(
                    rune::LineFill::new(start, end)
                        .bg(amber().alpha(0.13))
                        .left_bar(3.0, amber())
                        .radius(0.0),
                );
                seen_lines.push(line);
            }
        }
    }
    fills
}

fn line_bounds(text: &str, line_starts: &[usize], line: usize) -> (usize, usize) {
    let start = line_starts[line].min(text.len());
    let mut end = line_starts.get(line + 1).copied().unwrap_or(text.len());
    while end > start && matches!(text.as_bytes()[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    (start, end)
}

pub(super) fn configuration_section(s: &App) -> El {
    let mut list = col()
        .key("debug-configurations")
        .w_full()
        .gap(1.0)
        .px(6.0)
        .pb(4.0);
    if s.debug.configurations.is_empty() {
        list = list
            .child(
                text("未发现调试配置")
                    .font(ui(9.4, 500.0))
                    .color(text_mid()),
            )
            .child(
                text("在 .deveco/launch.json 中指定适配器命令，或读取已有的 .vscode/launch.json。")
                    .font(ui(8.6, 420.0))
                    .color(text_low())
                    .wrap(),
            );
        if let Some(warning) = s.debug.configuration_warning.as_ref() {
            list = list.child(text(warning).font(ui(8.4, 440.0)).color(red()).wrap());
        }
        if let Some(warning) = s.debug.storage_warning.as_ref() {
            list = list.child(text(warning).font(ui(8.2, 430.0)).color(amber()).wrap());
        }
        return list.child(
            row()
                .key("debug-refresh-empty")
                .w_full()
                .h(28.0)
                .px(6.0)
                .mt(4.0)
                .radius(4.0)
                .center_y()
                .gap(6.0)
                .hover_fill(Color::WHITE.alpha(0.05))
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.06))
                .no_focus_ring()
                .role("button")
                .label("重新读取调试配置")
                .on_press(|s: &mut App, _tx: &mut Tx| s.debug_refresh_configurations())
                .child(icon(&super::ic::SETTINGS_GEAR, 12.0).color(text_low()))
                .child(text("重新读取配置").font(ui(9.2, 480.0)).color(text_mid())),
        );
    }
    for (index, configuration) in s.debug.configurations.iter().enumerate() {
        let selected = index == s.debug.selected_configuration;
        let name = configuration.display_name(index);
        let detail = format!(
            "{} · {}",
            if configuration.adapter_type.trim().is_empty() {
                "未指定类型"
            } else {
                configuration.adapter_type.as_str()
            },
            configuration.request
        );
        let mut item = row()
            .key(format!("debug-config-{index}"))
            .w_full()
            .min_h(34.0)
            .px(6.0)
            .py(3.0)
            .gap(7.0)
            .center_y()
            .radius(4.0)
            .focusable(true)
            .focus_fill(Color::WHITE.alpha(0.06))
            .no_focus_ring()
            .role("button")
            .label(format!("启动调试配置 {name}"))
            .help("点击启动或附加调试器")
            .on_press(move |s: &mut App, _tx: &mut Tx| {
                s.debug.select_configuration(index);
                s.debug_start_or_continue();
            })
            .child(icon(&own::PLAY, 11.0).color(if selected { blue_soft() } else { text_low() }))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .child(
                        text(name)
                            .font(ui(9.6, if selected { 580.0 } else { 460.0 }))
                            .color(if selected { text_hi() } else { text_mid() })
                            .truncate(),
                    )
                    .child(text(detail).font(mono(7.8)).color(text_low()).truncate()),
            );
        item = if selected {
            item.fill(theme::accent().alpha(0.14))
        } else {
            item.hover_fill(Color::WHITE.alpha(0.04))
        };
        list = list.child(item);
    }
    if let Some(warning) = s.debug.configuration_warning.as_ref() {
        list = list.child(
            text(warning)
                .font(ui(8.2, 430.0))
                .color(amber())
                .px(6.0)
                .py(4.0)
                .wrap(),
        );
    }
    if let Some(source) = s.debug.configuration_source.as_ref() {
        let root = s.workspace_root().unwrap_or_else(|| Path::new(""));
        list = list.child(
            text(format!(
                "配置来源：{}",
                source.strip_prefix(root).unwrap_or(source).display()
            ))
            .font(mono(7.6))
            .color(text_low())
            .px(6.0)
            .py(3.0)
            .truncate(),
        );
    }
    list
}

pub(super) fn breakpoint_section(s: &App) -> El {
    let mut entries = Vec::new();
    for (path, lines) in &s.debug.breakpoints {
        for line in lines {
            entries.push((path.clone(), *line));
        }
    }
    entries.sort();
    let mut list = col()
        .key("debug-breakpoints")
        .w_full()
        .gap(1.0)
        .px(6.0)
        .pb(4.0);
    if entries.is_empty() {
        return list
            .child(text("尚无断点").font(ui(9.2, 460.0)).color(text_mid()))
            .child(
                text("在编辑器行号栏单击，或按 F9 在当前行切换断点。")
                    .font(ui(8.5, 420.0))
                    .color(text_low())
                    .wrap(),
            );
    }
    let root = s.workspace_root().unwrap_or_else(|| Path::new(""));
    for (index, (absolute, line)) in entries
        .into_iter()
        .take(MAX_VISIBLE_BREAKPOINTS)
        .enumerate()
    {
        let relative = absolute
            .strip_prefix(root)
            .unwrap_or(absolute.as_path())
            .to_path_buf();
        let verified = s.debug.breakpoint_verified(&absolute, line);
        let absolute_for_remove = absolute.clone();
        let mut item = row()
            .key(format!("breakpoint-{index}"))
            .w_full()
            .h(28.0)
            .px(6.0)
            .gap(7.0)
            .center_y()
            .radius(4.0)
            .hover_fill(Color::WHITE.alpha(0.045))
            .child(el().size(8.0, 8.0).radius(4.0).fill(if verified {
                red()
            } else {
                red().alpha(0.55)
            }))
            .child(
                text(format!("{}:{}", relative.display(), line))
                    .font(mono(8.2))
                    .color(text_mid())
                    .grow(1.0)
                    .truncate(),
            )
            .child(
                row()
                    .key(format!("breakpoint-remove-{index}"))
                    .size(20.0, 20.0)
                    .center()
                    .radius(3.0)
                    .hover_fill(Color::WHITE.alpha(0.08))
                    .focusable(true)
                    .focus_fill(Color::WHITE.alpha(0.08))
                    .no_focus_ring()
                    .role("button")
                    .label("移除断点")
                    .on_press(move |s: &mut App, _tx: &mut Tx| {
                        s.debug_remove_breakpoint(absolute_for_remove.clone(), line);
                    })
                    .child(text("×").font(ui(10.0, 500.0)).color(text_low())),
            );
        let absolute = absolute.clone();
        item = item
            .focusable(true)
            .focus_fill(Color::WHITE.alpha(0.05))
            .no_focus_ring()
            .role("button")
            .label(format!("打开断点 {}:{}", relative.display(), line))
            .on_press(move |s: &mut App, tx: &mut Tx| {
                s.debug_open_breakpoint(&absolute, line, true, Some(tx));
            });
        list = list.child(item);
    }
    if entries_truncated(s) {
        list = list.child(
            text("仅显示前 120 个断点")
                .font(ui(8.2, 430.0))
                .color(text_low())
                .px(6.0),
        );
    }
    list
}

fn entries_truncated(s: &App) -> bool {
    s.debug
        .breakpoints
        .values()
        .map(BTreeSet::len)
        .sum::<usize>()
        > MAX_VISIBLE_BREAKPOINTS
}

pub(super) fn workspace(s: &App, k: &Kit) -> El {
    let (status, status_color) = s.debug.status_label();
    let configuration_name = s
        .debug
        .selected_configuration()
        .map(|configuration| configuration.display_name(s.debug.selected_configuration))
        .unwrap_or_else(|| "未选择配置".to_owned());
    let stopped = matches!(s.debug.status, DebugStatus::Stopped);
    let running = matches!(s.debug.status, DebugStatus::Running);
    let active = s.debug.runtime.is_some();
    let mut toolbar = row()
        .key("debug-toolbar")
        .w_full()
        .h(40.0)
        .px(10.0)
        .gap(7.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], line())
        .child(icon(&own::DEBUG, 15.0).color(if active { blue_soft() } else { text_mid() }))
        .child(
            col()
                .min_w(92.0)
                .gap(1.0)
                .child(
                    row()
                        .gap(5.0)
                        .center_y()
                        .child(el().size(6.0, 6.0).radius(3.0).fill(status_color))
                        .child(text(status).font(ui(10.0, 600.0)).color(text_hi())),
                )
                .child(
                    text(configuration_name)
                        .font(ui(8.5, 430.0))
                        .color(text_low())
                        .truncate(),
                ),
        )
        .child(el().grow(1.0));
    if !active && s.debug.status != DebugStatus::Stopped {
        toolbar = toolbar.child(
            Button::new("开始调试")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .disabled(s.debug.configurations.is_empty())
                .on_press(|s: &mut App, _tx: &mut Tx| s.debug_start_or_continue())
                .build(k)
                .key("debug-start"),
        );
    }
    toolbar = toolbar
        .child(debug_toolbar_action(
            &own::CONTINUE,
            "继续",
            "继续执行 (F5)",
            stopped,
            "debug-continue",
            |s: &mut App| s.debug_continue(),
        ))
        .child(debug_toolbar_action(
            &own::PAUSE,
            "暂停",
            "暂停执行 (F6)",
            running,
            "debug-pause",
            |s: &mut App| s.debug_pause(),
        ))
        .child(debug_toolbar_action(
            &own::STEP_OVER,
            "单步跳过",
            "单步跳过 (F10)",
            stopped,
            "debug-step-over",
            |s: &mut App| s.debug_step_over(),
        ))
        .child(debug_toolbar_action(
            &own::STEP_INTO,
            "单步进入",
            "单步进入 (F11)",
            stopped,
            "debug-step-into",
            |s: &mut App| s.debug_step_into(),
        ))
        .child(debug_toolbar_action(
            &own::STEP_OUT,
            "单步跳出",
            "单步跳出 (⇧F11)",
            stopped,
            "debug-step-out",
            |s: &mut App| s.debug_step_out(),
        ))
        .child(debug_toolbar_action(
            &own::STOP,
            "停止",
            "停止调试 (⇧F5)",
            active,
            "debug-stop",
            |s: &mut App| s.debug_stop(),
        ));

    let mut console = col()
        .key("debug-console-content")
        .w_full()
        .padding(10.0)
        .gap(3.0);
    if s.debug.output.is_empty() {
        let hint = if s.debug.configurations.is_empty() {
            "尚未配置调试适配器"
        } else {
            "按 F5 或点击“开始调试”启动当前配置，也可在命令面板选择调试配置"
        };
        console = console
            .child(text(hint).font(ui(11.0, 560.0)).color(text_mid()))
            .child(
                text(
                    "DevEco Code Desktop 通过标准 Debug Adapter Protocol 连接外部调试器。\
                     可在 .deveco/launch.json 中声明程序、参数、环境和 adapter 命令；\
                     已有的 .vscode/launch.json 也会被读取。",
                )
                .font(ui(9.4, 430.0))
                .color(text_low())
                .wrap(),
            );
    } else {
        for (index, entry) in s.debug.output.iter().enumerate() {
            let color = match entry.category.as_str() {
                "error" | "stderr" => red(),
                "system" => text_low(),
                "console-input" => blue_soft(),
                "console" => text_hi(),
                _ => text_mid(),
            };
            console = console.child(
                text(entry.text.clone())
                    .key(format!("debug-output-{index}"))
                    .font(if entry.category == "console-input" {
                        mono(9.4)
                    } else {
                        mono(9.2)
                    })
                    .color(color)
                    .wrap(),
            );
        }
    }
    let console_scroll = col()
        .key("debug-console-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .child(console);
    col()
        .key("debug-workspace")
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(0.0)
        .fill(theme::editor())
        .clip_rounded(0.0)
        .child(toolbar)
        .child(console_scroll)
        .child(
            col()
                .w_full()
                .px(10.0)
                .py(8.0)
                .gap(5.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], line())
                .child(
                    TextInput::new(&s.debug.console_input)
                        .label("调试控制台表达式")
                        .placeholder("在暂停的栈帧中计算表达式…")
                        .width(None)
                        .clear_button()
                        .on_action(|s: &mut App, tx: &mut Tx| {
                            s.debug.console_input.replace_text("");
                            let ring = tx.focus_visible();
                            tx.focus("debug-console-input", ring);
                            tx.animated();
                        })
                        .on_edit(|s: &mut App| &mut s.debug.console_input)
                        .on_submit(|s: &mut App, _| s.submit_debug_console())
                        .build(k)
                        .key("debug-console-input"),
                )
                .child(
                    text("Enter 计算 · 调用栈帧提供当前求值上下文")
                        .font(ui(8.4, 420.0))
                        .color(text_low()),
                ),
        )
}

fn debug_toolbar_action(
    glyph: &'static rune::Icon,
    label: &'static str,
    help: &'static str,
    enabled: bool,
    key: &'static str,
    action: fn(&mut App),
) -> El {
    let mut button = row()
        .key(key)
        .size(27.0, 25.0)
        .center()
        .radius(4.0)
        .focusable(enabled)
        .role("button")
        .label(label)
        .help(help);
    if enabled {
        button = button
            .hover_fill(Color::WHITE.alpha(0.075))
            .on_press(move |s: &mut App, _tx: &mut Tx| action(s))
            .child(icon(glyph, 14.0).color(text_mid()));
    } else {
        button = button.child(icon(glyph, 14.0).color(text_low().alpha(0.42)));
    }
    button
}

pub(super) fn inspector(s: &App, k: &Kit) -> El {
    let breakpoint_count: usize = s.debug.breakpoints.values().map(BTreeSet::len).sum();
    let mut content = col().key("debug-inspector-content").w_full().gap(0.0);
    content = content
        .child(inspector_heading("调用堆栈", s.debug.frames.len()))
        .child(call_stack(s))
        .child(inspector_heading("监视", s.debug.watches.len()))
        .child(watches(s, k))
        .child(inspector_heading("变量", s.debug.scopes.len()))
        .child(variables(s))
        .child(inspector_heading("启动配置", s.debug.configurations.len()))
        .child(configuration_section(s))
        .child(inspector_heading("断点", breakpoint_count))
        .child(breakpoint_section(s));
    col()
        .key("debug-inspector")
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(0.0)
        .fill(panel())
        .clip_rounded(0.0)
        .child(
            row()
                .w_full()
                .h(40.0)
                .px(12.0)
                .gap(7.0)
                .center_y()
                .child(icon(&own::DEBUG, 14.0).color(text_low()))
                .child(
                    text("调试检查器")
                        .font(ui(11.0, 600.0))
                        .color(text_hi())
                        .grow(1.0),
                )
                .child(
                    Button::new("重读配置")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, _tx: &mut Tx| s.debug_refresh_configurations())
                        .build(k),
                ),
        )
        .child(el().w_full().h(1.0).fill(line()))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(content),
        )
}

fn inspector_heading(label: &'static str, count: usize) -> El {
    row()
        .w_full()
        .h(30.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .border_sides([1.0, 0.0, 1.0, 0.0], line())
        .child(text(label).font(ui(9.2, 620.0)).color(text_mid()).grow(1.0))
        .child(text(count.to_string()).font(mono(8.2)).color(text_low()))
}

fn call_stack(s: &App) -> El {
    let mut stack = col().key("debug-call-stack").w_full().padding(5.0).gap(1.0);
    if s.debug.frames.is_empty() {
        return stack.child(
            text("暂停后显示调用栈")
                .font(ui(9.2, 430.0))
                .color(text_low())
                .px(7.0)
                .py(8.0),
        );
    }
    for (index, frame) in s.debug.frames.iter().enumerate() {
        let selected = s.debug.selected_frame == Some(frame.id);
        let name = frame.name.clone();
        let location = frame.source.as_ref().map_or_else(
            || format!("第 {} 行", frame.line),
            |source| {
                let root = s.workspace_root().unwrap_or_else(|| Path::new(""));
                format!(
                    "{}:{}",
                    source.strip_prefix(root).unwrap_or(source).display(),
                    frame.line
                )
            },
        );
        let mut item = col()
            .key(format!("debug-frame-{index}"))
            .w_full()
            .px(8.0)
            .py(5.0)
            .gap(2.0)
            .radius(4.0)
            .focusable(true)
            .focus_fill(Color::WHITE.alpha(0.06))
            .no_focus_ring()
            .role("button")
            .label(format!("{name}，{location}"))
            .on_press(move |s: &mut App, tx: &mut Tx| {
                s.debug_open_frame(index, true, Some(tx));
            })
            .on_key(move |s: &mut App, event: &rune::KeyEvent, tx: &mut Tx| {
                if activates_button(event) {
                    s.debug_open_frame(index, true, Some(tx));
                    true
                } else {
                    false
                }
            })
            .child(
                text(name)
                    .font(ui(9.8, if selected { 580.0 } else { 460.0 }))
                    .color(if selected { text_hi() } else { text_mid() })
                    .truncate(),
            )
            .child(
                row()
                    .w_full()
                    .gap(5.0)
                    .center_y()
                    .child(el().size(5.0, 5.0).radius(2.5).fill(if selected {
                        amber()
                    } else {
                        Color::TRANSPARENT
                    }))
                    .child(text(location).font(mono(8.0)).color(text_low()).truncate()),
            );
        item = if selected {
            item.fill(theme::accent().alpha(0.14))
        } else {
            item.hover_fill(Color::WHITE.alpha(0.045))
        };
        stack = stack.child(item);
    }
    stack
}

fn watches(s: &App, k: &Kit) -> El {
    let mut list = col().key("debug-watches").w_full().padding(5.0).gap(2.0);
    let add_button = row()
        .key("debug-watch-add")
        .size(25.0, 26.0)
        .center()
        .radius(3.0)
        .hover_fill(Color::WHITE.alpha(0.07))
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.08))
        .no_focus_ring()
        .role("button")
        .label("添加监视表达式")
        .on_press(|s: &mut App, _tx: &mut Tx| s.submit_debug_watch())
        .child(text("+").font(mono(12.0)).color(text_mid()));
    let input = TextInput::new(&s.debug.watch_input)
        .label("监视表达式")
        .placeholder("添加表达式…")
        .width(None)
        .clear_button()
        .on_action(|s: &mut App, tx: &mut Tx| {
            s.debug.watch_input.replace_text("");
            let ring = tx.focus_visible();
            tx.focus("debug-watch-input", ring);
            tx.animated();
        })
        .on_edit(|s: &mut App| &mut s.debug.watch_input)
        .on_submit(|s: &mut App, _tx: &mut Tx| s.submit_debug_watch())
        .build(k)
        .key("debug-watch-input")
        .grow(1.0);
    list = list.child(
        row()
            .w_full()
            .h(30.0)
            .gap(4.0)
            .center_y()
            .child(input)
            .child(add_button),
    );
    if s.debug.watches.is_empty() {
        return list.child(
            text("添加变量或表达式，每次暂停时在当前栈帧中求值。")
                .font(ui(8.6, 430.0))
                .color(text_low())
                .px(5.0)
                .py(5.0)
                .wrap(),
        );
    }
    for (index, watch) in s.debug.watches.iter().enumerate() {
        let expression = watch.expression.clone();
        let mut item = row()
            .key(format!("debug-watch-{index}"))
            .w_full()
            .min_h(36.0)
            .pl(7.0)
            .pr(4.0)
            .py(3.0)
            .gap(5.0)
            .center_y()
            .radius(3.0)
            .hover_fill(Color::WHITE.alpha(0.04))
            .focusable(true)
            .focus_fill(Color::WHITE.alpha(0.06))
            .no_focus_ring()
            .role("button")
            .on_press(move |s: &mut App, _tx: &mut Tx| s.debug_refresh_watch(index));
        let mut detail = col().grow(1.0).min_w(0.0).gap(1.0).child(
            text(expression.clone())
                .font(mono(8.7))
                .color(text_hi())
                .truncate(),
        );
        let (label, result) = match &watch.result {
            WatchResult::Unavailable => (
                format!("{expression}，暂停后求值"),
                text("暂停后求值")
                    .font(mono(8.2))
                    .color(text_low())
                    .truncate(),
            ),
            WatchResult::Pending => (
                format!("{expression}，正在求值"),
                text("正在求值…")
                    .font(mono(8.2))
                    .color(text_low())
                    .truncate(),
            ),
            WatchResult::Value {
                text: value,
                value_type,
            } => {
                let mut value_row = row()
                    .w_full()
                    .min_w(0.0)
                    .gap(4.0)
                    .center_y()
                    .child(text("=").font(mono(8.2)).color(text_low()))
                    .child(
                        text(value.clone())
                            .font(mono(8.5))
                            .color(text_mid())
                            .grow(1.0)
                            .truncate(),
                    );
                if let Some(value_type) = value_type {
                    value_row = value_row.child(
                        text(value_type.clone())
                            .font(mono(7.4))
                            .color(text_low())
                            .max_w(80.0)
                            .truncate(),
                    );
                }
                (format!("{expression} = {value}"), value_row)
            }
            WatchResult::Error(error) => (
                format!("{expression} 求值失败：{error}"),
                text(error.clone()).font(mono(8.2)).color(red()).wrap(),
            ),
        };
        detail = detail.child(result);
        let remove_index = index;
        item = item.label(label).help("点击重新求值").child(detail).child(
            row()
                .key(format!("debug-watch-remove-{index}"))
                .size(20.0, 20.0)
                .center()
                .radius(3.0)
                .hover_fill(Color::WHITE.alpha(0.08))
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.08))
                .no_focus_ring()
                .role("button")
                .label("移除监视表达式")
                .on_press(move |s: &mut App, _tx: &mut Tx| s.debug_remove_watch(remove_index))
                .child(text("×").font(ui(10.0, 500.0)).color(text_low())),
        );
        list = list.child(item);
    }
    list
}

fn variables(s: &App) -> El {
    let mut list = col().key("debug-variables").w_full().padding(5.0).gap(1.0);
    if s.debug.scopes.is_empty() {
        return list.child(
            text("当前栈帧没有变量")
                .font(ui(9.2, 430.0))
                .color(text_low())
                .px(7.0)
                .py(8.0),
        );
    }
    let mut rendered = 0usize;
    for scope in &s.debug.scopes {
        let available = s
            .debug
            .variables
            .get(&scope.variables_reference)
            .map_or(0, Vec::len);
        list = list.child(
            row()
                .w_full()
                .h(26.0)
                .px(7.0)
                .gap(6.0)
                .center_y()
                .child(
                    text(scope.name.clone())
                        .font(ui(9.2, 600.0))
                        .color(text_mid())
                        .grow(1.0),
                )
                .child(
                    text(available.to_string())
                        .font(mono(7.8))
                        .color(text_low()),
                ),
        );
        if available == 0 {
            list = list.child(
                text("正在读取…")
                    .font(ui(8.8, 420.0))
                    .color(text_low())
                    .pl(18.0)
                    .py(3.0),
            );
        }
        let mut seen = HashSet::new();
        list = append_variables(
            s,
            &mut list,
            scope.variables_reference,
            0,
            &mut seen,
            &mut rendered,
        );
    }
    if rendered >= MAX_RENDERED_VARIABLES {
        list = list.child(
            text("变量过多，仅显示前 240 项")
                .font(ui(8.2, 430.0))
                .color(text_low())
                .px(8.0)
                .py(5.0),
        );
    }
    list
}

fn append_variables(
    s: &App,
    list: &mut El,
    reference: u64,
    depth: usize,
    seen: &mut HashSet<u64>,
    rendered: &mut usize,
) -> El {
    if depth >= MAX_VARIABLE_DEPTH || *rendered >= MAX_RENDERED_VARIABLES || !seen.insert(reference)
    {
        return list.clone();
    }
    let Some(variables) = s.debug.variables.get(&reference) else {
        return list.clone();
    };
    for variable in variables {
        if *rendered >= MAX_RENDERED_VARIABLES {
            break;
        }
        *rendered += 1;
        let expandable = variable.variables_reference > 0;
        let expanded = variable_is_expanded(&s.debug.expanded_variables, variable);
        let mut row = row()
            .key(format!("debug-variable-{}-{}", reference, variable.name))
            .w_full()
            .min_h(24.0)
            .pl(10.0 + depth as f32 * 12.0)
            .pr(8.0)
            .gap(5.0)
            .center_y()
            .radius(3.0)
            .hover_fill(Color::WHITE.alpha(0.04));
        if expandable {
            let child_reference = variable.variables_reference;
            row = row
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.05))
                .no_focus_ring()
                .role("button")
                .label(format!("{} {}", variable.name, variable.value))
                .on_press(move |s: &mut App, _tx: &mut Tx| s.debug_toggle_variable(child_reference))
                .on_key(move |s: &mut App, event: &rune::KeyEvent, _tx: &mut Tx| {
                    if activates_button(event) {
                        s.debug_toggle_variable(child_reference);
                        true
                    } else {
                        false
                    }
                })
                .child(
                    icon(
                        if expanded {
                            &own::CHEVRON_DOWN
                        } else {
                            &own::CHEVRON_RIGHT
                        },
                        10.0,
                    )
                    .color(text_low()),
                );
        } else {
            row = row.child(el().size(10.0, 10.0));
        }
        row = row
            .child(
                text(variable.name.clone())
                    .font(mono(8.6))
                    .color(Color::srgb(0x9CDCFE))
                    .max_w(120.0)
                    .truncate(),
            )
            .child(text("=").font(mono(8.4)).color(text_low()))
            .child(
                text(variable.value.clone())
                    .font(mono(8.6))
                    .color(text_mid())
                    .grow(1.0)
                    .truncate(),
            );
        if let Some(value_type) = variable.value_type.as_ref() {
            row = row.child(
                text(value_type.clone())
                    .font(mono(7.4))
                    .color(text_low())
                    .max_w(80.0)
                    .truncate(),
            );
        }
        *list = list.clone().child(row);
        if expandable && expanded {
            *list = append_variables(
                s,
                list,
                variable.variables_reference,
                depth + 1,
                seen,
                rendered,
            );
        }
    }
    seen.remove(&reference);
    list.clone()
}

fn activates_button(event: &rune::KeyEvent) -> bool {
    matches!(&event.key, Key::Enter) || matches!(&event.key, Key::Text(text) if text == " ")
}

fn variable_is_expanded(expanded: &HashSet<u64>, variable: &Variable) -> bool {
    variable.variables_reference > 0 && expanded.contains(&variable.variables_reference)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_expansion_uses_the_child_reference() {
        let variable = Variable {
            name: "user".to_owned(),
            value: "User".to_owned(),
            value_type: Some("User".to_owned()),
            variables_reference: 200,
        };

        assert!(!variable_is_expanded(&HashSet::from([100]), &variable));
        assert!(variable_is_expanded(&HashSet::from([200]), &variable));
    }

    #[test]
    fn watch_expressions_are_single_line_trimmed_and_bounded() {
        assert_eq!(
            validate_watch_expression("  counter + 1  "),
            Ok("counter + 1".to_owned())
        );
        assert!(validate_watch_expression(" \t ").is_err());
        assert!(validate_watch_expression("counter\n+ 1").is_err());
        assert!(validate_watch_expression(&"x".repeat(MAX_WATCH_EXPRESSION_BYTES + 1)).is_err());
    }

    #[test]
    fn stored_watches_are_deduplicated_and_capped() {
        let mut values = vec![
            " counter ".to_owned(),
            String::new(),
            "counter".to_owned(),
            "missing".to_owned(),
        ];
        values.extend((0..MAX_WATCHES + 8).map(|index| format!("value_{index}")));

        let normalized = normalize_watch_expressions(&values);

        assert_eq!(normalized.len(), MAX_WATCHES);
        assert_eq!(normalized[0], "counter");
        assert_eq!(normalized[1], "missing");
        assert_eq!(
            normalized
                .iter()
                .filter(|expression| expression.as_str() == "counter")
                .count(),
            1
        );
    }

    #[test]
    fn watch_responses_ignore_stale_requests_and_frames() {
        let mut watch = WatchEntry::new("counter".to_owned());
        watch.request_id = Some(7);
        watch.result = WatchResult::Pending;

        assert!(!watch.apply_response(6, Some(11), Some(11), "41".to_owned(), None, None,));
        assert!(!watch.apply_response(7, Some(12), Some(11), "40".to_owned(), None, None,));
        assert_eq!(watch.result, WatchResult::Pending);

        assert!(watch.apply_response(
            7,
            Some(11),
            Some(11),
            "42".to_owned(),
            Some("int".to_owned()),
            None,
        ));
        assert_eq!(
            watch.result,
            WatchResult::Value {
                text: "42".to_owned(),
                value_type: Some("int".to_owned()),
            }
        );

        watch.request_id = Some(8);
        watch.result = WatchResult::Pending;
        assert!(!watch.apply_response(7, Some(11), Some(11), "old".to_owned(), None, None,));
        assert!(watch.apply_response(
            8,
            Some(11),
            Some(11),
            String::new(),
            None,
            Some("name 'missing' is not defined".to_owned()),
        ));
        assert_eq!(
            watch.result,
            WatchResult::Error("name 'missing' is not defined".to_owned())
        );
    }

    #[test]
    fn debug_store_without_watches_remains_readable() {
        let store: StoredDebugState = serde_json::from_str(
            r#"{"selected":{"workspace":"Python"},"breakpoints":{"workspace":{}}}"#,
        )
        .expect("deserialize legacy debug state");

        assert!(store.watches.is_empty());
        assert_eq!(
            store.selected.get("workspace").map(String::as_str),
            Some("Python")
        );
    }
}
