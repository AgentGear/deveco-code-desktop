use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use deveco_agent::{AgentCommandInfo, AgentCommandRequest, AgentPrompt, DEFAULT_AGENT_MODE};
use rune::{FileDialogOptions, Key, KeyEvent, TextEdit, Tx};

use super::permission_policy::permission_policy_from_command_arg;
use super::{
    AgentItem, AgentPhase, AgentSessionPromptKind, AiForkPicker, AiInspectorTab, App,
    FilterSelection, WorkspaceMode, file_match_score,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AiSlashInvocation {
    pub(super) name: String,
    pub(super) arguments: String,
}

impl AiSlashInvocation {
    pub(super) fn display(&self) -> String {
        if self.arguments.is_empty() {
            format!("/{}", self.name)
        } else {
            format!("/{} {}", self.name, self.arguments)
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct AiCommandPending {
    pub(super) conversation_id: String,
    pub(super) request_message_id: String,
    pub(super) prompt: String,
    pub(super) saw_busy: bool,
    pub(super) saw_idle: bool,
    pub(super) accepted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AiLocalCommand {
    New,
    Sessions,
    Undo,
    Redo,
    Retry,
    Regenerate,
    Rename,
    Summary,
    Copy,
    Find,
    Status,
    Stop,
    Compact,
    Fork,
    Export,
    Workspace,
    Open,
    Init,
    Model,
    Permission,
    Connect,
    Settings,
    Build,
    Plan,
    Goal,
    Ask,
    Debug,
    Context,
    Changes,
    Tasks,
    Terminal,
    Preview,
    Library,
    Discover,
    Experts,
    Memory,
    Rules,
    Automations,
    Notifications,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AiLocalCommandSource {
    Prompt,
    InlinePopover,
    CommandMenu,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AiForkCandidate {
    pub(super) item_index: usize,
    pub(super) ordinal: usize,
    pub(super) preview: String,
    pub(super) context_count: usize,
    pub(super) image_count: usize,
    text: String,
}

pub(super) fn ai_fork_candidates(items: &[AgentItem], query: &str) -> Vec<AiForkCandidate> {
    let mut candidates = items
        .iter()
        .enumerate()
        .filter_map(|(item_index, item)| {
            let AgentItem::User {
                text,
                context,
                message_id,
                images,
            } = item
            else {
                return None;
            };
            let message_id = message_id.as_deref()?;
            if message_id.trim().is_empty() {
                return None;
            }
            Some(AiForkCandidate {
                item_index,
                ordinal: 0,
                preview: fork_prompt_preview(text),
                context_count: context.len(),
                image_count: images.len(),
                text: text.clone(),
            })
        })
        .collect::<Vec<_>>();
    for (index, candidate) in candidates.iter_mut().enumerate() {
        candidate.ordinal = index + 1;
    }
    candidates.reverse();
    let query = query.trim();
    if query.is_empty() {
        return candidates;
    }
    let mut ranked = candidates
        .into_iter()
        .filter_map(|candidate| {
            let haystack = format!("第 {} 条提问 {}", candidate.ordinal, candidate.text);
            file_match_score(query, &haystack, &candidate.preview, None)
                .map(|score| (score, candidate))
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|(left_score, left), (right_score, right)| {
        left_score
            .cmp(right_score)
            .then_with(|| right.ordinal.cmp(&left.ordinal))
    });
    ranked.into_iter().map(|(_, candidate)| candidate).collect()
}

fn fork_prompt_preview(text: &str) -> String {
    const MAX_CHARS: usize = 180;
    let mut collapsed = String::new();
    for part in text.split_whitespace() {
        if !collapsed.is_empty() {
            collapsed.push(' ');
        }
        collapsed.push_str(part);
    }
    if collapsed.is_empty() {
        return "（无文本内容）".to_owned();
    }
    if collapsed.chars().count() <= MAX_CHARS {
        return collapsed;
    }
    let mut preview = collapsed.chars().take(MAX_CHARS).collect::<String>();
    preview.push('…');
    preview
}

impl AiLocalCommand {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Sessions => "sessions",
            Self::Undo => "undo",
            Self::Redo => "redo",
            Self::Retry => "retry",
            Self::Regenerate => "regenerate",
            Self::Rename => "rename",
            Self::Summary => "summary",
            Self::Copy => "copy",
            Self::Find => "find",
            Self::Status => "status",
            Self::Stop => "stop",
            Self::Compact => "compact",
            Self::Fork => "fork",
            Self::Export => "export",
            Self::Workspace => "workspace",
            Self::Open => "open",
            Self::Init => "init",
            Self::Model => "model",
            Self::Permission => "permission",
            Self::Connect => "connect",
            Self::Settings => "settings",
            Self::Build => "build",
            Self::Plan => "plan",
            Self::Goal => "goal",
            Self::Ask => "ask",
            Self::Debug => "debug",
            Self::Context => "context",
            Self::Changes => "changes",
            Self::Tasks => "tasks",
            Self::Terminal => "terminal",
            Self::Preview => "preview",
            Self::Library => "library",
            Self::Discover => "discover",
            Self::Experts => "experts",
            Self::Memory => "memory",
            Self::Rules => "rules",
            Self::Automations => "automations",
            Self::Notifications => "notifications",
        }
    }

    const fn mode_name(self) -> Option<&'static str> {
        match self {
            Self::Build => Some("build"),
            Self::Plan => Some("plan"),
            Self::Goal => Some("goal"),
            Self::Ask => Some("ask"),
            Self::Debug => Some("debug"),
            _ => None,
        }
    }

    const fn accepts_arguments(self) -> bool {
        matches!(
            self,
            Self::Build
                | Self::Plan
                | Self::Goal
                | Self::Ask
                | Self::Debug
                | Self::Sessions
                | Self::Find
                | Self::Fork
                | Self::Workspace
                | Self::Open
                | Self::Init
                | Self::Model
                | Self::Permission
                | Self::Rename
                | Self::Copy
                | Self::Settings
                | Self::Library
                | Self::Discover
                | Self::Experts
        )
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "new" => Some(Self::New),
            "sessions" => Some(Self::Sessions),
            "undo" => Some(Self::Undo),
            "redo" => Some(Self::Redo),
            "retry" => Some(Self::Retry),
            "regenerate" | "regen" => Some(Self::Regenerate),
            "rename" => Some(Self::Rename),
            "summary" => Some(Self::Summary),
            "copy" => Some(Self::Copy),
            "find" => Some(Self::Find),
            "status" => Some(Self::Status),
            "stop" => Some(Self::Stop),
            "compact" | "summarize" => Some(Self::Compact),
            "fork" => Some(Self::Fork),
            "export" => Some(Self::Export),
            "workspace" => Some(Self::Workspace),
            "open" => Some(Self::Open),
            "init" => Some(Self::Init),
            "model" => Some(Self::Model),
            "permission" | "permissions" | "access" => Some(Self::Permission),
            "connect" => Some(Self::Connect),
            "settings" => Some(Self::Settings),
            "build" => Some(Self::Build),
            "plan" => Some(Self::Plan),
            "goal" => Some(Self::Goal),
            "ask" => Some(Self::Ask),
            "debug" => Some(Self::Debug),
            "context" => Some(Self::Context),
            "changes" => Some(Self::Changes),
            "tasks" => Some(Self::Tasks),
            "terminal" => Some(Self::Terminal),
            "preview" => Some(Self::Preview),
            "library" | "artifacts" => Some(Self::Library),
            "discover" | "templates" => Some(Self::Discover),
            "experts" | "agents" | "subagents" => Some(Self::Experts),
            "memory" => Some(Self::Memory),
            "rules" => Some(Self::Rules),
            "automations" => Some(Self::Automations),
            "notifications" => Some(Self::Notifications),
            _ => None,
        }
    }

    pub(super) fn from_command(command: &AgentCommandInfo) -> Option<Self> {
        if command.name.eq_ignore_ascii_case("goal") {
            return Some(Self::Goal);
        }
        if command.name.eq_ignore_ascii_case("debug") {
            return Some(Self::Debug);
        }
        command
            .source
            .eq_ignore_ascii_case("builtin")
            .then(|| Self::from_name(&command.name))
            .flatten()
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct AiCommandState {
    open: bool,
    query: String,
    start: usize,
    end: usize,
    selected: usize,
    candidates: Vec<AgentCommandInfo>,
    catalog_signature: u64,
    dismissed: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct AiCommandMenuState {
    open: bool,
    query: String,
    selected: usize,
    candidates: Vec<AgentCommandInfo>,
}

impl AiCommandMenuState {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn candidates(&self) -> &[AgentCommandInfo] {
        &self.candidates
    }

    pub(super) fn selected(&self) -> usize {
        self.selected
    }

    pub(super) fn query(&self) -> &str {
        &self.query
    }

    fn open(&mut self, commands: &[AgentCommandInfo]) {
        self.open = true;
        self.query.clear();
        self.selected = 0;
        self.candidates = filtered_commands(commands, "");
    }

    pub(super) fn close(&mut self) -> bool {
        let changed = self.open
            || !self.query.is_empty()
            || self.selected != 0
            || !self.candidates.is_empty();
        self.open = false;
        self.query.clear();
        self.selected = 0;
        self.candidates.clear();
        changed
    }

    fn refresh(&mut self, commands: &[AgentCommandInfo], query: &str) -> bool {
        if !self.open {
            return false;
        }
        let candidates = filtered_commands(commands, query);
        let query_changed = self.query != query;
        let selected = if query_changed {
            0
        } else {
            self.selected.min(candidates.len().saturating_sub(1))
        };
        let changed =
            self.query != query || self.selected != selected || self.candidates != candidates;
        self.query = query.to_owned();
        self.selected = selected;
        self.candidates = candidates;
        changed
    }

    fn move_selection(&mut self, delta: isize) {
        if self.candidates.is_empty() {
            self.selected = 0;
            return;
        }
        let length = self.candidates.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(length) as usize;
    }
}

impl AiCommandState {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn candidates(&self) -> &[AgentCommandInfo] {
        &self.candidates
    }

    pub(super) fn selected(&self) -> usize {
        self.selected
    }

    pub(super) fn query(&self) -> &str {
        &self.query
    }

    fn hide_open(&mut self) -> bool {
        let changed = self.open
            || !self.query.is_empty()
            || !self.candidates.is_empty()
            || self.selected != 0;
        self.open = false;
        self.query.clear();
        self.start = 0;
        self.end = 0;
        self.selected = 0;
        self.candidates.clear();
        self.catalog_signature = 0;
        changed
    }

    pub(super) fn close(&mut self) -> bool {
        let mut changed = self.hide_open();
        if self.dismissed.take().is_some() {
            changed = true;
        }
        changed
    }

    fn dismiss(&mut self, signature: u64) -> bool {
        let mut changed = self.hide_open();
        if self.dismissed != Some(signature) {
            self.dismissed = Some(signature);
            changed = true;
        }
        changed
    }

    fn move_selection(&mut self, delta: isize) {
        if self.candidates.is_empty() {
            self.selected = 0;
            return;
        }
        let length = self.candidates.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(length) as usize;
    }
}

pub(super) fn parse_slash_invocation(
    prompt: &str,
    commands: &[AgentCommandInfo],
) -> Option<AiSlashInvocation> {
    let prompt = prompt.trim();
    let rest = prompt.strip_prefix('/')?;
    let name_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = &rest[..name_end];
    let canonical = canonical_slash_name(name);
    let known = commands
        .iter()
        .any(|command| command.name == name || command.name == canonical);
    if name.is_empty() || !known {
        return None;
    }
    Some(AiSlashInvocation {
        name: name.to_owned(),
        arguments: rest[name_end..].trim().to_owned(),
    })
}

pub(super) fn canonical_slash_name(name: &str) -> &str {
    match name {
        "summarize" => "compact",
        "artifacts" => "library",
        "templates" => "discover",
        "agents" | "subagents" => "experts",
        "regen" => "regenerate",
        _ => name,
    }
}

pub(super) fn local_slash_command(
    invocation: &AiSlashInvocation,
    commands: &[AgentCommandInfo],
) -> Option<AiLocalCommand> {
    if let Some(command) = commands
        .iter()
        .find(|command| command.name == invocation.name)
    {
        return AiLocalCommand::from_command(command);
    }
    let name = canonical_slash_name(&invocation.name);
    if name == invocation.name {
        return None;
    }
    commands
        .iter()
        .find(|command| command.name == name)
        .and_then(AiLocalCommand::from_command)
}

pub(super) fn is_local_slash_command(command: &AgentCommandInfo) -> bool {
    AiLocalCommand::from_command(command).is_some()
}

/// Resolves a restored composer draft that is just a bare mode slash command.
///
/// Mode switches are immediate commands, but older builds left their text in
/// the composer (for example `/goal `). Restoring such a draft must not show a
/// literal command with the default Build badge, so return the mode to select
/// together with an empty prompt.
/// Normalizes a composer's bare mode token so full-width IME input such as
/// `／goal` or `ＧＯＡＬ` triggers the same mode switch as ASCII `/goal`.
fn normalize_mode_command_spelling(prompt: &str) -> String {
    prompt
        .trim()
        .chars()
        .map(|ch| match ch {
            '／' => '/',
            'Ａ'..='Ｚ' | 'ａ'..='ｚ' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            _ => ch,
        })
        .collect::<String>()
        .to_ascii_lowercase()
}

pub(super) fn restore_mode_command_draft(prompt: &str) -> (String, Option<&'static str>) {
    let normalized = normalize_mode_command_spelling(prompt);
    let mode = normalized.strip_prefix('/').and_then(|name| match name {
        "build" => Some("build"),
        "plan" => Some("plan"),
        "ask" => Some("ask"),
        "goal" => Some("goal"),
        "debug" => Some("debug"),
        _ => None,
    });
    match mode {
        Some(mode) => (String::new(), Some(mode)),
        None => (prompt.to_owned(), None),
    }
}

/// Matches a composer that holds only a bare mode command such as `/goal`.
///
/// Typing `/goal`, `/plan`, `/ask` or `/build` should switch modes at once and
/// show the mode chip (the green Goal crosshair for example) instead of leaving
/// the literal slash command in the text area until Enter is pressed.
pub(super) fn bare_mode_local_command(prompt: &str) -> Option<AiLocalCommand> {
    let normalized = normalize_mode_command_spelling(prompt);
    let name = normalized.strip_prefix('/')?;
    if name.is_empty() || name.chars().any(char::is_whitespace) {
        return None;
    }
    match AiLocalCommand::from_name(name)? {
        local @ (AiLocalCommand::Build
        | AiLocalCommand::Plan
        | AiLocalCommand::Goal
        | AiLocalCommand::Ask
        | AiLocalCommand::Debug) => Some(local),
        _ => None,
    }
}

fn builtin_command(name: &str, description: &str) -> AgentCommandInfo {
    AgentCommandInfo {
        name: name.to_owned(),
        description: description.to_owned(),
        source: "builtin".to_owned(),
        agent: None,
        model: None,
        subtask: false,
        goal_loop: false,
        hints: Vec::new(),
    }
}

fn init_project_rules_prompt(existing: bool, extra: &str) -> String {
    let action = if existing {
        "检查并更新当前工作区根目录下已有的 `AGENTS.md`"
    } else {
        "分析当前工作区，并在工作区根目录创建 `AGENTS.md`"
    };
    let mut prompt = format!(
        "请{action}，把它整理成后续 AI 会话可自动加载的项目规则。\n\n\
         要求：\n\
         1. 先读取项目结构、依赖清单、构建与测试配置以及现有文档，只记录能从仓库中核实的事实。\n\
         2. 覆盖项目概览、目录职责、构建 / 运行 / 测试 / 格式化的真实命令、代码约定、关键约束与常见修改流程。\n\
         3. 不要编造不存在的脚本或工具；对不确定的内容明确标注或省略。\n\
         4. 保持简洁、可执行，使用清晰的 Markdown 标题与列表，便于后续会话直接遵循。\n\
         5. 完成写入后，用一两句话总结新增或修改的内容。"
    );
    if existing {
        prompt.push_str(
            "\n\n该文件已经存在：请先完整阅读现有内容，保留仍然正确的约定，只更新过时或缺失的部分，避免无谓重写。",
        );
    }
    let extra = extra.trim();
    if !extra.is_empty() {
        prompt.push_str("\n\n用户补充要求：");
        prompt.push_str(extra);
    }
    prompt
}

pub(super) fn ensure_builtin_agent_commands(
    commands: Vec<AgentCommandInfo>,
) -> Vec<AgentCommandInfo> {
    let commands = commands
        .into_iter()
        .filter(|command| {
            let source = command.source.trim();
            !command.name.eq_ignore_ascii_case("mcp")
                && !command.name.eq_ignore_ascii_case("skills")
                && !source.eq_ignore_ascii_case("mcp")
                && !source.eq_ignore_ascii_case("skill")
        })
        .collect::<Vec<_>>();
    let builtins = [
        ("goal", "切换到 Goal 模式：多轮推进目标并验证交付结果"),
        ("plan", "切换到 Plan 模式：禁止编辑文件，专注拆解需求与方案"),
        ("ask", "切换到 Ask 模式：只读问答与检索，不修改文件"),
        (
            "build",
            "切换到 Build 模式：默认执行模式，可编辑文件并调用工具",
        ),
        (
            "debug",
            "切换到 Debug 模式：用运行时证据定位并验证 ArkTS / 鸿蒙问题；/debug clear 退出",
        ),
        ("new", "新建对话：保留当前会话并开启干净的上下文"),
        (
            "sessions",
            "搜索并切换历史会话；可附带关键词直接筛选标题、内容或工作区",
        ),
        (
            "fork",
            "从历史提问创建独立会话分支，继续探索而不影响当前会话；可附带关键词筛选",
        ),
        ("undo", "回退到最后一条提问之前，并把原提问放回输入框"),
        ("redo", "恢复最近回退的消息与文件状态"),
        (
            "retry",
            "按原消息标识重试上一条请求，保留上下文与图片且不重复创建消息",
        ),
        (
            "regenerate",
            "回退最后一条已完成回复，并使用原提问、上下文与图片重新生成",
        ),
        (
            "rename",
            "重命名当前会话；/rename 新标题 直接修改，空参数打开重命名弹层",
        ),
        ("summary", "打开或收起当前会话摘要"),
        (
            "copy",
            "复制最后一条助手回复；/copy prompt 复制最后一条提问",
        ),
        (
            "find",
            "在当前会话中查找消息、思考、工具输出与任务计划；可附带关键词直接定位",
        ),
        (
            "status",
            "查看会话与远端 ID、运行阶段、上下文用量、队列及任务统计",
        ),
        ("stop", "中止当前运行中的 Agent 任务或上下文压缩"),
        (
            "compact",
            "压缩当前会话上下文，保留关键信息与后续计划（别名 /summarize）",
        ),
        ("export", "导出当前会话为 Markdown，并在编辑器中打开"),
        ("workspace", "切换 AI 会话所在的工作区；可附带名称筛选"),
        ("open", "打开当前工作区内的文件；可附带相对路径直接定位"),
        (
            "init",
            "让 AI 分析工作区并创建或更新项目级 AGENTS.md 规则；可附带补充要求",
        ),
        ("model", "选择当前会话使用的模型；可附带名称筛选"),
        ("context", "打开上下文检查器，管理随消息发送的内容"),
        ("changes", "打开变更审阅，查看 AI 对文件的改动"),
        ("tasks", "打开后台任务检查器"),
        ("terminal", "打开 AI 检查器中的终端"),
        ("preview", "打开浏览器与本地预览"),
        (
            "library",
            "打开 AI 资料库：汇总并筛选 DevEco Code 写入、修改与审阅过的文件；可附带关键词直接搜索",
        ),
        (
            "discover",
            "打开发现：浏览可即用的 Agent 工作流模板；可附带关键词直接筛选，点击后只填入输入框",
        ),
        (
            "experts",
            "打开专家：浏览专家团与子 Agent；可附带关键词直接筛选，点击立即召唤后只填入输入框",
        ),
        (
            "permission",
            "管理当前会话权限：/permission 打开选择器，或 request / smart / full 直接切换",
        ),
        ("settings", "打开完整设置页；可附带关键词直接搜索设置"),
        ("connect", "重新连接 deveco-code 服务"),
        ("memory", "管理工作区记忆"),
        ("rules", "查看项目规则 AGENTS.md"),
        ("automations", "管理定时任务"),
        ("notifications", "打开通知中心"),
    ];
    let mut ensured = Vec::with_capacity(commands.len() + builtins.len());
    for (name, description) in builtins {
        ensured.push(
            commands
                .iter()
                .find(|command| command.name == name)
                .cloned()
                .map(|mut command| {
                    if let Some(localized) =
                        localized_server_command_description(&command.name, &command.description)
                    {
                        command.description = localized;
                    }
                    command
                })
                .unwrap_or_else(|| builtin_command(name, description)),
        );
    }
    for mut command in commands {
        if !builtins.iter().any(|(name, _)| *name == command.name) {
            if let Some(localized) =
                localized_server_command_description(&command.name, &command.description)
            {
                command.description = localized;
            }
            ensured.push(command);
        }
    }
    ensured
}

fn localized_server_command_description(name: &str, description: &str) -> Option<String> {
    let lowered = description.trim().to_ascii_lowercase();
    let localized = match name.trim().to_ascii_lowercase().as_str() {
        "debug" if lowered.starts_with("debug arkts issues with runtime evidence") => {
            "切换到 Debug 模式：用运行时证据定位并验证 ArkTS / 鸿蒙问题；/debug clear 退出"
        }
        "init" if lowered == "guided agents.md setup" => "引导完成 AGENTS.md 项目规则配置",
        "review" if lowered.starts_with("review changes [commit|branch|pr]") => {
            "审查改动，可指定 commit / branch / pr，默认审查未提交改动"
        }
        "reload-skills"
            if lowered
                .starts_with("re-scan skill directories so new or changed skills take effect") =>
        {
            "重新扫描技能目录，让新增或修改的技能立即生效"
        }
        "explore" if lowered.starts_with("run the explore subagent") => {
            "让 explore 子 Agent 探索并回答问题"
        }
        "general" if lowered.starts_with("run the general subagent") => {
            "让 general 子 Agent 处理指定任务"
        }
        _ => return None,
    };
    Some(localized.to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AiCommandSection {
    Mode,
    Session,
    Workspace,
    Extend,
    Server,
}

impl AiCommandSection {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Mode => "模式",
            Self::Session => "会话",
            Self::Workspace => "工具与视图",
            Self::Extend => "设置与扩展",
            Self::Server => "服务端命令",
        }
    }
}

pub(super) fn command_section(command: &AgentCommandInfo) -> AiCommandSection {
    match AiLocalCommand::from_name(&command.name) {
        Some(
            AiLocalCommand::Build
            | AiLocalCommand::Plan
            | AiLocalCommand::Goal
            | AiLocalCommand::Ask
            | AiLocalCommand::Debug,
        ) => AiCommandSection::Mode,
        Some(
            AiLocalCommand::New
            | AiLocalCommand::Sessions
            | AiLocalCommand::Fork
            | AiLocalCommand::Undo
            | AiLocalCommand::Redo
            | AiLocalCommand::Retry
            | AiLocalCommand::Regenerate
            | AiLocalCommand::Rename
            | AiLocalCommand::Summary
            | AiLocalCommand::Copy
            | AiLocalCommand::Find
            | AiLocalCommand::Status
            | AiLocalCommand::Stop
            | AiLocalCommand::Compact
            | AiLocalCommand::Export,
        ) => AiCommandSection::Session,
        Some(
            AiLocalCommand::Workspace
            | AiLocalCommand::Open
            | AiLocalCommand::Init
            | AiLocalCommand::Model
            | AiLocalCommand::Context
            | AiLocalCommand::Changes
            | AiLocalCommand::Tasks
            | AiLocalCommand::Terminal
            | AiLocalCommand::Preview
            | AiLocalCommand::Library
            | AiLocalCommand::Discover
            | AiLocalCommand::Experts,
        ) => AiCommandSection::Workspace,
        Some(_) => AiCommandSection::Extend,
        None => AiCommandSection::Server,
    }
}

pub(super) fn command_mode_name(command: &AgentCommandInfo) -> Option<&'static str> {
    AiLocalCommand::from_command(command).and_then(AiLocalCommand::mode_name)
}

impl App {
    pub(super) fn start_init_project_rules_prompt(&mut self, extra: &str, tx: &mut Tx) {
        if self.ai_local_command_busy() {
            self.notice = Some("当前任务正在运行；请先停止或等待完成后再初始化项目规则".to_owned());
            tx.focus("ai-prompt", true);
            return;
        }
        if self.workspace.is_none() {
            self.notice = Some("请先打开工作区，再让 AI 生成项目规则".to_owned());
            tx.focus("ai-prompt", true);
            return;
        }
        if self.block_local_ai_request() {
            tx.focus("ai-prompt", true);
            return;
        }
        let has_existing_turn = self.active_conversation.is_some()
            && (!self.agent_items.is_empty() || !self.agent_todos.is_empty());
        if has_existing_turn {
            self.new_chat(None);
        }
        self.refresh_project_rules();
        let existing = self
            .workspace_root()
            .is_some_and(|root| root.join("AGENTS.md").is_file());
        let extra = extra.trim();
        let mut message = init_project_rules_prompt(existing, extra);
        let mut context = Vec::new();
        if let Some((block, rule_count)) = self.project_rules_prompt_block() {
            message.push_str(&block);
            context.push(format!("项目规则 ×{rule_count}"));
        }
        if let Some((block, memory_count)) = self.workspace_memory_prompt_block() {
            message.push_str(&block);
            context.push(format!("工作区记忆 ×{memory_count}"));
        }
        if let Some((block, skill_count)) = self.workspace_skills_prompt_block() {
            message.push_str(&block);
            context.push(format!("技能 ×{skill_count}"));
        }
        let request = AgentPrompt::new(message);
        let display_prompt = if extra.is_empty() {
            "/init".to_owned()
        } else {
            format!("/init {extra}")
        };
        self.clear_agent_composer_after_send(&display_prompt);
        self.send_agent_prompt_now(display_prompt, request, context, Vec::new());
        self.notice = Some("正在分析工作区并生成 AGENTS.md…".to_owned());
        tx.focus("ai-prompt", true);
        tx.animated();
    }

    /// Commits a composer that contains only a bare mode command (`/goal`,
    /// `/plan`, `/ask` or `/build`) as soon as it is typed.
    ///
    /// Typing a mode token should switch modes right away and show the mode
    /// chip instead of leaving the literal slash command in the text area.
    pub(super) fn commit_bare_mode_token(&mut self, tx: &mut Tx) -> bool {
        if self.workspace_mode != WorkspaceMode::Ai || self.ai_local_command_busy() {
            return false;
        }
        let Some(local) = bare_mode_local_command(&self.agent_prompt.text) else {
            return false;
        };
        let Some(mode) = local.mode_name() else {
            return false;
        };
        if !mode.eq_ignore_ascii_case("goal")
            && !mode.eq_ignore_ascii_case("debug")
            && !mode.eq_ignore_ascii_case(DEFAULT_AGENT_MODE)
            && !self.agent_modes.is_empty()
            && !self
                .agent_modes
                .iter()
                .any(|known| known.name.eq_ignore_ascii_case(mode))
        {
            return false;
        }
        self.execute_local_ai_command(local, "", AiLocalCommandSource::Prompt, tx);
        true
    }

    pub(super) fn execute_local_ai_command(
        &mut self,
        command: AiLocalCommand,
        arguments: &str,
        source: AiLocalCommandSource,
        tx: &mut Tx,
    ) {
        self.cancel_voice_input();
        let arguments = arguments.trim();
        let consumed_prompt = source != AiLocalCommandSource::CommandMenu;
        if let Some(mode) = command.mode_name() {
            if self.ai_local_command_busy() {
                self.notice =
                    Some("当前任务正在运行；模式切换会在本轮结束后可用，草稿已保留".to_owned());
                tx.focus("ai-prompt", true);
                return;
            }
            let debug_mode = mode.eq_ignore_ascii_case("debug");
            if debug_mode {
                let sub = arguments.to_ascii_lowercase();
                if sub == "clear" || sub == "status" {
                    // /debug clear 与 /debug status 是服务端子命令：前者退出调试并恢复进入前的模式，
                    // 后者只回显当前调试状态，都不切换本地模式。
                    if sub == "clear" {
                        self.agent_debug_pending_enter = None;
                    }
                    let invocation = AiSlashInvocation {
                        name: "debug".to_owned(),
                        arguments: sub,
                    };
                    self.record_ai_prompt_history(&invocation.display());
                    self.send_agent_command(invocation);
                    if source == AiLocalCommandSource::Prompt {
                        tx.focus("ai-prompt", true);
                        tx.animated();
                    }
                    return;
                }
            }
            let goal_mode = mode.eq_ignore_ascii_case("goal");
            if !goal_mode
                && !debug_mode
                && !self.agent_modes.is_empty()
                && !self.agent_modes.iter().any(|known| known.name == mode)
            {
                self.notice = Some(format!(
                    "当前 Agent 不支持 {} 模式",
                    super::ai_mode::agent_mode_label(mode)
                ));
                tx.focus("ai-prompt", true);
                return;
            }
            if !arguments.is_empty()
                && source == AiLocalCommandSource::Prompt
                && self.block_local_ai_request()
            {
                tx.focus("ai-prompt", true);
                return;
            }
            let displayed_before = super::ai_mode::effective_agent_mode_name(self);
            let clear_goal_to_build =
                super::mode_command_clears_goal(mode, &displayed_before, self.agent_goal.is_some());
            self.select_agent_mode(mode);
            super::ai_mode::reveal_welcome_scene(self, tx);
            self.close_ai_prompt_reference_popovers();
            self.reset_ai_prompt_history();
            if consumed_prompt {
                self.composer_undo = None;
            }
            if arguments.is_empty() {
                if consumed_prompt {
                    self.agent_prompt.replace_text("");
                    self.persist_active_agent_draft();
                }
                if clear_goal_to_build {
                    self.clear_agent_goal();
                } else {
                    let effective = super::ai_mode::effective_agent_mode_name(self);
                    self.notice = Some(super::agent_mode_switch_notice(
                        &super::ai_mode::agent_mode_label(&effective),
                    ));
                }
                if debug_mode {
                    if displayed_before.eq_ignore_ascii_case("debug") {
                        // 已在 Debug 模式时，裸 /debug 等价于查看调试状态。
                        let invocation = AiSlashInvocation {
                            name: "debug".to_owned(),
                            arguments: "status".to_owned(),
                        };
                        self.record_ai_prompt_history(&invocation.display());
                        self.send_agent_command(invocation);
                        self.notice = Some("正在查询调试状态…".to_owned());
                    } else {
                        self.agent_debug_pending_enter = self.active_conversation.clone();
                        self.notice = Some(
                            "已切换到 Debug 模式；描述要排查的现象后发送，或输入 /debug <现象>。"
                                .to_owned(),
                        );
                    }
                }
                tx.focus("ai-prompt", true);
                tx.animated();
                return;
            }
            if clear_goal_to_build {
                self.clear_agent_goal();
            }
            if goal_mode {
                if self.block_local_ai_request() {
                    tx.focus("ai-prompt", true);
                    return;
                }
                if self.start_goal_loop(arguments, Some(arguments)) {
                    tx.focus("ai-prompt", true);
                    tx.animated();
                    return;
                }
            }
            if debug_mode {
                let invocation = AiSlashInvocation {
                    name: "debug".to_owned(),
                    arguments: arguments.to_owned(),
                };
                let display = invocation.display();
                self.agent_debug_pending_enter = None;
                self.record_ai_prompt_history(&display);
                self.send_agent_command_with_display(invocation, Some(display));
                self.notice = Some("正在进入 Debug 模式…".to_owned());
                tx.focus("ai-prompt", true);
                tx.animated();
                return;
            }
            self.agent_prompt.replace_text(arguments);
            if source == AiLocalCommandSource::Prompt {
                self.send_prompt(tx);
            } else {
                self.notice = Some(format!(
                    "{}，继续编辑后发送",
                    super::agent_mode_switch_notice(&super::ai_mode::agent_mode_label(mode))
                ));
                tx.focus("ai-prompt", true);
                tx.animated();
            }
            return;
        }

        if !command.accepts_arguments() && !arguments.is_empty() {
            self.notice = Some(format!("/{} 不接受参数", command.name()));
            tx.focus("ai-prompt", true);
            tx.animated();
            return;
        }
        if command == AiLocalCommand::Stop && self.agent_phase != AgentPhase::Busy {
            self.notice = Some("当前没有正在运行的任务".to_owned());
            tx.focus("ai-prompt", true);
            tx.animated();
            return;
        }

        if matches!(
            command,
            AiLocalCommand::New | AiLocalCommand::Connect | AiLocalCommand::Init
        ) && self.ai_local_command_busy()
        {
            self.notice = Some(match command {
                AiLocalCommand::New => {
                    "当前任务正在运行；请先停止或等待完成后再新建对话".to_owned()
                }
                AiLocalCommand::Connect => {
                    "当前任务正在运行；请等待完成后再重新连接服务".to_owned()
                }
                AiLocalCommand::Init => {
                    "当前任务正在运行；请先停止或等待完成后再初始化项目规则".to_owned()
                }
                _ => String::new(),
            });
            tx.focus("ai-prompt", true);
            return;
        }
        if command == AiLocalCommand::Fork {
            if self.agent_fork_pending.is_some() {
                self.notice = Some("已有会话分支正在创建".to_owned());
                tx.focus("ai-prompt", true);
                return;
            }
            if self.ai_local_command_busy() {
                self.notice = Some("请等待当前响应完成后再创建会话分支".to_owned());
                tx.focus("ai-prompt", true);
                return;
            }
            let connected = self.active_conversation.is_some()
                && (self.agent_session.is_some()
                    || self
                        .active_conversation
                        .as_deref()
                        .and_then(|id| self.agent_sessions.find(id))
                        .and_then(|conversation| conversation.remote_session_id.as_ref())
                        .is_some());
            if !connected {
                self.notice = Some("当前会话尚未连接到 deveco-code，无法创建分支".to_owned());
                tx.focus("ai-prompt", true);
                return;
            }
            if !self.agent_items.iter().any(|item| {
                matches!(
                    item,
                    AgentItem::User {
                        message_id: Some(message_id),
                        ..
                    } if !message_id.trim().is_empty()
                )
            }) {
                self.notice = Some("当前会话还没有可分叉的提问".to_owned());
                tx.focus("ai-prompt", true);
                return;
            }
        }
        if matches!(command, AiLocalCommand::Undo | AiLocalCommand::Redo)
            && let Some(reason) = self.agent_revert_block_reason()
        {
            self.notice = Some(reason.to_owned());
            tx.focus("ai-prompt", true);
            return;
        }
        if command == AiLocalCommand::Compact && self.block_local_ai_request() {
            tx.focus("ai-prompt", true);
            return;
        }
        if command == AiLocalCommand::Permission
            && !arguments.is_empty()
            && permission_policy_from_command_arg(arguments).is_none()
        {
            self.notice = Some(
                "权限模式应为 request（请求批准）/ smart（帮我批准）/ full（完全访问）".to_owned(),
            );
            tx.focus("ai-prompt", true);
            return;
        }
        if command == AiLocalCommand::Open && !arguments.is_empty() {
            let relative = PathBuf::from(trim_matching_quotes(arguments));
            if !super::is_safe_workspace_relative_path(&relative) {
                self.notice =
                    Some("请使用当前工作区内的相对路径，例如 /open src/main.rs".to_owned());
                tx.focus("ai-prompt", true);
                return;
            }
        }

        self.close_ai_prompt_reference_popovers();
        self.reset_ai_prompt_history();
        if consumed_prompt && command != AiLocalCommand::Compact {
            self.agent_prompt.replace_text("");
            self.composer_undo = None;
            self.persist_active_agent_draft();
        }

        match command {
            AiLocalCommand::New => self.new_chat(Some(tx)),
            AiLocalCommand::Sessions => {
                self.open_palette(super::PaletteMode::Sessions, tx);
                let query = trim_matching_quotes(arguments);
                if !query.is_empty()
                    && let Some(palette) = self.palette.as_mut()
                {
                    palette.query.replace_text(query);
                    let end = palette.query.text.len();
                    palette.query.set_selection(end, end);
                    self.sync_palette_selection();
                }
                self.notice = Some(if query.is_empty() {
                    "搜索并切换会话".to_owned()
                } else {
                    format!("按“{query}”搜索会话")
                });
                tx.animated();
            }
            AiLocalCommand::Undo => {
                let target =
                    self.agent_items.iter().enumerate().rev().find_map(
                        |(index, item)| match item {
                            AgentItem::User {
                                message_id: Some(message_id),
                                ..
                            } if !message_id.trim().is_empty() => Some(index),
                            _ => None,
                        },
                    );
                if let Some(index) = target {
                    self.request_agent_rewind(index);
                } else {
                    self.notice = Some("当前没有可回退的提问".to_owned());
                    tx.focus("ai-prompt", true);
                }
            }
            AiLocalCommand::Redo => self.request_agent_restore_all("ai-prompt"),
            AiLocalCommand::Retry => {
                if self.ai_local_command_busy() {
                    self.notice = Some("当前任务正在运行；请先停止或等待完成后再重试".to_owned());
                } else {
                    self.retry_last_prompt();
                }
                tx.focus("ai-prompt", true);
                tx.animated();
            }
            AiLocalCommand::Regenerate => {
                self.request_agent_regenerate();
                tx.focus("ai-prompt", true);
                tx.animated();
            }
            AiLocalCommand::Rename => {
                if arguments.is_empty() {
                    self.open_active_agent_session_prompt(AgentSessionPromptKind::Rename, tx);
                } else {
                    let result = self
                        .active_agent_conversation_id()
                        .ok_or_else(|| "当前没有可重命名的会话".to_owned())
                        .and_then(|conversation_id| {
                            self.rename_agent_session(&conversation_id, arguments)
                        });
                    match result {
                        Ok(title) => {
                            self.notice = Some(format!("已将会话重命名为 {title}"));
                            tx.focus("ai-prompt", true);
                            tx.animated();
                        }
                        Err(message) => {
                            self.notice = Some(message);
                            tx.focus("ai-prompt", true);
                        }
                    }
                }
            }
            AiLocalCommand::Summary => {
                if self.active_conversation.is_none() {
                    self.notice = Some("当前没有可查看摘要的会话".to_owned());
                    tx.focus("ai-prompt", true);
                } else {
                    self.toggle_ai_summary(tx);
                    self.notice = Some(if self.ai_summary_open {
                        "已打开当前会话摘要".to_owned()
                    } else {
                        "已收起当前会话摘要".to_owned()
                    });
                    tx.focus("ai-prompt", true);
                }
            }
            AiLocalCommand::Copy => {
                let target = arguments.trim().to_ascii_lowercase();
                let copy_prompt = matches!(target.as_str(), "prompt" | "question");
                let copy_reply = matches!(target.as_str(), "" | "reply" | "answer");
                if !copy_prompt && !copy_reply {
                    self.notice = Some(
                        "用法：/copy 复制最后一条回复，/copy prompt 复制最后一条提问".to_owned(),
                    );
                    tx.focus("ai-prompt", true);
                    return;
                }
                let text = if self.workspace_mode == WorkspaceMode::Ai {
                    if copy_prompt {
                        super::ai_mode::last_user_prompt_text(self)
                    } else {
                        super::ai_mode::last_assistant_reply_text(self)
                    }
                } else {
                    None
                };
                match text {
                    Some(text) => {
                        tx.copy(text);
                        self.notice = Some(
                            if copy_prompt {
                                "已复制最后一条提问"
                            } else {
                                "已复制最后一条回复"
                            }
                            .to_owned(),
                        );
                    }
                    None => {
                        self.notice = Some(
                            if copy_prompt {
                                "当前会话还没有可复制的提问"
                            } else {
                                "当前会话还没有可复制的助手回复"
                            }
                            .to_owned(),
                        );
                    }
                }
                tx.focus("ai-prompt", true);
            }
            AiLocalCommand::Find => {
                if self.workspace_mode != WorkspaceMode::Ai || self.active_conversation.is_none() {
                    self.notice = Some("请先进入一个 AI 会话再查找".to_owned());
                    tx.focus("ai-prompt", true);
                    return;
                }
                self.open_ai_find(tx);
                let query = trim_matching_quotes(arguments);
                if query.is_empty() {
                    self.notice = Some("在当前会话中查找".to_owned());
                } else {
                    self.ai_find.query.replace_text(query);
                    let end = self.ai_find.query.text.len();
                    self.ai_find.query.set_selection(end, end);
                    self.ai_find_query_changed(tx);
                    let count = self.ai_find_view().len();
                    self.notice = Some(if count == 0 {
                        format!("当前会话中没有找到“{query}”")
                    } else {
                        format!("在当前会话中找到 {count} 处“{query}”")
                    });
                }
                tx.animated();
            }
            AiLocalCommand::Status => {
                self.open_ai_inspector(AiInspectorTab::Context, tx);
                tx.scroll_into_view_in("ai-context-scroll", "ai-session-status");
                self.notice = Some("已打开会话状态与上下文用量".to_owned());
                tx.animated();
            }
            AiLocalCommand::Stop => {
                self.abort_agent();
                tx.focus("ai-prompt", true);
                tx.animated();
            }
            AiLocalCommand::Compact => {
                self.send_compaction_request(consumed_prompt);
                if self.agent_compaction_pending.is_none() {
                    tx.focus("ai-prompt", true);
                }
            }
            AiLocalCommand::Fork => self.open_ai_fork_picker(arguments, tx),
            AiLocalCommand::Export => {
                self.export_active_conversation_markdown(tx);
                if self.workspace_mode == WorkspaceMode::Ai {
                    tx.focus("ai-prompt", true);
                }
            }
            AiLocalCommand::Workspace => {
                self.open_ai_workspace_switcher(tx);
                if !arguments.is_empty() {
                    self.ai_workspace_switcher_search.replace_text(arguments);
                }
                tx.focus("ai-workspace-switcher-search", true);
                self.notice = Some(if arguments.is_empty() {
                    "选择工作区".to_owned()
                } else {
                    format!("按“{arguments}”筛选工作区")
                });
                tx.animated();
            }
            AiLocalCommand::Open => {
                if arguments.is_empty() {
                    self.open_ai_workspace_file_dialog(tx);
                } else {
                    let relative = PathBuf::from(trim_matching_quotes(arguments));
                    if !self.open_ai_file_in_inspector(relative, tx) {
                        tx.focus("ai-prompt", true);
                    }
                }
            }
            AiLocalCommand::Init => {
                self.start_init_project_rules_prompt(arguments, tx);
            }
            AiLocalCommand::Model => {
                self.open_model_picker(tx);
                if !arguments.is_empty()
                    && let Some(picker) = self.model_picker.as_mut()
                {
                    picker.query.replace_text(arguments);
                }
                self.refresh_model_picker_filter();
                self.sync_model_picker_selection();
                tx.scroll_into_view_in("ai-model-picker-scroll", "ai-model-picker-0");
                tx.focus("ai-model-query", true);
                self.notice = Some(if arguments.is_empty() {
                    "选择当前会话使用的模型".to_owned()
                } else {
                    format!("按“{arguments}”筛选模型")
                });
                tx.animated();
            }
            AiLocalCommand::Permission => {
                if let Some(policy) = permission_policy_from_command_arg(arguments) {
                    if self.active_composer_permission_policy() == policy {
                        self.ai_permission_popover_open = false;
                        self.notice = Some(format!("当前会话已使用“{}”权限模式", policy.label()));
                        self.focus_ai_composer_or_recovery(tx);
                    } else {
                        self.set_permission_policy(policy, tx);
                    }
                } else if arguments.is_empty() {
                    self.open_permission_policy_picker(tx);
                    self.notice = Some("选择当前会话的权限模式".to_owned());
                }
            }
            AiLocalCommand::Connect => {
                self.connect_agent();
                self.notice = Some("正在重新连接 deveco-code 服务…".to_owned());
                tx.focus("ai-prompt", true);
            }
            AiLocalCommand::Settings => {
                if self.settings_open {
                    self.reset_settings_search();
                } else {
                    self.open_settings(tx);
                }
                if !arguments.is_empty() {
                    self.settings_find.query.replace_text(arguments);
                    self.settings_find.selected = 0;
                }
                self.focus_settings_search(tx);
                self.notice = Some(if arguments.is_empty() {
                    "已打开设置".to_owned()
                } else {
                    format!("设置中搜索“{arguments}”")
                });
            }
            AiLocalCommand::Build
            | AiLocalCommand::Plan
            | AiLocalCommand::Goal
            | AiLocalCommand::Ask
            | AiLocalCommand::Debug => {}
            AiLocalCommand::Context => self.open_ai_inspector(AiInspectorTab::Context, tx),
            AiLocalCommand::Changes => self.open_ai_inspector(AiInspectorTab::Changes, tx),
            AiLocalCommand::Tasks => self.open_ai_inspector(AiInspectorTab::Tasks, tx),
            AiLocalCommand::Terminal => self.open_ai_inspector(AiInspectorTab::Terminal, tx),
            AiLocalCommand::Preview => self.open_ai_inspector(AiInspectorTab::Browser, tx),
            AiLocalCommand::Library => {
                self.open_ai_library_page(tx);
                let query = trim_matching_quotes(arguments);
                if !query.is_empty() {
                    self.ai_library_search.replace_text(query);
                    let end = self.ai_library_search.text.len();
                    self.ai_library_search.set_selection(end, end);
                }
                self.notice = Some(if query.is_empty() {
                    "已打开 AI 资料库".to_owned()
                } else {
                    format!("在 AI 资料库中搜索“{query}”")
                });
                tx.focus("ai-library-search-input", true);
                tx.animated();
            }
            AiLocalCommand::Discover => {
                self.open_ai_discover_page(tx);
                let query = trim_matching_quotes(arguments);
                if !query.is_empty() {
                    self.ai_discover_search.replace_text(query);
                    let end = self.ai_discover_search.text.len();
                    self.ai_discover_search.set_selection(end, end);
                }
                self.notice = Some(if query.is_empty() {
                    "已打开 Agent 工作流发现".to_owned()
                } else {
                    format!("在发现中搜索“{query}”")
                });
                tx.focus("ai-discover-search-input", true);
                tx.animated();
            }
            AiLocalCommand::Experts => {
                self.open_ai_experts_page(tx);
                let query = trim_matching_quotes(arguments);
                if !query.is_empty() {
                    self.ai_experts_search.replace_text(query);
                    let end = self.ai_experts_search.text.len();
                    self.ai_experts_search.set_selection(end, end);
                }
                self.notice = Some(if query.is_empty() {
                    "已打开专家".to_owned()
                } else {
                    format!("在专家中搜索“{query}”")
                });
                tx.focus("ai-experts-search-input", true);
                tx.animated();
            }
            AiLocalCommand::Memory => {
                self.open_ai_memory_popover(tx);
                self.notice = Some("已打开工作区记忆".to_owned());
                tx.focus("ai-prompt", true);
            }
            AiLocalCommand::Rules => {
                self.open_ai_project_rules_popover(tx);
                self.notice = Some("已打开项目规则".to_owned());
                tx.focus("ai-prompt", true);
            }
            AiLocalCommand::Automations => {
                self.open_ai_automations_popover(tx);
                self.notice = Some("已打开定时任务".to_owned());
                tx.focus("ai-prompt", true);
            }
            AiLocalCommand::Notifications => {
                self.open_ai_notifications_center(tx);
                self.notice = Some("已打开通知中心".to_owned());
                tx.focus("ai-prompt", true);
            }
        }
    }

    pub(super) fn ai_fork_picker_candidates(&self) -> Vec<AiForkCandidate> {
        let query = self
            .ai_fork_picker
            .as_ref()
            .map_or("", |picker| picker.query.text.as_str());
        ai_fork_candidates(&self.agent_items, query)
    }

    fn open_ai_fork_picker(&mut self, query: &str, tx: &mut Tx) {
        let query = query.trim();
        self.ai_sidebar_overlay = false;
        self.ai_sidebar_more_open = false;
        self.ai_summary_open = false;
        self.ai_fork_picker = Some(AiForkPicker {
            query: TextEdit::new(query),
            selection: FilterSelection::default(),
        });
        self.sync_ai_fork_picker_selection();
        tx.focus("ai-fork-query", true);
        self.notice = Some(if query.is_empty() {
            "选择要分叉的提问：默认选中最新一条，可继续输入筛选".to_owned()
        } else {
            format!("按“{query}”筛选可分支的提问")
        });
        tx.animated();
    }

    pub(super) fn close_ai_fork_picker(&mut self, tx: &mut Tx) {
        self.ai_fork_picker = None;
        tx.focus("ai-prompt", true);
        tx.animated();
    }

    pub(super) fn sync_ai_fork_picker_selection(&mut self) -> usize {
        let count = self.ai_fork_picker_candidates().len();
        let Some(picker) = self.ai_fork_picker.as_mut() else {
            return 0;
        };
        picker.selection.sync(&picker.query.text, count)
    }

    pub(super) fn move_ai_fork_picker_selection(&mut self, key: &Key, tx: &mut Tx) -> usize {
        let count = self.ai_fork_picker_candidates().len();
        let Some(picker) = self.ai_fork_picker.as_mut() else {
            return 0;
        };
        let selected =
            super::move_filter_selection(&mut picker.selection, &picker.query.text, count, key);
        if count > 0 {
            tx.scroll_into_view_in(
                "ai-fork-picker-scroll",
                format!("ai-fork-picker-{selected}"),
            );
        }
        selected
    }

    pub(super) fn choose_ai_fork_candidate(&mut self, index: usize, tx: &mut Tx) {
        let Some(candidate) = self.ai_fork_picker_candidates().get(index).cloned() else {
            tx.focus("ai-fork-query", true);
            return;
        };
        self.ai_fork_picker = None;
        self.fork_agent_message(candidate.item_index);
        tx.focus("ai-prompt", true);
        tx.animated();
    }

    pub(super) fn ai_local_command_busy(&self) -> bool {
        self.agent_phase == AgentPhase::Busy
            || self.agent_command_pending.is_some()
            || self.agent_compaction_pending.is_some()
    }

    fn block_local_ai_request(&mut self) -> bool {
        if self.block_ai_send_without_workspace() {
            return true;
        }
        if self
            .agreement
            .as_ref()
            .is_some_and(|agreement| !agreement.accepted)
        {
            self.notice = Some("请先确认 deveco-code 服务协议".to_owned());
            return true;
        }
        if self.agent_revert_pending.is_some() {
            self.notice = Some("请等待回退操作完成后再继续".to_owned());
            return true;
        }
        false
    }

    fn open_ai_workspace_file_dialog(&mut self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "打开工作区文件".to_owned(),
            directory: self.workspace_root().map(Path::to_path_buf).or_else(|| {
                self.recent_projects
                    .first()
                    .map(|project| project.path.clone())
            }),
            message: Some("仅可打开当前工作区内的文件；使用 /workspace 切换工作区".to_owned()),
            ..FileDialogOptions::default()
        };
        tx.open_file(options, |s: &mut App, result, tx| match result {
            Ok(Some(path)) => s.open_ai_picked_workspace_file(path, tx),
            Ok(None) => {}
            Err(error) => {
                s.notice = Some(format!("无法打开文件选择器：{error}"));
                s.focus_ai_composer_or_recovery(tx);
            }
        });
    }

    fn open_ai_picked_workspace_file(&mut self, path: PathBuf, tx: &mut Tx) {
        let path = match fs::canonicalize(&path) {
            Ok(path) => path,
            Err(error) => {
                self.notice = Some(format!("无法打开文件 {}：{error}", path.display()));
                self.focus_ai_composer_or_recovery(tx);
                return;
            }
        };
        if !path.is_file() {
            self.notice = Some(format!("不是可打开的文件：{}", path.display()));
            self.focus_ai_composer_or_recovery(tx);
            return;
        }
        let Some(root) = self
            .workspace_root()
            .and_then(|root| fs::canonicalize(root).ok())
        else {
            self.notice = Some("请先打开工作区，再打开文件".to_owned());
            self.focus_ai_composer_or_recovery(tx);
            return;
        };
        let Ok(relative) = path.strip_prefix(&root) else {
            self.notice =
                Some("只能打开当前工作区内的文件；请先用 /workspace 切换工作区".to_owned());
            self.focus_ai_composer_or_recovery(tx);
            return;
        };
        if relative.as_os_str().is_empty()
            || !self.open_ai_file_in_inspector(relative.to_path_buf(), tx)
        {
            self.focus_ai_composer_or_recovery(tx);
        }
    }

    pub(super) fn sync_ai_commands(&mut self) -> bool {
        if self.workspace_mode != WorkspaceMode::Ai {
            return self.ai_commands.close();
        }
        let Some((start, end, query)) =
            command_trigger(&self.agent_prompt.text, self.agent_prompt.focus)
        else {
            return self.ai_commands.close();
        };
        let catalog_signature = command_catalog_signature(&self.agent_commands);
        let signature = command_signature(
            &self.agent_prompt.text,
            self.agent_prompt.focus,
            start,
            end,
            &query,
            catalog_signature,
        );
        if self.ai_commands.dismissed == Some(signature) {
            return self.ai_commands.hide_open();
        }
        let query_changed = !self.ai_commands.open
            || self.ai_commands.start != start
            || self.ai_commands.end != end
            || self.ai_commands.query != query;
        let catalog_changed = self.ai_commands.catalog_signature != catalog_signature;
        if !query_changed && !catalog_changed {
            return false;
        }
        let candidates = filtered_commands(&self.agent_commands, &query);
        let selected = if query_changed {
            0
        } else {
            self.ai_commands
                .selected
                .min(candidates.len().saturating_sub(1))
        };
        let changed = !self.ai_commands.open
            || self.ai_commands.query != query
            || self.ai_commands.start != start
            || self.ai_commands.end != end
            || self.ai_commands.selected != selected
            || self.ai_commands.candidates != candidates
            || catalog_changed;
        self.ai_commands.open = true;
        self.ai_commands.query = query;
        self.ai_commands.start = start;
        self.ai_commands.end = end;
        self.ai_commands.selected = selected;
        self.ai_commands.candidates = candidates;
        self.ai_commands.catalog_signature = catalog_signature;
        if self.ai_commands.dismissed.take().is_some() {
            return true;
        }
        changed
    }

    pub(super) fn handle_ai_command_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        self.sync_ai_commands();
        if !self.ai_commands.open {
            return false;
        }
        let plain = !event.mods.cmd && !event.mods.ctrl && !event.mods.alt && !event.mods.shift;
        match event.key {
            Key::Escape => {
                self.dismiss_current_command();
                true
            }
            Key::Up if plain && !self.ai_commands.candidates.is_empty() => {
                self.ai_commands.move_selection(-1);
                self.reveal_selected_command(tx);
                true
            }
            Key::Down if plain && !self.ai_commands.candidates.is_empty() => {
                self.ai_commands.move_selection(1);
                self.reveal_selected_command(tx);
                true
            }
            Key::Enter | Key::Tab if plain => {
                if self.ai_commands.candidates.is_empty() {
                    self.dismiss_current_command();
                    false
                } else {
                    self.accept_ai_command(self.ai_commands.selected, tx);
                    tx.animated();
                    true
                }
            }
            _ => false,
        }
    }

    pub(super) fn open_ai_command_menu(&mut self, tx: &mut Tx) {
        self.close_ai_prompt_reference_popovers();
        self.reset_ai_prompt_history();
        if self.agent_prompt.text.is_empty() {
            self.agent_prompt.replace_text("/");
            self.agent_prompt.set_caret(1);
            self.sync_ai_commands();
            self.ai_suggestions_focus_grace = true;
            tx.focus("ai-prompt", true);
        } else {
            self.ai_command_menu.open(&self.agent_commands);
            self.ai_command_menu_query.replace_text("");
            tx.focus("ai-command-menu-search", true);
        }
        tx.animated();
    }

    pub(super) fn refresh_ai_command_menu(&mut self) {
        let query = self.ai_command_menu_query.text.clone();
        self.ai_command_menu.refresh(&self.agent_commands, &query);
    }

    pub(super) fn dismiss_ai_command_suggestions(&mut self) -> bool {
        if !self.ai_commands.is_open() {
            return false;
        }
        self.dismiss_current_command();
        true
    }

    pub(super) fn handle_ai_command_menu_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.ai_command_menu.is_open() {
            return false;
        }
        let plain = !event.mods.cmd && !event.mods.ctrl && !event.mods.alt && !event.mods.shift;
        match event.key {
            Key::Escape => {
                self.close_ai_command_menu(tx);
                true
            }
            Key::Up if plain && !self.ai_command_menu.candidates.is_empty() => {
                self.ai_command_menu.move_selection(-1);
                self.reveal_selected_command_menu(tx);
                true
            }
            Key::Down if plain && !self.ai_command_menu.candidates.is_empty() => {
                self.ai_command_menu.move_selection(1);
                self.reveal_selected_command_menu(tx);
                true
            }
            Key::Enter | Key::Tab if plain => {
                if self.ai_command_menu.candidates.is_empty() {
                    self.close_ai_command_menu(tx);
                } else {
                    self.accept_ai_command_menu(self.ai_command_menu.selected, tx);
                }
                true
            }
            Key::Backspace if plain && self.ai_command_menu_query.text.is_empty() => {
                self.close_ai_command_menu(tx);
                true
            }
            _ => false,
        }
    }

    pub(super) fn accept_ai_command_menu(&mut self, index: usize, tx: &mut Tx) {
        let Some(command) = self.ai_command_menu.candidates.get(index).cloned() else {
            return;
        };
        self.ai_command_menu.close();
        self.ai_command_menu_query.replace_text("");
        if let Some(local) = AiLocalCommand::from_command(&command) {
            self.execute_local_ai_command(local, "", AiLocalCommandSource::CommandMenu, tx);
            return;
        }
        self.insert_ai_slash_command_reference(command.name, tx);
    }

    fn close_ai_command_menu(&mut self, tx: &mut Tx) {
        self.ai_command_menu.close();
        self.ai_command_menu_query.replace_text("");
        tx.focus("ai-prompt", true);
        tx.animated();
    }

    fn reveal_selected_command_menu(&mut self, tx: &mut Tx) {
        if self.ai_command_menu.candidates.is_empty() {
            return;
        }
        tx.scroll_into_view_in(
            "ai-command-menu-scroll",
            format!("ai-command-menu-{}", self.ai_command_menu.selected),
        );
        tx.animated();
    }

    pub(super) fn accept_ai_command(&mut self, index: usize, tx: &mut Tx) {
        self.sync_ai_commands();
        if !self.ai_commands.open {
            return;
        }
        let Some(command) = self.ai_commands.candidates.get(index).cloned() else {
            return;
        };
        let arguments = self
            .agent_prompt
            .text
            .get(self.ai_commands.end..)
            .unwrap_or("")
            .trim()
            .to_owned();
        if let Some(local) = AiLocalCommand::from_command(&command) {
            self.execute_local_ai_command(
                local,
                &arguments,
                AiLocalCommandSource::InlinePopover,
                tx,
            );
            return;
        }
        replace_command_token(
            &mut self.agent_prompt,
            self.ai_commands.start,
            self.ai_commands.end,
            &command.name,
        );
        self.ai_commands.close();
    }

    pub(super) fn insert_ai_slash_command_reference(&mut self, name: String, tx: &mut Tx) {
        let name = name.trim().trim_start_matches('/').trim();
        if name.is_empty() {
            return;
        }
        let preserved_draft = apply_slash_command_reference(&mut self.agent_prompt, name);
        self.close_ai_prompt_reference_popovers();
        self.reset_ai_prompt_history();
        self.notice = Some(if preserved_draft {
            format!("已把 /{name} 放到输入框开头，并保留当前草稿作为参数")
        } else {
            format!("已插入 /{name}，继续补充参数后发送")
        });
        tx.focus("ai-prompt", true);
        tx.animated();
    }

    pub(super) fn goal_loop_command_name(&self) -> Option<String> {
        self.agent_commands
            .iter()
            .find(|command| command.goal_loop && command.name.eq_ignore_ascii_case("goal"))
            .or_else(|| self.agent_commands.iter().find(|command| command.goal_loop))
            .map(|command| command.name.clone())
    }

    pub(super) fn start_goal_loop(
        &mut self,
        objective: &str,
        display_prompt: Option<&str>,
    ) -> bool {
        let objective = objective.trim();
        if objective.is_empty() {
            return false;
        }
        let Some(name) = self.goal_loop_command_name() else {
            return false;
        };
        let invocation = AiSlashInvocation {
            name,
            arguments: objective.to_owned(),
        };
        let history_prompt = display_prompt
            .map(str::trim)
            .filter(|prompt| !prompt.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| invocation.display());
        self.clear_agent_composer_after_send(&history_prompt);
        self.send_agent_command_with_display(invocation, display_prompt.map(str::to_owned));
        true
    }

    pub(super) fn send_agent_command(&mut self, invocation: AiSlashInvocation) {
        self.send_agent_command_with_display(invocation, None);
    }

    /// 在 Debug 模式下发送的第一条说明按 `/debug <现象>` 命令提交：服务端据此写入
    /// `metadata.deveco_debug` 并进入粘性调试状态，后面的消息由服务端持续路由给调试 Agent。
    pub(super) fn start_debug_session(&mut self, condition: &str) -> bool {
        let condition = condition.trim();
        if condition.is_empty() {
            return false;
        }
        if !self
            .agent_commands
            .iter()
            .any(|command| command.name.eq_ignore_ascii_case("debug"))
        {
            return false;
        }
        match (
            self.active_conversation.as_deref(),
            self.agent_debug_pending_enter.as_deref(),
        ) {
            (Some(conversation_id), Some(pending)) if conversation_id == pending => {}
            _ => return false,
        }
        self.agent_debug_pending_enter = None;
        self.clear_agent_composer_after_send(condition);
        self.send_agent_command_with_display(
            AiSlashInvocation {
                name: "debug".to_owned(),
                arguments: condition.to_owned(),
            },
            Some(condition.to_owned()),
        );
        self.notice = Some("正在进入 Debug 模式…".to_owned());
        true
    }

    /// 从模式胶囊等界面控件触发服务端命令时使用：保留输入框草稿、上下文附件和撤销条，
    /// 也不向对话流插入一条用户消息，只发送命令本身。
    pub(super) fn send_agent_command_preserving_draft(&mut self, invocation: AiSlashInvocation) {
        self.send_agent_command_inner(invocation, None, true);
    }

    fn send_agent_command_with_display(
        &mut self,
        invocation: AiSlashInvocation,
        display_prompt: Option<String>,
    ) {
        self.send_agent_command_inner(invocation, display_prompt, false);
    }

    fn send_agent_command_inner(
        &mut self,
        invocation: AiSlashInvocation,
        display_prompt: Option<String>,
        preserve_draft: bool,
    ) {
        self.ensure_active_agent_conversation();
        let Some(conversation_id) = self.active_conversation.clone() else {
            return;
        };
        let goal_display = display_prompt
            .map(|prompt| prompt.trim().to_owned())
            .filter(|prompt| !prompt.is_empty());
        let prompt = goal_display.clone().unwrap_or_else(|| invocation.display());
        let mut request = AgentCommandRequest::new(invocation.name.clone(), invocation.arguments);
        request.assign_fresh_message_id();
        let request_message_id = request.message_id.clone().unwrap_or_default();

        self.prune_agent_reverted_tail_before_send();
        self.finalize_pending_agent_changes();
        self.capture_agent_change_baseline();
        if !preserve_draft {
            self.agent_prompt.replace_text("");
            self.reset_ai_prompt_history();
        }
        self.ai_mentions.close();
        self.ai_commands.close();
        if !preserve_draft {
            self.agent_items.push(AgentItem::User {
                text: prompt.clone(),
                context: Vec::new(),
                message_id: Some(request_message_id.clone()),
                images: Vec::new(),
            });
            self.bump_ai_transcript_revision();
            self.composer_undo = None;
            self.ai_context.clear();
        }
        if let Some(conversation) = self
            .active_conversation
            .as_deref()
            .and_then(|id| self.agent_sessions.find_mut(id))
        {
            if !preserve_draft {
                conversation.apply_prompt_title(&prompt);
            }
            conversation.updated_at = super::agent_sessions::unix_now();
        }
        self.last_agent_request = None;
        self.agent_command_pending = Some(AiCommandPending {
            conversation_id: conversation_id.clone(),
            request_message_id,
            prompt,
            saw_busy: false,
            saw_idle: false,
            accepted: false,
        });
        self.agent.send_command(conversation_id, request);
        self.agent_phase = AgentPhase::Busy;
        self.notice = Some(if goal_display.is_some() {
            "正在启动目标循环…".to_owned()
        } else {
            format!("正在执行 /{}…", invocation.name)
        });
        self.sync_active_conversation(true);
    }

    pub(super) fn send_compaction_request(&mut self, clear_prompt: bool) {
        if self.agent_compaction_queued.is_some() {
            self.notice = Some("已安排在任务结束后压缩上下文".to_owned());
            return;
        }
        if self.agent_compaction_pending.is_some() {
            self.notice = Some("当前会话正在压缩上下文".to_owned());
            return;
        }
        if self.agent_revert_pending.is_some() {
            self.notice = Some("请等待回退操作完成后再压缩上下文".to_owned());
            return;
        }
        let Some(session_id) = self
            .agent_session
            .clone()
            .filter(|session_id| !session_id.trim().is_empty())
        else {
            self.notice = Some("当前会话还没有可压缩的服务端上下文".to_owned());
            return;
        };
        let Some(conversation_id) = self.active_conversation.clone() else {
            self.notice = Some("当前没有可压缩的会话".to_owned());
            return;
        };
        if self.agent_items.is_empty() {
            self.notice = Some("当前会话为空，无需压缩上下文".to_owned());
            return;
        }
        if self.agent_items.iter().any(|item| {
            matches!(
                item,
                AgentItem::Compaction { status, .. } if status == "running"
            )
        }) {
            self.notice = Some("当前会话正在压缩上下文".to_owned());
            return;
        }
        if clear_prompt {
            self.agent_prompt.replace_text("");
        }
        self.reset_ai_prompt_history();
        self.ai_mentions.close();
        self.ai_commands.close();
        self.ai_command_menu.close();
        self.ai_command_menu_query.replace_text("");
        self.ai_context_menu_open = false;
        self.ai_permission_popover_open = false;
        self.ai_group_popover_open = false;
        self.close_ai_workspace_switcher();
        self.ai_model_variant_popover_open = false;
        self.cancel_voice_input();
        let pending = super::AgentCompactionPending {
            conversation_id,
            session_id: session_id.clone(),
        };
        if self.agent_phase == AgentPhase::Busy || self.agent_command_pending.is_some() {
            self.agent_compaction_queued = Some(pending);
            self.notice = Some("已安排在当前任务完成后压缩上下文".to_owned());
            self.sync_active_conversation(true);
            return;
        }
        self.agent_compaction_pending = Some(pending);
        self.agent_phase = AgentPhase::Busy;
        self.agent.compact_session(session_id);
        self.notice = Some("正在压缩当前会话上下文…".to_owned());
        self.sync_active_conversation(true);
    }

    pub(super) fn cancel_queued_compaction(&mut self) {
        if self.agent_compaction_queued.take().is_some() {
            self.notice = Some("已取消任务结束后的上下文压缩".to_owned());
        }
    }

    pub(super) fn mark_agent_command_busy(&mut self) {
        if let Some(pending) = self.agent_command_pending.as_mut() {
            pending.saw_busy = true;
        }
    }

    pub(super) fn mark_agent_command_idle(&mut self) -> bool {
        let Some(pending) = self.agent_command_pending.as_mut() else {
            return false;
        };
        pending.saw_idle = true;
        let accepted = pending.accepted;
        if accepted {
            self.agent_command_pending = None;
        }
        accepted
    }

    pub(super) fn apply_agent_command_accepted(
        &mut self,
        conversation_id: String,
        request_message_id: Option<String>,
        message_id: Option<String>,
    ) {
        let Some(pending) = self.agent_command_pending.as_ref() else {
            return;
        };
        if pending.conversation_id != conversation_id
            || request_message_id.as_deref() != Some(pending.request_message_id.as_str())
            || self.active_conversation.as_deref() != Some(conversation_id.as_str())
        {
            return;
        }
        if let Some(message_id) = message_id {
            for item in &mut self.agent_items {
                if let AgentItem::User {
                    message_id: item_id,
                    ..
                } = item
                    && item_id.as_deref() == Some(pending.request_message_id.as_str())
                {
                    *item_id = Some(message_id);
                    break;
                }
            }
        }
        let remains_busy = pending.saw_busy && !pending.saw_idle;
        if remains_busy {
            if let Some(pending) = self.agent_command_pending.as_mut() {
                pending.accepted = true;
            }
        } else {
            self.agent_command_pending = None;
            self.finish_agent_command_turn();
        }
        self.sync_active_conversation(true);
    }

    pub(super) fn apply_agent_command_failed(
        &mut self,
        conversation_id: String,
        request_message_id: Option<String>,
        message: String,
    ) {
        let Some(pending) = self.agent_command_pending.as_ref() else {
            return;
        };
        if pending.conversation_id != conversation_id
            || request_message_id.as_deref() != Some(pending.request_message_id.as_str())
            || self.active_conversation.as_deref() != Some(conversation_id.as_str())
        {
            return;
        }
        let Some(pending) = self.agent_command_pending.take() else {
            return;
        };
        self.remove_ai_prompt_history_entry(&pending.prompt);
        self.reset_ai_image_viewer();
        self.agent_items.retain(|item| {
            !matches!(
                item,
                AgentItem::User {
                    message_id: Some(message_id),
                    ..
                } if message_id == &pending.request_message_id
            )
        });
        self.retain_valid_agent_feedback();
        self.bump_ai_transcript_revision();
        let restored = self.agent_prompt.text.is_empty();
        if restored {
            self.agent_prompt.replace_text(pending.prompt);
            self.reset_ai_prompt_history();
        }
        self.ai_mentions.close();
        if restored {
            self.dismiss_current_command();
        } else {
            self.ai_commands.close();
        }
        self.agent_phase = AgentPhase::Ready;
        self.refresh_workspace();
        self.finish_agent_change_review();
        self.pending_agent_focus = Some(super::AgentInteractionFocus::PromptQuiet);
        self.push_output(format!("[agent] {message}"));
        self.notice = Some(message);
        self.sync_active_conversation(true);
    }

    fn finish_agent_command_turn(&mut self) {
        self.agent_phase = AgentPhase::Ready;
        for item in &mut self.agent_items {
            match item {
                AgentItem::Assistant { streaming, .. } | AgentItem::Reasoning { streaming, .. } => {
                    *streaming = false
                }
                _ => {}
            }
        }
        self.refresh_workspace();
        self.finish_agent_change_review();
        self.agent.refresh_mentions();
        self.dispatch_next_queued_prompt();
    }

    fn reveal_selected_command(&self, tx: &mut Tx) {
        if self.ai_commands.candidates.is_empty() {
            return;
        }
        tx.scroll_into_view_in(
            "ai-slash-scroll",
            format!("ai-slash-{}", self.ai_commands.selected),
        );
        tx.animated();
    }

    fn dismiss_current_command(&mut self) {
        let Some((start, end, query)) =
            command_trigger(&self.agent_prompt.text, self.agent_prompt.focus)
        else {
            self.ai_commands.close();
            return;
        };
        let signature = command_signature(
            &self.agent_prompt.text,
            self.agent_prompt.focus,
            start,
            end,
            &query,
            command_catalog_signature(&self.agent_commands),
        );
        self.ai_commands.dismiss(signature);
    }
}

pub(super) fn command_source_label(source: &str) -> &'static str {
    match source.trim().to_ascii_lowercase().as_str() {
        "builtin" => "内置",
        "command" => "命令",
        "mcp" => "MCP",
        "skill" => "技能",
        _ => "自定义",
    }
}

pub(super) fn command_badge_label(command: &AgentCommandInfo) -> &'static str {
    if is_local_slash_command(command) {
        return "立即执行";
    }
    if command.goal_loop {
        return "目标循环";
    }
    match command.source.trim().to_ascii_lowercase().as_str() {
        "command" => "服务端",
        "mcp" => "MCP",
        "skill" => "技能",
        _ => "自定义",
    }
}

pub(super) fn goal_loop_usage_notice(name: &str) -> String {
    let usage = if name == "goal" {
        "把目标写清楚，例如：/goal 为当前工作区补齐回归测试并全部通过".to_owned()
    } else {
        format!("/{name} <目标描述>")
    };
    format!("/{name} 需要目标描述才能启动目标循环。{usage}")
}

fn command_trigger(text: &str, focus: usize) -> Option<(usize, usize, String)> {
    if !text.starts_with('/') {
        return None;
    }
    let token_end = text.find(char::is_whitespace).unwrap_or(text.len());
    let focus = floor_char_boundary(text, focus.min(text.len()));
    if focus == 0 || focus > token_end {
        return None;
    }
    Some((0, token_end, text[1..focus].to_owned()))
}

fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn trim_matching_quotes(value: &str) -> &str {
    let value = value.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner.trim();
        }
    }
    value
}

fn replace_command_token(edit: &mut TextEdit, start: usize, end: usize, name: &str) {
    let end = end.min(edit.text.len());
    if start > end || !edit.text.is_char_boundary(start) || !edit.text.is_char_boundary(end) {
        return;
    }
    let needs_space = edit.text[end..]
        .chars()
        .next()
        .is_none_or(|character| !character.is_whitespace());
    let replacement = format!("/{name}{}", if needs_space { " " } else { "" });
    edit.set_selection(start, end);
    edit.insert(&replacement);
}

fn apply_slash_command_reference(edit: &mut TextEdit, name: &str) -> bool {
    let text = edit.text.clone();
    let leading_end = text.find(char::is_whitespace).unwrap_or(text.len());
    if text.starts_with('/') && leading_end > 1 {
        replace_command_token(edit, 0, leading_end, name);
        return false;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "/" {
        edit.replace_text(format!("/{name} "));
        return false;
    }
    let draft = text.trim_start().to_owned();
    edit.replace_text(format!("/{name} {draft}"));
    edit.set_caret(1 + name.len() + 1);
    true
}

fn command_signature(
    text: &str,
    focus: usize,
    start: usize,
    end: usize,
    query: &str,
    catalog_signature: u64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    focus.hash(&mut hasher);
    start.hash(&mut hasher);
    end.hash(&mut hasher);
    query.hash(&mut hasher);
    catalog_signature.hash(&mut hasher);
    hasher.finish()
}

fn command_catalog_signature(commands: &[AgentCommandInfo]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for command in commands {
        command.name.hash(&mut hasher);
        command.description.hash(&mut hasher);
        command.source.hash(&mut hasher);
        command.agent.hash(&mut hasher);
        command.model.hash(&mut hasher);
        command.subtask.hash(&mut hasher);
        command.hints.hash(&mut hasher);
    }
    hasher.finish()
}

fn filtered_commands(commands: &[AgentCommandInfo], query: &str) -> Vec<AgentCommandInfo> {
    if query.trim().is_empty() {
        return commands
            .iter()
            .filter(|command| !command_hidden_from_menu(command))
            .cloned()
            .collect();
    }
    let mut ranked = commands
        .iter()
        .enumerate()
        .filter_map(|(order, command)| {
            command_match_score(query, command).map(|score| (score, order, command.clone()))
        })
        .collect::<Vec<_>>();
    ranked.sort_by(
        |(left_score, left_order, left), (right_score, right_order, right)| {
            left_score
                .cmp(right_score)
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
                .then_with(|| left_order.cmp(right_order))
        },
    );
    ranked.into_iter().map(|(_, _, command)| command).collect()
}

fn command_hidden_from_menu(command: &AgentCommandInfo) -> bool {
    matches!(
        AiLocalCommand::from_command(command),
        Some(AiLocalCommand::Build)
    )
}

fn command_match_score(query: &str, command: &AgentCommandInfo) -> Option<i32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let name = command.name.to_lowercase();
    if name == query {
        return Some(0);
    }
    if name.starts_with(&query) {
        return Some(8);
    }
    if name.contains(&query) {
        return Some(16);
    }
    let details = format!(
        "{name} {} {} {}",
        command.description.to_lowercase(),
        command.source.to_lowercase(),
        command.hints.join(" ").to_lowercase()
    );
    file_match_score(&query, &details, &name, None).map(|score| score + 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str, description: &str, source: &str) -> AgentCommandInfo {
        AgentCommandInfo {
            name: name.to_owned(),
            description: description.to_owned(),
            source: source.to_owned(),
            agent: None,
            model: None,
            subtask: false,
            goal_loop: false,
            hints: Vec::new(),
        }
    }

    #[test]
    fn trigger_obeys_the_first_token_and_caret_position() {
        assert_eq!(command_trigger("/rev", 4), Some((0, 4, "rev".to_owned())));
        assert_eq!(
            command_trigger("/review HEAD~1", 6),
            Some((0, 7, "revie".to_owned()))
        );
        assert_eq!(
            command_trigger("/review HEAD~1", 7),
            Some((0, 7, "review".to_owned()))
        );
        assert_eq!(command_trigger("/review HEAD~1", 8), None);
        assert_eq!(command_trigger(" /review", 8), None);
        assert_eq!(command_trigger("说明 /review", 10), None);
        assert_eq!(command_trigger("/", 1), Some((0, 1, String::new())));
    }

    #[test]
    fn parses_only_known_commands_and_preserves_arguments() {
        let commands = vec![
            command("review", "review changes", "command"),
            command("init", "initialize project", "command"),
        ];
        assert_eq!(
            parse_slash_invocation("/review HEAD~1  --strict", &commands),
            Some(AiSlashInvocation {
                name: "review".to_owned(),
                arguments: "HEAD~1  --strict".to_owned(),
            })
        );
        assert_eq!(
            parse_slash_invocation("/init", &commands),
            Some(AiSlashInvocation {
                name: "init".to_owned(),
                arguments: String::new(),
            })
        );
        assert_eq!(parse_slash_invocation("/unknown value", &commands), None);
        assert_eq!(parse_slash_invocation("please /review", &commands), None);
    }

    #[test]
    fn filtering_prioritizes_exact_and_prefix_names_before_descriptions() {
        let commands = vec![
            command("deploy", "deploy the application", "mcp"),
            command("review", "review changes", "command"),
            command("review-pr", "review a pull request", "command"),
        ];
        assert_eq!(
            filtered_commands(&commands, "")
                .into_iter()
                .map(|command| command.name)
                .collect::<Vec<_>>(),
            vec!["deploy", "review", "review-pr"]
        );
        let names = filtered_commands(&commands, "rev")
            .into_iter()
            .map(|command| command.name)
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["review", "review-pr"]);
        let described = filtered_commands(&commands, "application");
        assert_eq!(described[0].name, "deploy");
    }

    #[test]
    fn plus_command_menu_filters_and_keeps_selection_in_bounds() {
        let commands = vec![
            command("review", "review changes", "command"),
            command("init", "initialize project", "command"),
            command("review-pr", "review a pull request", "command"),
        ];
        let mut menu = AiCommandMenuState::default();
        menu.open(&commands);
        assert!(menu.is_open());
        assert_eq!(menu.candidates().len(), 3);
        assert!(menu.refresh(&commands, "review"));
        assert_eq!(menu.selected(), 0);
        assert_eq!(
            menu.candidates()
                .iter()
                .map(|command| command.name.as_str())
                .collect::<Vec<_>>(),
            vec!["review", "review-pr"]
        );
        menu.move_selection(1);
        assert_eq!(menu.selected(), 1);
        menu.move_selection(1);
        assert_eq!(menu.selected(), 0);
        assert!(menu.refresh(&commands, "missing"));
        assert!(menu.candidates().is_empty());
        assert_eq!(menu.selected(), 0);
        assert!(menu.close());
        assert!(!menu.is_open());
    }

    #[test]
    fn accepting_a_command_replaces_the_token_and_keeps_one_separator() {
        let mut edit = TextEdit::new("/rev");
        replace_command_token(&mut edit, 0, 4, "review");
        assert_eq!(edit.text, "/review ");
        assert_eq!(edit.focus, "/review ".len());

        let mut edit = TextEdit::new("/rev HEAD~1");
        replace_command_token(&mut edit, 0, 4, "review");
        assert_eq!(edit.text, "/review HEAD~1");
        assert_eq!(edit.focus, "/review".len());
    }

    #[test]
    fn inserting_a_command_reference_keeps_drafts_as_arguments() {
        let mut edit = TextEdit::new("");
        assert!(!apply_slash_command_reference(&mut edit, "review"));
        assert_eq!(edit.text, "/review ");
        assert_eq!(edit.focus, edit.text.len());

        let mut edit = TextEdit::new("/re");
        assert!(!apply_slash_command_reference(&mut edit, "review"));
        assert_eq!(edit.text, "/review ");

        let mut edit = TextEdit::new("/re HEAD~1");
        assert!(!apply_slash_command_reference(&mut edit, "review"));
        assert_eq!(edit.text, "/review HEAD~1");

        let mut edit = TextEdit::new("修复登录按钮");
        assert!(apply_slash_command_reference(&mut edit, "review"));
        assert_eq!(edit.text, "/review 修复登录按钮");
        assert_eq!(edit.focus, "/review ".len());
    }

    #[test]
    fn builtin_commands_are_injected_in_stable_order_without_duplicates() {
        let commands = ensure_builtin_agent_commands(vec![
            command("review", "review changes", "command"),
            command("mcp", "custom mcp", "command"),
            command("skills", "custom skills", "command"),
            command("deploy", "deploy the application", "mcp"),
            command("lint", "run lints", "skill"),
        ]);
        assert_eq!(
            commands
                .iter()
                .map(|command| command.name.as_str())
                .collect::<Vec<_>>(),
            vec![
                "goal",
                "plan",
                "ask",
                "build",
                "debug",
                "new",
                "sessions",
                "fork",
                "undo",
                "redo",
                "retry",
                "regenerate",
                "rename",
                "summary",
                "copy",
                "find",
                "status",
                "stop",
                "compact",
                "export",
                "workspace",
                "open",
                "init",
                "model",
                "context",
                "changes",
                "tasks",
                "terminal",
                "preview",
                "library",
                "discover",
                "experts",
                "permission",
                "settings",
                "connect",
                "memory",
                "rules",
                "automations",
                "notifications",
                "review",
            ]
        );
        assert!(
            commands
                .iter()
                .all(|command| command.source == "builtin" || command.name == "review")
        );
        assert!(
            commands
                .iter()
                .all(|command| !matches!(command.name.as_str(), "mcp" | "skills"))
        );
        assert!(commands.iter().all(|command| {
            !command.source.eq_ignore_ascii_case("mcp")
                && !command.source.eq_ignore_ascii_case("skill")
        }));
        let local_commands = commands
            .iter()
            .filter_map(AiLocalCommand::from_command)
            .collect::<Vec<_>>();
        assert_eq!(local_commands.len(), 39);
        let mut unique_names = local_commands
            .iter()
            .map(|command| command.name())
            .collect::<Vec<_>>();
        unique_names.sort_unstable();
        unique_names.dedup();
        assert_eq!(unique_names.len(), local_commands.len());

        assert_eq!(
            parse_slash_invocation("/compact", &commands).map(|invocation| invocation.name),
            Some("compact".to_owned())
        );
        assert_eq!(
            parse_slash_invocation("/plan 分析这个项目", &commands),
            Some(AiSlashInvocation {
                name: "plan".to_owned(),
                arguments: "分析这个项目".to_owned(),
            })
        );
        assert_eq!(
            parse_slash_invocation("/rename WorkBuddy 对齐", &commands),
            Some(AiSlashInvocation {
                name: "rename".to_owned(),
                arguments: "WorkBuddy 对齐".to_owned(),
            })
        );
        assert_eq!(
            parse_slash_invocation("/stop", &commands),
            Some(AiSlashInvocation {
                name: "stop".to_owned(),
                arguments: String::new(),
            })
        );
        assert_eq!(
            parse_slash_invocation("/status", &commands),
            Some(AiSlashInvocation {
                name: "status".to_owned(),
                arguments: String::new(),
            })
        );
        assert_eq!(
            parse_slash_invocation("/sessions 发布", &commands),
            Some(AiSlashInvocation {
                name: "sessions".to_owned(),
                arguments: "发布".to_owned(),
            })
        );
        assert_eq!(
            parse_slash_invocation("/find 登录", &commands),
            Some(AiSlashInvocation {
                name: "find".to_owned(),
                arguments: "登录".to_owned(),
            })
        );
        assert_eq!(
            parse_slash_invocation("/retry", &commands),
            Some(AiSlashInvocation {
                name: "retry".to_owned(),
                arguments: String::new(),
            })
        );
        assert_eq!(
            parse_slash_invocation("/init 补充测试命令", &commands),
            Some(AiSlashInvocation {
                name: "init".to_owned(),
                arguments: "补充测试命令".to_owned(),
            })
        );
        assert_eq!(
            parse_slash_invocation("/summarize", &commands).map(|invocation| invocation.name),
            Some("summarize".to_owned())
        );
        let compact = parse_slash_invocation("/compact", &commands).unwrap();
        assert_eq!(
            local_slash_command(&compact, &commands),
            Some(AiLocalCommand::Compact)
        );
        let summarize = parse_slash_invocation("/summarize", &commands).unwrap();
        assert_eq!(
            local_slash_command(&summarize, &commands),
            Some(AiLocalCommand::Compact)
        );
        let plan = parse_slash_invocation("/plan 分析这个项目", &commands).unwrap();
        assert_eq!(
            local_slash_command(&plan, &commands),
            Some(AiLocalCommand::Plan)
        );
        let rename = parse_slash_invocation("/rename WorkBuddy 对齐", &commands).unwrap();
        assert_eq!(
            local_slash_command(&rename, &commands),
            Some(AiLocalCommand::Rename)
        );
        let stop = parse_slash_invocation("/stop", &commands).unwrap();
        assert_eq!(
            local_slash_command(&stop, &commands),
            Some(AiLocalCommand::Stop)
        );
        let status = parse_slash_invocation("/status", &commands).unwrap();
        assert_eq!(
            local_slash_command(&status, &commands),
            Some(AiLocalCommand::Status)
        );
        let sessions = parse_slash_invocation("/sessions 发布", &commands).unwrap();
        assert_eq!(
            local_slash_command(&sessions, &commands),
            Some(AiLocalCommand::Sessions)
        );
        let find = parse_slash_invocation("/find 登录", &commands).unwrap();
        assert_eq!(
            local_slash_command(&find, &commands),
            Some(AiLocalCommand::Find)
        );
        let retry = parse_slash_invocation("/retry", &commands).unwrap();
        assert_eq!(
            local_slash_command(&retry, &commands),
            Some(AiLocalCommand::Retry)
        );
        let regenerate = parse_slash_invocation("/regenerate", &commands).unwrap();
        assert_eq!(
            local_slash_command(&regenerate, &commands),
            Some(AiLocalCommand::Regenerate)
        );
        let init = parse_slash_invocation("/init 补充测试命令", &commands).unwrap();
        assert_eq!(
            local_slash_command(&init, &commands),
            Some(AiLocalCommand::Init)
        );
        let review = parse_slash_invocation("/review", &commands).unwrap();
        assert_eq!(local_slash_command(&review, &commands), None);
        let library = parse_slash_invocation("/library rust", &commands).unwrap();
        assert_eq!(
            local_slash_command(&library, &commands),
            Some(AiLocalCommand::Library)
        );
        let artifacts = parse_slash_invocation("/artifacts", &commands).unwrap();
        assert_eq!(
            local_slash_command(&artifacts, &commands),
            Some(AiLocalCommand::Library)
        );
        let discover = parse_slash_invocation("/discover 测试", &commands).unwrap();
        assert_eq!(
            local_slash_command(&discover, &commands),
            Some(AiLocalCommand::Discover)
        );
        let experts = parse_slash_invocation("/experts 审查", &commands).unwrap();
        assert_eq!(
            local_slash_command(&experts, &commands),
            Some(AiLocalCommand::Experts)
        );
        let agents = parse_slash_invocation("/agents", &commands).unwrap();
        assert_eq!(
            local_slash_command(&agents, &commands),
            Some(AiLocalCommand::Experts)
        );
        let permission = parse_slash_invocation("/permission full", &commands).unwrap();
        assert_eq!(
            local_slash_command(&permission, &commands),
            Some(AiLocalCommand::Permission)
        );

        assert_eq!(AiLocalCommand::Build.mode_name(), Some("build"));
        assert_eq!(AiLocalCommand::Plan.mode_name(), Some("plan"));
        assert_eq!(AiLocalCommand::Goal.mode_name(), Some("goal"));
        assert_eq!(AiLocalCommand::Ask.mode_name(), Some("ask"));
        assert_eq!(AiLocalCommand::Model.mode_name(), None);
        assert!(AiLocalCommand::Model.accepts_arguments());
        assert_eq!(
            AiLocalCommand::from_name("permission"),
            Some(AiLocalCommand::Permission)
        );
        assert_eq!(
            AiLocalCommand::from_name("permissions"),
            Some(AiLocalCommand::Permission)
        );
        assert!(AiLocalCommand::Permission.accepts_arguments());
        assert!(AiLocalCommand::Open.accepts_arguments());
        assert!(AiLocalCommand::Fork.accepts_arguments());
        assert!(AiLocalCommand::Rename.accepts_arguments());
        assert!(AiLocalCommand::Library.accepts_arguments());
        assert!(AiLocalCommand::Discover.accepts_arguments());
        assert!(AiLocalCommand::Experts.accepts_arguments());
        assert!(AiLocalCommand::Sessions.accepts_arguments());
        assert!(AiLocalCommand::Find.accepts_arguments());
        assert!(AiLocalCommand::Init.accepts_arguments());
        assert!(!AiLocalCommand::Status.accepts_arguments());
        assert!(!AiLocalCommand::Retry.accepts_arguments());
        assert!(!AiLocalCommand::Regenerate.accepts_arguments());
        assert!(!AiLocalCommand::Stop.accepts_arguments());
        assert!(!AiLocalCommand::Undo.accepts_arguments());
        assert_eq!(
            AiLocalCommand::from_name("fork"),
            Some(AiLocalCommand::Fork)
        );
        assert_eq!(
            AiLocalCommand::from_name("rename"),
            Some(AiLocalCommand::Rename)
        );
        assert_eq!(
            AiLocalCommand::from_name("stop"),
            Some(AiLocalCommand::Stop)
        );
        assert_eq!(
            AiLocalCommand::from_name("status"),
            Some(AiLocalCommand::Status)
        );
        assert_eq!(
            AiLocalCommand::from_name("sessions"),
            Some(AiLocalCommand::Sessions)
        );
        assert_eq!(
            AiLocalCommand::from_name("find"),
            Some(AiLocalCommand::Find)
        );
        assert_eq!(
            AiLocalCommand::from_name("retry"),
            Some(AiLocalCommand::Retry)
        );
        assert_eq!(
            AiLocalCommand::from_name("regenerate"),
            Some(AiLocalCommand::Regenerate)
        );
        assert_eq!(
            AiLocalCommand::from_name("regen"),
            Some(AiLocalCommand::Regenerate)
        );
        assert_eq!(
            AiLocalCommand::from_name("init"),
            Some(AiLocalCommand::Init)
        );
        assert!(AiLocalCommand::from_name("missing").is_none());
    }

    #[test]
    fn init_prompt_requests_verified_project_rules_and_extra_requirements() {
        let create = init_project_rules_prompt(false, "");
        assert!(create.contains("创建 `AGENTS.md`"));
        assert!(create.contains("只记录能从仓库中核实的事实"));
        assert!(create.contains("不要编造不存在的脚本或工具"));
        assert!(!create.contains("用户补充要求"));
        assert!(!create.contains("该文件已经存在"));

        let update = init_project_rules_prompt(true, "  额外记录发布流程  ");
        assert!(update.contains("更新当前工作区根目录下已有的 `AGENTS.md`"));
        assert!(update.contains("保留仍然正确的约定"));
        assert!(update.ends_with("用户补充要求：额外记录发布流程"));
    }

    #[test]
    fn builtin_commands_group_into_readable_sections() {
        let commands = ensure_builtin_agent_commands(vec![
            command("review", "review changes", "command"),
            command("docs", "search docs", "command"),
            command("lint", "run lints", "custom"),
        ]);
        let mut runs: Vec<&'static str> = Vec::new();
        for command in &commands {
            let label = command_section(command).label();
            if runs.last() != Some(&label) {
                runs.push(label);
            }
        }
        assert_eq!(
            runs,
            vec!["模式", "会话", "工具与视图", "设置与扩展", "服务端命令"]
        );
        let modes = commands
            .iter()
            .filter(|command| command_section(command) == AiCommandSection::Mode)
            .map(|command| command.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(modes, vec!["goal", "plan", "ask", "build", "debug"]);
        let menu_modes = filtered_commands(&commands, "")
            .into_iter()
            .filter(|command| command_section(command) == AiCommandSection::Mode)
            .map(|command| command.name)
            .collect::<Vec<_>>();
        assert_eq!(menu_modes, vec!["goal", "plan", "ask", "debug"]);
        assert_eq!(command_mode_name(&commands[0]), Some("goal"));
        assert_eq!(command_mode_name(&commands[1]), Some("plan"));
        assert_eq!(command_mode_name(&commands[2]), Some("ask"));
        assert_eq!(command_mode_name(&commands[3]), Some("build"));
        assert_eq!(command_mode_name(&commands[4]), Some("debug"));
        assert_eq!(command_mode_name(&commands[5]), None);
        let review = commands
            .iter()
            .find(|command| command.name == "review")
            .unwrap();
        assert_eq!(command_section(review), AiCommandSection::Server);
        assert_eq!(command_mode_name(review), None);
        for name in ["sessions", "retry", "find", "copy"] {
            let command = commands
                .iter()
                .find(|command| command.name == name)
                .unwrap();
            assert_eq!(command_section(command), AiCommandSection::Session);
        }
        let init = commands
            .iter()
            .find(|command| command.name == "init")
            .unwrap();
        assert_eq!(command_section(init), AiCommandSection::Workspace);
        let permission = commands
            .iter()
            .find(|command| command.name == "permission")
            .unwrap();
        assert_eq!(command_section(permission), AiCommandSection::Extend);
    }

    #[test]
    fn default_menu_lists_only_goal_plan_and_ask_modes() {
        let commands = ensure_builtin_agent_commands(Vec::new());
        let menu = filtered_commands(&commands, "");
        assert!(
            menu.iter()
                .all(|command| !matches!(command.name.as_str(), "build" | "agent"))
        );
        let modes = menu
            .iter()
            .filter(|command| command_section(command) == AiCommandSection::Mode)
            .map(|command| command.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(modes, vec!["goal", "plan", "ask", "debug"]);
        let ask = menu.iter().find(|command| command.name == "ask").unwrap();
        assert_eq!(AiLocalCommand::from_command(ask), Some(AiLocalCommand::Ask));
        let parsed = parse_slash_invocation("/ask 这段代码做了什么", &commands).unwrap();
        assert_eq!(parsed.name, "ask");
        assert_eq!(parsed.arguments, "这段代码做了什么");
        assert_eq!(
            local_slash_command(&parsed, &commands),
            Some(AiLocalCommand::Ask)
        );
        let build = filtered_commands(&commands, "build");
        assert_eq!(
            build.first().map(|command| command.name.as_str()),
            Some("build")
        );
    }

    #[test]
    fn server_debug_command_is_a_first_class_mode_like_goal() {
        let commands = ensure_builtin_agent_commands(vec![AgentCommandInfo {
            name: "debug".to_owned(),
            description: "debug ArkTS issues with runtime evidence [clear|status]".to_owned(),
            source: "command".to_owned(),
            agent: Some("debug".to_owned()),
            model: None,
            subtask: false,
            goal_loop: false,
            hints: Vec::new(),
        }]);
        let debug = commands
            .iter()
            .find(|command| command.name == "debug")
            .unwrap();
        assert_eq!(
            AiLocalCommand::from_command(debug),
            Some(AiLocalCommand::Debug)
        );
        assert!(is_local_slash_command(debug));
        assert_eq!(command_section(debug), AiCommandSection::Mode);
        assert_eq!(command_mode_name(debug), Some("debug"));
        assert_eq!(AiLocalCommand::Debug.mode_name(), Some("debug"));
        let modes = filtered_commands(&commands, "")
            .into_iter()
            .filter(|command| command_section(command) == AiCommandSection::Mode)
            .map(|command| command.name)
            .collect::<Vec<_>>();
        assert_eq!(modes, vec!["goal", "plan", "ask", "debug"]);
        // `/debug clear` 与 `/debug status` 仍作为 Debug 模式的参数进入本地模式命令，
        // 由本地分支转成服务端子命令执行。
        for (prompt, expected) in [
            ("/debug 页面白屏", "页面白屏"),
            ("/debug clear", "clear"),
            ("/debug status", "status"),
        ] {
            let parsed = parse_slash_invocation(prompt, &commands).unwrap();
            assert_eq!(
                local_slash_command(&parsed, &commands),
                Some(AiLocalCommand::Debug)
            );
            assert_eq!(parsed.arguments, expected);
        }
    }

    #[test]
    fn restored_bare_mode_command_drafts_switch_modes_instead_of_showing_text() {
        for (prompt, mode) in [
            ("/goal", "goal"),
            ("/goal ", "goal"),
            ("  /goal\n", "goal"),
            ("/GOAL", "goal"),
            ("／goal", "goal"),
            ("／ＧＯＡＬ", "goal"),
            ("/plan", "plan"),
            ("/ask ", "ask"),
            ("/build", "build"),
            ("/debug", "debug"),
            ("／DEBUG", "debug"),
        ] {
            assert_eq!(
                restore_mode_command_draft(prompt),
                (String::new(), Some(mode))
            );
        }
        for prompt in [
            "/goal 修复登录",
            "/review",
            "请把 /goal 做成模式",
            "/unknown",
        ] {
            assert_eq!(
                restore_mode_command_draft(prompt),
                (prompt.to_owned(), None)
            );
        }
    }

    #[test]
    fn bare_mode_tokens_switch_modes_without_waiting_for_enter() {
        for (prompt, expected) in [
            ("/goal", AiLocalCommand::Goal),
            ("/goal ", AiLocalCommand::Goal),
            ("  /goal\n", AiLocalCommand::Goal),
            ("/GOAL", AiLocalCommand::Goal),
            ("／goal", AiLocalCommand::Goal),
            ("／ＧＯＡＬ", AiLocalCommand::Goal),
            ("/plan", AiLocalCommand::Plan),
            ("/ask ", AiLocalCommand::Ask),
            ("/build", AiLocalCommand::Build),
            ("/debug", AiLocalCommand::Debug),
            ("／debug", AiLocalCommand::Debug),
        ] {
            assert_eq!(
                bare_mode_local_command(prompt),
                Some(expected),
                "{prompt:?}"
            );
        }
        for prompt in [
            "/goal 修复登录",
            "/plan\t先分析",
            "/review",
            "/new",
            "/debug 页面白屏",
            "/goalx",
            "/go",
            "/",
            "",
            "请把 /goal 做成模式",
            "goal",
        ] {
            assert_eq!(bare_mode_local_command(prompt), None, "{prompt:?}");
        }
    }

    #[test]
    fn server_commands_override_local_builtins_by_name() {
        let existing = ensure_builtin_agent_commands(vec![
            command("new", "custom new", "command"),
            command("plan", "custom plan", "command"),
            command("compact", "custom compact", "command"),
            command("summarize", "custom summarize", "command"),
        ]);
        assert_eq!(existing.len(), 40);
        let new = existing
            .iter()
            .find(|command| command.name == "new")
            .unwrap();
        assert_eq!(new.description, "custom new");
        assert_eq!(new.source, "command");
        let plan = existing
            .iter()
            .find(|command| command.name == "plan")
            .unwrap();
        assert_eq!(plan.description, "custom plan");
        assert_eq!(plan.source, "command");
        let compact = existing
            .iter()
            .find(|command| command.name == "compact")
            .unwrap();
        assert_eq!(compact.description, "custom compact");
        assert_eq!(compact.source, "command");

        for invocation in ["/new", "/plan", "/compact", "/summarize"] {
            let invocation = parse_slash_invocation(invocation, &existing).unwrap();
            assert_eq!(local_slash_command(&invocation, &existing), None);
        }
        let build = parse_slash_invocation("/build", &existing).unwrap();
        assert_eq!(
            local_slash_command(&build, &existing),
            Some(AiLocalCommand::Build)
        );
    }

    #[test]
    fn server_builtin_command_descriptions_are_localized() {
        let commands = ensure_builtin_agent_commands(vec![
            command(
                "debug",
                "debug ArkTS issues with runtime evidence [clear|status]",
                "command",
            ),
            command(
                "review",
                "review changes [commit|branch|pr], defaults to uncommitted",
                "command",
            ),
            command(
                "reload-skills",
                "re-scan skill directories so new or changed skills take effect without restarting",
                "command",
            ),
            command(
                "explore",
                "Run the explore subagent with the provided question.",
                "command",
            ),
            command(
                "general",
                "Run the general subagent with the provided task.",
                "command",
            ),
            command(
                "custom-tool",
                "debug ArkTS issues with runtime evidence [clear|status]",
                "command",
            ),
            command("init", "custom init description", "command"),
            command("review-custom", "Review my changes politely", "command"),
        ]);
        let description = |name: &str| {
            commands
                .iter()
                .find(|command| command.name == name)
                .unwrap()
                .description
                .as_str()
        };
        assert_eq!(
            description("debug"),
            "切换到 Debug 模式：用运行时证据定位并验证 ArkTS / 鸿蒙问题；/debug clear 退出"
        );
        assert_eq!(
            description("review"),
            "审查改动，可指定 commit / branch / pr，默认审查未提交改动"
        );
        assert_eq!(
            description("reload-skills"),
            "重新扫描技能目录，让新增或修改的技能立即生效"
        );
        assert_eq!(description("explore"), "让 explore 子 Agent 探索并回答问题");
        assert_eq!(description("general"), "让 general 子 Agent 处理指定任务");
        assert_eq!(
            description("custom-tool"),
            "debug ArkTS issues with runtime evidence [clear|status]"
        );
        assert_eq!(description("review-custom"), "Review my changes politely");
        assert_eq!(
            localized_server_command_description("init", "guided AGENTS.md setup"),
            Some("引导完成 AGENTS.md 项目规则配置".to_owned())
        );
        assert_eq!(
            localized_server_command_description("debug", "custom debug description"),
            None
        );
    }

    #[test]
    fn command_badges_distinguish_local_and_server_actions() {
        assert_eq!(
            command_badge_label(&command("new", "", "builtin")),
            "立即执行"
        );
        assert_eq!(
            command_badge_label(&command("review", "", "command")),
            "服务端"
        );
        assert_eq!(command_badge_label(&command("docs", "", "mcp")), "MCP");
        assert_eq!(command_badge_label(&command("lint", "", "skill")), "技能");
        assert_eq!(
            command_badge_label(&command("custom", "", "other")),
            "自定义"
        );
        let mut looped = command("ship", "持续交付", "command");
        looped.goal_loop = true;
        assert_eq!(command_badge_label(&looped), "目标循环");
    }

    #[test]
    fn server_goal_loop_command_stays_the_goal_mode_switch() {
        let mut looped = command("goal", "多轮推进目标并验证交付结果", "command");
        looped.goal_loop = true;
        let commands = ensure_builtin_agent_commands(vec![looped]);
        let goal = commands
            .iter()
            .find(|command| command.name == "goal")
            .unwrap();
        assert!(goal.goal_loop);
        assert_eq!(goal.source, "command");
        assert_eq!(command_badge_label(goal), "立即执行");
        assert_eq!(
            AiLocalCommand::from_command(goal),
            Some(AiLocalCommand::Goal)
        );
        assert!(is_local_slash_command(goal));
        let invocation = parse_slash_invocation("/goal 补齐回归测试并全部通过", &commands).unwrap();
        assert_eq!(invocation.arguments, "补齐回归测试并全部通过");
        assert_eq!(
            local_slash_command(&invocation, &commands),
            Some(AiLocalCommand::Goal)
        );
        let bare = parse_slash_invocation("/goal", &commands).unwrap();
        assert_eq!(
            local_slash_command(&bare, &commands),
            Some(AiLocalCommand::Goal)
        );
    }

    #[test]
    fn quoted_arguments_are_trimmed_only_when_matched() {
        assert_eq!(trim_matching_quotes("\"src/main.rs\""), "src/main.rs");
        assert_eq!(trim_matching_quotes("'src/main.rs'"), "src/main.rs");
        assert_eq!(trim_matching_quotes("src/main.rs"), "src/main.rs");
        assert_eq!(trim_matching_quotes("\"src/main.rs"), "\"src/main.rs");
    }

    fn user_item(text: &str, message_id: Option<&str>, context: usize, images: usize) -> AgentItem {
        AgentItem::User {
            text: text.to_owned(),
            context: (0..context)
                .map(|index| format!("上下文 {index}"))
                .collect(),
            message_id: message_id.map(ToOwned::to_owned),
            images: (0..images)
                .map(|index| super::super::AiPromptImage {
                    path: PathBuf::from(format!("/tmp/{index}.png")),
                    filename: format!("{index}.png"),
                    mime: "image/png".to_owned(),
                })
                .collect(),
        }
    }

    #[test]
    fn fork_candidates_keep_only_identified_user_messages_newest_first() {
        let items = vec![
            user_item("修复登录按钮", Some("msg_1"), 1, 0),
            AgentItem::Assistant {
                text: "好的".to_owned(),
                streaming: false,
            },
            user_item("整理测试文档\n并补充截图", Some("msg_2"), 2, 1),
            user_item("尚未发送到服务端的提问", None, 0, 0),
            user_item("空消息标识", Some("  "), 0, 0),
        ];
        let candidates = ai_fork_candidates(&items, "");
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].item_index, 2);
        assert_eq!(candidates[0].ordinal, 2);
        assert_eq!(candidates[0].preview, "整理测试文档 并补充截图");
        assert_eq!(candidates[0].context_count, 2);
        assert_eq!(candidates[0].image_count, 1);
        assert_eq!(candidates[1].item_index, 0);
        assert_eq!(candidates[1].ordinal, 1);
        assert_eq!(candidates[1].preview, "修复登录按钮");
    }

    #[test]
    fn fork_candidates_filter_by_prompt_text_and_ordinal() {
        let items = vec![
            user_item("修复登录按钮", Some("msg_1"), 0, 0),
            user_item("补充单元测试", Some("msg_2"), 0, 0),
            user_item("更新登录文档", Some("msg_3"), 0, 0),
        ];
        let login = ai_fork_candidates(&items, "登录");
        assert_eq!(login.len(), 2);
        assert_eq!(login[0].ordinal, 3);
        assert_eq!(login[1].ordinal, 1);
        let by_second = ai_fork_candidates(&items, "第 2 条");
        assert_eq!(by_second.len(), 1);
        assert_eq!(by_second[0].ordinal, 2);
        assert!(ai_fork_candidates(&items, "不存在的主题").is_empty());
    }

    #[test]
    fn fork_preview_collapses_whitespace_and_truncates_long_prompts() {
        assert_eq!(fork_prompt_preview(" \n\t "), "（无文本内容）");
        assert_eq!(
            fork_prompt_preview(" 第一行\n\n第二行\t第三列 "),
            "第一行 第二行 第三列"
        );
        let long = format!("{}末尾", "超".repeat(200));
        let preview = fork_prompt_preview(&long);
        assert_eq!(preview.chars().count(), 181);
        assert!(preview.ends_with('…'));
    }
}
