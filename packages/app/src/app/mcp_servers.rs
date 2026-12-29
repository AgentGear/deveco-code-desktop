use std::collections::{BTreeMap, HashSet};

use deveco_agent::{AgentMcpAction, AgentMcpServer, AgentMcpStatus, AgentMcpTransport};
use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, TextArea, TextInput};
use rune_theme_opencode::icons as ic;

use super::{
    App, amber, blue, blue_soft, green, line, mono, pages, red, text_hi, text_low, text_mid, ui,
};

pub(super) const MAX_MCP_NAME_CHARS: usize = 60;
pub(super) const MAX_MCP_COMMAND_CHARS: usize = 4000;
pub(super) const MAX_MCP_URL_CHARS: usize = 2000;
pub(super) const MAX_MCP_KEY_VALUE_LINES: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum McpFilter {
    #[default]
    All,
    Connected,
    Disabled,
    Attention,
}

impl McpFilter {
    fn matches(self, status: &AgentMcpStatus) -> bool {
        match self {
            Self::All => true,
            Self::Connected => status.is_connected(),
            Self::Disabled => matches!(status, AgentMcpStatus::Disabled),
            Self::Attention => status.needs_attention(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum McpPendingAction {
    Connecting,
    Disconnecting,
    Authenticating,
}

impl McpPendingAction {
    fn label(self) -> &'static str {
        match self {
            Self::Connecting => "连接中…",
            Self::Disconnecting => "断开中…",
            Self::Authenticating => "等待授权…",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum McpTransportKind {
    #[default]
    Local,
    Remote,
}

#[derive(Clone, Debug, Default)]
pub(super) struct McpState {
    pub servers: Vec<AgentMcpServer>,
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub pending: BTreeMap<String, McpPendingAction>,
    pub action_error: Option<(String, String)>,
    pub filter: McpFilter,
    pub add_open: bool,
    pub add_pending: bool,
    pub add_error: Option<String>,
    pub add_transport: McpTransportKind,
}

impl McpState {
    pub(super) fn connected_count(&self) -> usize {
        self.servers
            .iter()
            .filter(|server| server.status.is_connected())
            .count()
    }

    pub(super) fn disabled_count(&self) -> usize {
        self.servers
            .iter()
            .filter(|server| matches!(server.status, AgentMcpStatus::Disabled))
            .count()
    }

    pub(super) fn attention_count(&self) -> usize {
        self.servers
            .iter()
            .filter(|server| server.status.needs_attention())
            .count()
    }

    pub(super) fn visible(&self, query: &str) -> Vec<&AgentMcpServer> {
        self.servers
            .iter()
            .filter(|server| {
                self.filter.matches(&server.status) && mcp_server_matches(server, query)
            })
            .collect()
    }

    pub(super) fn apply_loaded(&mut self, servers: Vec<AgentMcpServer>) {
        let names: HashSet<&str> = servers.iter().map(|server| server.name.as_str()).collect();
        self.loaded = true;
        self.loading = false;
        self.error = None;
        self.pending.retain(|name, _| names.contains(name.as_str()));
        if self
            .action_error
            .as_ref()
            .is_some_and(|(name, _)| !names.contains(name.as_str()))
        {
            self.action_error = None;
        }
        self.servers = servers;
    }

    pub(super) fn fail_load(&mut self, message: String) {
        self.loading = false;
        self.error = Some(message);
    }
}

fn mcp_server_matches(server: &AgentMcpServer, query: &str) -> bool {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return true;
    }
    let name = server.name.to_ascii_lowercase();
    let label = server.status.label().to_ascii_lowercase();
    let error = server
        .status
        .error()
        .map(|error| error.to_ascii_lowercase())
        .unwrap_or_default();
    query
        .split_whitespace()
        .all(|word| name.contains(word) || label.contains(word) || error.contains(word))
}

pub(super) fn validate_mcp_name(raw: &str, servers: &[AgentMcpServer]) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("请输入 MCP 服务名称".to_owned());
    }
    if name.chars().count() > MAX_MCP_NAME_CHARS {
        return Err(format!("服务名称不能超过 {MAX_MCP_NAME_CHARS} 个字符"));
    }
    if !name
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err("服务名称只能包含字母、数字、-、_ 和 .".to_owned());
    }
    if servers
        .iter()
        .any(|server| server.name.eq_ignore_ascii_case(name))
    {
        return Err(format!("已存在同名 MCP 服务「{name}」"));
    }
    Ok(name.to_owned())
}

pub(super) fn parse_mcp_command(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请输入启动命令".to_owned());
    }
    if trimmed.chars().count() > MAX_MCP_COMMAND_CHARS {
        return Err(format!("启动命令不能超过 {MAX_MCP_COMMAND_CHARS} 个字符"));
    }
    let mut args: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;
    let mut chars = trimmed.chars();
    while let Some(ch) = chars.next() {
        match quote {
            Some(active) => {
                if ch == active {
                    quote = None;
                } else if ch == '\\' && active == '"' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    } else {
                        return Err("命令末尾的反斜杠缺少转义字符".to_owned());
                    }
                } else {
                    current.push(ch);
                }
            }
            None => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    has_token = true;
                }
                '\\' => {
                    let Some(next) = chars.next() else {
                        return Err("命令末尾的反斜杠缺少转义字符".to_owned());
                    };
                    current.push(next);
                    has_token = true;
                }
                c if c.is_whitespace() => {
                    if has_token {
                        args.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                other => {
                    current.push(other);
                    has_token = true;
                }
            },
        }
    }
    if quote.is_some() {
        return Err("命令中的引号未闭合".to_owned());
    }
    if has_token {
        args.push(current);
    }
    if args.is_empty() || args[0].trim().is_empty() {
        return Err("请输入启动命令".to_owned());
    }
    Ok(args)
}

fn strip_matching_quotes(value: &str) -> Option<&str> {
    let first = value.chars().next()?;
    if matches!(first, '"' | '\'') && value.len() >= 2 && value.ends_with(first) {
        Some(&value[1..value.len() - 1])
    } else {
        None
    }
}

pub(super) fn parse_mcp_key_values(raw: &str, what: &str) -> Result<Vec<(String, String)>, String> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("{what}第 {} 行缺少 =，应为 KEY=VALUE", index + 1));
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(format!("{what}第 {} 行的键不能为空", index + 1));
        }
        if key.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
            return Err(format!("{what}第 {} 行的键不能包含空白字符", index + 1));
        }
        let value = value.trim();
        let value = strip_matching_quotes(value).unwrap_or(value).to_owned();
        if let Some(existing) = pairs
            .iter_mut()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
        {
            existing.1 = value;
        } else {
            pairs.push((key.to_owned(), value));
        }
        if pairs.len() > MAX_MCP_KEY_VALUE_LINES {
            return Err(format!("{what}最多配置 {MAX_MCP_KEY_VALUE_LINES} 项"));
        }
    }
    Ok(pairs)
}

pub(super) fn validate_mcp_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    if url.is_empty() {
        return Err("请输入远程 MCP 服务地址".to_owned());
    }
    if url.chars().count() > MAX_MCP_URL_CHARS {
        return Err(format!("地址不能超过 {MAX_MCP_URL_CHARS} 个字符"));
    }
    if url.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err("地址不能包含空白字符".to_owned());
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err("地址需要以 http:// 或 https:// 开头".to_owned());
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err("地址只支持 http:// 或 https://".to_owned());
    }
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty() || host.starts_with(':') {
        return Err("地址缺少主机名".to_owned());
    }
    Ok(url.to_owned())
}

fn mcp_status_color(status: &AgentMcpStatus) -> Color {
    match status {
        AgentMcpStatus::Connected => green(),
        AgentMcpStatus::Disabled => text_low(),
        AgentMcpStatus::Failed { .. } => red(),
        AgentMcpStatus::NeedsAuth | AgentMcpStatus::NeedsClientRegistration { .. } => amber(),
        AgentMcpStatus::Pending => blue_soft(),
    }
}

fn mcp_status_description(status: &AgentMcpStatus) -> String {
    match status {
        AgentMcpStatus::Connected => "已连接，AI 可以在对话中调用该服务提供的工具".to_owned(),
        AgentMcpStatus::Disabled => "尚未启用，点击「连接」启动该 MCP 服务".to_owned(),
        AgentMcpStatus::Failed { error } => {
            if error.is_empty() {
                "连接失败，点击「连接」重试".to_owned()
            } else {
                format!("连接失败：{error}")
            }
        }
        AgentMcpStatus::NeedsAuth => "需要 OAuth 授权，点击「认证」在浏览器中登录".to_owned(),
        AgentMcpStatus::NeedsClientRegistration { error } => {
            if error.is_empty() {
                "需要先完成 OAuth 客户端注册".to_owned()
            } else {
                format!("需要客户端注册：{error}")
            }
        }
        AgentMcpStatus::Pending => "正在建立连接，稍候会自动刷新状态".to_owned(),
    }
}

impl App {
    fn reset_ai_mcp_add_form(&mut self) {
        self.ai_mcp.add_open = false;
        self.ai_mcp.add_pending = false;
        self.ai_mcp.add_error = None;
        self.ai_mcp.add_transport = McpTransportKind::Local;
        self.ai_mcp_name.replace_text("");
        self.ai_mcp_command.replace_text("");
        self.ai_mcp_url.replace_text("");
        self.ai_mcp_env.replace_text("");
    }

    pub(super) fn reset_ai_mcp_state(&mut self) {
        self.ai_mcp = McpState::default();
        self.ai_mcp_search.replace_text("");
        self.reset_ai_mcp_add_form();
    }

    pub(super) fn close_ai_mcp_add_form(&mut self) {
        self.ai_mcp.add_open = false;
        self.ai_mcp.add_error = None;
        self.ai_mcp.add_pending = false;
    }

    pub(super) fn close_ai_mcp_page_state(&mut self) {
        self.ai_mcp_open = false;
        self.ai_mcp.action_error = None;
        self.ai_mcp.filter = McpFilter::All;
        self.ai_mcp_search.replace_text("");
        self.reset_ai_mcp_add_form();
    }

    pub(super) fn open_ai_mcp_page(&mut self, tx: &mut Tx) {
        if self.ai_prompt_history.is_search_open() {
            self.cancel_ai_prompt_history_search(tx);
        }
        self.close_ai_prompt_reference_popovers();
        self.close_ai_memory_popover_state();
        self.close_ai_automation_popover_state();
        self.close_ai_skills_popover_state();
        self.close_ai_project_rules_popover_state();
        self.settings_open = false;
        self.ai_activity_open = false;
        self.ai_activity_selected = 0;
        self.ai_notifications_open = false;
        self.ai_notifications_settings_open = false;
        self.ai_mcp.filter = McpFilter::All;
        self.ai_mcp_search.replace_text("");
        self.ai_mcp.action_error = None;
        self.reset_ai_mcp_add_form();
        self.ai_mcp_open = true;
        self.refresh_ai_mcp_servers();
        tx.animated();
    }

    pub(super) fn refresh_ai_mcp_servers(&mut self) {
        self.ai_mcp.loading = true;
        self.ai_mcp.error = None;
        self.agent.refresh_mcp();
    }

    pub(super) fn toggle_ai_mcp_add_form(&mut self, tx: &mut Tx) {
        if self.ai_mcp.add_open {
            self.close_ai_mcp_add_form();
        } else {
            self.ai_mcp.add_open = true;
            self.ai_mcp.add_error = None;
            tx.focus("ai-mcp-name-input", true);
        }
        tx.animated();
    }

    pub(super) fn set_ai_mcp_add_transport(&mut self, kind: McpTransportKind) {
        if self.ai_mcp.add_transport != kind {
            self.ai_mcp.add_transport = kind;
            self.ai_mcp.add_error = None;
            self.ai_mcp_env.replace_text("");
        }
    }

    pub(super) fn toggle_ai_mcp_server(&mut self, name: &str) {
        if self.ai_mcp.pending.contains_key(name) {
            return;
        }
        let Some(server) = self
            .ai_mcp
            .servers
            .iter()
            .find(|server| server.name == name)
            .cloned()
        else {
            return;
        };
        self.ai_mcp.action_error = None;
        match server.status {
            AgentMcpStatus::Connected => {
                self.ai_mcp
                    .pending
                    .insert(name.to_owned(), McpPendingAction::Disconnecting);
                self.agent.set_mcp_connected(name.to_owned(), false);
            }
            AgentMcpStatus::NeedsAuth => {
                self.ai_mcp
                    .pending
                    .insert(name.to_owned(), McpPendingAction::Authenticating);
                self.agent.authenticate_mcp(name.to_owned());
            }
            AgentMcpStatus::Pending => {}
            AgentMcpStatus::Disabled
            | AgentMcpStatus::Failed { .. }
            | AgentMcpStatus::NeedsClientRegistration { .. } => {
                self.ai_mcp
                    .pending
                    .insert(name.to_owned(), McpPendingAction::Connecting);
                self.agent.set_mcp_connected(name.to_owned(), true);
            }
        }
    }

    fn build_ai_mcp_transport(&self) -> Result<(String, AgentMcpTransport), String> {
        let name = validate_mcp_name(&self.ai_mcp_name.text, &self.ai_mcp.servers)?;
        let transport = match self.ai_mcp.add_transport {
            McpTransportKind::Local => {
                let command = parse_mcp_command(&self.ai_mcp_command.text)?;
                let environment = parse_mcp_key_values(&self.ai_mcp_env.text, "环境变量")?;
                AgentMcpTransport::Local {
                    command,
                    environment,
                }
            }
            McpTransportKind::Remote => {
                let url = validate_mcp_url(&self.ai_mcp_url.text)?;
                let headers = parse_mcp_key_values(&self.ai_mcp_env.text, "请求头")?;
                AgentMcpTransport::Remote { url, headers }
            }
        };
        Ok((name, transport))
    }

    pub(super) fn submit_ai_mcp_add_form(&mut self, tx: &mut Tx) {
        if self.ai_mcp.add_pending {
            return;
        }
        let (name, transport) = match self.build_ai_mcp_transport() {
            Ok(prepared) => prepared,
            Err(message) => {
                self.ai_mcp.add_error = Some(message);
                tx.animated();
                return;
            }
        };
        self.ai_mcp.add_error = None;
        self.ai_mcp.add_pending = true;
        self.agent.add_mcp_server(name, transport);
        tx.animated();
    }

    pub(super) fn apply_ai_mcp_loaded(&mut self, servers: Vec<AgentMcpServer>) {
        self.ai_mcp.apply_loaded(servers);
    }

    pub(super) fn apply_ai_mcp_load_failed(&mut self, message: String) {
        self.ai_mcp.fail_load(message.clone());
        if self.ai_mcp_open {
            self.notice = Some(message);
        }
    }

    pub(super) fn apply_ai_mcp_action_settled(
        &mut self,
        name: String,
        action: AgentMcpAction,
        result: Result<Vec<AgentMcpServer>, String>,
    ) {
        match action {
            AgentMcpAction::Add => {
                self.ai_mcp.add_pending = false;
                match result {
                    Ok(servers) => {
                        self.apply_ai_mcp_loaded(servers);
                        self.ai_mcp.add_error = None;
                        self.close_ai_mcp_add_form();
                        self.ai_mcp_name.replace_text("");
                        self.ai_mcp_command.replace_text("");
                        self.ai_mcp_url.replace_text("");
                        self.ai_mcp_env.replace_text("");
                        self.notice = Some(format!("已添加 MCP 服务「{name}」"));
                        self.push_output(format!("[mcp] 已添加 MCP 服务「{name}」"));
                    }
                    Err(message) => {
                        self.ai_mcp.add_error = Some(message.clone());
                        self.notice = Some(format!("添加 MCP 服务「{name}」失败：{message}"));
                    }
                }
            }
            other => {
                let is_auth = matches!(other, AgentMcpAction::Authenticate);
                let connected = matches!(other, AgentMcpAction::Toggle { connected: true });
                self.ai_mcp.pending.remove(&name);
                match result {
                    Ok(servers) => {
                        self.apply_ai_mcp_loaded(servers);
                        let status = self
                            .ai_mcp
                            .servers
                            .iter()
                            .find(|server| server.name == name)
                            .map(|server| server.status.label())
                            .unwrap_or(if connected { "已连接" } else { "已断开" });
                        let message = if is_auth {
                            format!("MCP 服务「{name}」：{status}")
                        } else if connected {
                            format!("已请求连接 MCP 服务「{name}」：{status}")
                        } else {
                            format!("已断开 MCP 服务「{name}」")
                        };
                        self.notice = Some(message.clone());
                        self.push_output(format!("[mcp] {message}"));
                    }
                    Err(message) => {
                        let label = if is_auth {
                            "认证"
                        } else if connected {
                            "连接"
                        } else {
                            "断开"
                        };
                        self.ai_mcp.action_error = Some((name.clone(), message.clone()));
                        self.notice = Some(format!("{label} MCP 服务「{name}」失败：{message}"));
                        self.push_output(format!(
                            "[mcp] {label} MCP 服务「{name}」失败：{message}"
                        ));
                    }
                }
            }
        }
    }
}

pub(super) fn page(s: &App, k: &Kit) -> El {
    let total = s.ai_mcp.servers.len();
    let connected = s.ai_mcp.connected_count();
    let attention = s.ai_mcp.attention_count();
    let workspace_name = s.workspace.as_ref().map_or_else(
        || "未打开工作区".to_owned(),
        |workspace| workspace.snapshot().name.clone(),
    );
    let actions = page_actions(s, k);
    let header = pages::PageHeader {
        key: "mcp",
        icon: &ic::MCP,
        accent: if connected > 0 {
            green()
        } else if attention > 0 {
            amber()
        } else {
            text_low()
        },
        title: "MCP 服务".to_owned(),
        subtitle: format!("{workspace_name} · 连接外部 MCP 工具，让 AI 在对话中调用"),
        badge: Some((
            if total == 0 {
                "暂无".to_owned()
            } else {
                format!("{connected} / {total} 已连接")
            },
            if connected > 0 { green() } else { text_low() },
        )),
        back_key: "mcp-back",
        back_help: "返回对话（Esc）",
        on_back: |s: &mut App, tx: &mut Tx| {
            s.close_ai_mcp_page_state();
            tx.focus("ai-prompt", true);
            tx.animated();
        },
        actions,
    };
    pages::page_frame(header, page_content(s, k))
}

pub(super) fn page_actions(s: &App, k: &Kit) -> Vec<El> {
    vec![
        Button::new(if s.ai_mcp.loading {
            "刷新中…"
        } else {
            "刷新"
        })
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .disabled(s.ai_mcp.loading)
        .on_press(|s: &mut App, tx: &mut Tx| {
            s.refresh_ai_mcp_servers();
            tx.animated();
        })
        .build(k)
        .key("ai-mcp-refresh"),
        Button::new(if s.ai_mcp.add_open {
            "收起表单"
        } else {
            "添加服务"
        })
        .variant(ButtonVariant::Submit)
        .control_size(ControlSize::Small)
        .on_press(|s: &mut App, tx: &mut Tx| s.toggle_ai_mcp_add_form(tx))
        .build(k)
        .key("ai-mcp-add"),
    ]
}

pub(super) fn page_content(s: &App, k: &Kit) -> El {
    let total = s.ai_mcp.servers.len();
    let connected = s.ai_mcp.connected_count();
    let mut column = col().key("ai-mcp-column").w_full().min_w(0.0).gap(12.0);
    if s.ai_mcp.add_open {
        column = column.child(add_form(s, k));
    }
    if let Some(error) = s.ai_mcp.error.clone() {
        column = column.child(
            row()
                .key("ai-mcp-error-banner")
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .center_y()
                .padding(10.0)
                .radius(8.0)
                .fill(red().alpha(0.10))
                .border(0.75, red().alpha(0.32))
                .child(icon(&ic::WARNING, 13.0).color(red()))
                .child(
                    text(error)
                        .font(ui(8.8, 480.0))
                        .color(text_hi())
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                )
                .child(
                    Button::new("重试")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, tx: &mut Tx| {
                            s.refresh_ai_mcp_servers();
                            tx.animated();
                        })
                        .build(k)
                        .key("ai-mcp-retry"),
                ),
        );
    }
    column = column
        .child(
            row().key("ai-mcp-search-row").w_full().min_w(0.0).child(
                TextInput::new(&s.ai_mcp_search)
                    .label("搜索 MCP 服务")
                    .placeholder("按名称、状态或错误信息搜索，多个词用空格分隔…")
                    .leading_icon(&ic::MAGNIFYING_GLASS)
                    .leading_icon_size(13.0)
                    .width(None)
                    .clear_button()
                    .clear_button_label("清除 MCP 服务搜索")
                    .on_action(|s: &mut App, tx: &mut Tx| {
                        s.ai_mcp_search.replace_text("");
                        tx.focus("ai-mcp-search-input", true);
                        tx.animated();
                    })
                    .on_edit(|s: &mut App| &mut s.ai_mcp_search)
                    .on_change(|_s: &mut App, tx: &mut Tx| tx.animated())
                    .build(k)
                    .key("ai-mcp-search-input"),
            ),
        )
        .child(filter_row(s).key("ai-mcp-filter-row"))
        .child(
            pages::column_heading(
                "工作区 MCP 服务",
                Some(mcp_heading_status(
                    s.ai_mcp.loaded,
                    s.ai_mcp.loading,
                    s.ai_mcp.error.is_some(),
                    total,
                    connected,
                )),
            )
            .key("ai-mcp-heading"),
        );
    let query = s.ai_mcp_search.text.as_str();
    let visible = s.ai_mcp.visible(query);
    let has_query = !query.trim().is_empty() || s.ai_mcp.filter != McpFilter::All;
    if s.ai_mcp.loading && !s.ai_mcp.loaded && s.ai_mcp.servers.is_empty() {
        column = column.child(
            pages::content_card().key("ai-mcp-loading").child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(icon(&ic::MCP, 16.0).color(text_low()))
                    .child(
                        text("正在读取当前工作区的 MCP 服务…")
                            .font(ui(9.2, 470.0))
                            .color(text_low())
                            .grow(1.0),
                    ),
            ),
        );
    } else if s.ai_mcp.servers.is_empty() {
        column = column
            .child(pages::empty_card(empty_state(s.ai_mcp.error.is_none())).key("ai-mcp-empty"));
    } else if visible.is_empty() && has_query {
        column = column.child(
            pages::content_card()
                .key("ai-mcp-no-match")
                .child(no_match_state()),
        );
    } else {
        let mut card = pages::content_card().key("ai-mcp-list");
        for (index, server) in visible.iter().enumerate() {
            if index > 0 {
                card = card.child(
                    el().key(format!("ai-mcp-divider-{index}"))
                        .w_full()
                        .h(1.0)
                        .fill(line().alpha(0.55)),
                );
            }
            card = card.child(server_row(s, index, server, k));
        }
        column = column.child(card);
    }
    column = column.child(
        text("MCP 服务来自当前工作区与全局 deveco.json 配置 · 连接状态由 deveco-code 服务实时提供")
            .key("ai-mcp-footnote")
            .font(ui(8.8, 430.0))
            .color(text_low()),
    );
    column
}

fn filter_row(s: &App) -> El {
    let total = s.ai_mcp.servers.len();
    let connected = s.ai_mcp.connected_count();
    let disabled = s.ai_mcp.disabled_count();
    let attention = s.ai_mcp.attention_count();
    row()
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .center_y()
        .flex_wrap()
        .child(filter_chip(
            format!("全部 {total}"),
            s.ai_mcp.filter == McpFilter::All,
            McpFilter::All,
        ))
        .child(filter_chip(
            format!("已连接 {connected}"),
            s.ai_mcp.filter == McpFilter::Connected,
            McpFilter::Connected,
        ))
        .child(filter_chip(
            format!("已停用 {disabled}"),
            s.ai_mcp.filter == McpFilter::Disabled,
            McpFilter::Disabled,
        ))
        .child(filter_chip(
            format!("需处理 {attention}"),
            s.ai_mcp.filter == McpFilter::Attention,
            McpFilter::Attention,
        ))
}

fn filter_chip(label: String, active: bool, filter: McpFilter) -> El {
    row()
        .key(format!("ai-mcp-filter-{}", filter_key(filter)))
        .h(24.0)
        .px(9.0)
        .center_y()
        .radius(12.0)
        .fill(if active {
            blue().alpha(0.18)
        } else {
            Color::WHITE.alpha(0.04)
        })
        .hover_fill(Color::WHITE.alpha(0.07))
        .press_fill(Color::WHITE.alpha(0.10))
        .press_scale(0.96)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(format!("筛选 MCP 服务：{label}"))
        .help("按状态筛选 MCP 服务列表")
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.ai_mcp.filter = filter;
            tx.animated();
        })
        .child(
            text(label)
                .font(ui(8.2, if active { 620.0 } else { 500.0 }))
                .color(if active { blue_soft() } else { text_mid() }),
        )
}

fn filter_key(filter: McpFilter) -> &'static str {
    match filter {
        McpFilter::All => "all",
        McpFilter::Connected => "connected",
        McpFilter::Disabled => "disabled",
        McpFilter::Attention => "attention",
    }
}

fn transport_chip(label: &str, active: bool, kind: McpTransportKind, help: &str) -> El {
    let key = match kind {
        McpTransportKind::Local => "local",
        McpTransportKind::Remote => "remote",
    };
    row()
        .key(format!("ai-mcp-transport-{key}"))
        .h(28.0)
        .px(10.0)
        .center_y()
        .radius(14.0)
        .fill(if active {
            blue().alpha(0.18)
        } else {
            Color::WHITE.alpha(0.04)
        })
        .hover_fill(Color::WHITE.alpha(0.07))
        .press_fill(Color::WHITE.alpha(0.10))
        .press_scale(0.97)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(format!("传输方式：{label}"))
        .help(help)
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.set_ai_mcp_add_transport(kind);
            tx.animated();
        })
        .child(
            text(label)
                .font(ui(8.6, if active { 600.0 } else { 500.0 }))
                .color(if active { blue_soft() } else { text_mid() }),
        )
}

fn add_form(s: &App, k: &Kit) -> El {
    let pending = s.ai_mcp.add_pending;
    let kind = s.ai_mcp.add_transport;
    let mut form = col()
        .key("ai-mcp-add-form")
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .padding(14.0)
        .radius(10.0)
        .fill(Color::WHITE.alpha(0.028))
        .border(0.75, line());
    form = form.child(
        row()
            .w_full()
            .min_w(0.0)
            .gap(7.0)
            .center_y()
            .child(icon(&ic::MCP, 14.0).color(blue_soft()))
            .child(
                text("添加 MCP 服务")
                    .font(ui(9.8, 600.0))
                    .color(text_hi())
                    .grow(1.0),
            )
            .child(
                row()
                    .key("ai-mcp-add-close")
                    .size(22.0, 22.0)
                    .center()
                    .radius(4.0)
                    .hover_fill(Color::WHITE.alpha(0.08))
                    .press_scale(0.92)
                    .focusable(!pending)
                    .disabled(pending)
                    .role("button")
                    .label("关闭添加 MCP 服务表单")
                    .help("收起添加表单（Esc）")
                    .on_press(|s: &mut App, tx: &mut Tx| {
                        s.close_ai_mcp_add_form();
                        tx.focus("ai-mcp-add", true);
                        tx.animated();
                    })
                    .child(icon(&ic::XMARK_SMALL, 10.0).color(text_low())),
            ),
    );
    form = form.child(
        TextInput::new(&s.ai_mcp_name)
            .label("服务名称")
            .placeholder("例如：github、docs、filesystem")
            .width(None)
            .on_edit(|s: &mut App| &mut s.ai_mcp_name)
            .on_change(|s: &mut App, _tx: &mut Tx| {
                if s.ai_mcp.add_error.is_some() {
                    s.ai_mcp.add_error = None;
                }
            })
            .on_submit(|s: &mut App, tx: &mut Tx| {
                let target = match s.ai_mcp.add_transport {
                    McpTransportKind::Local => "ai-mcp-command-input",
                    McpTransportKind::Remote => "ai-mcp-url-input",
                };
                tx.focus(target, true);
            })
            .build(k)
            .key("ai-mcp-name-input"),
    );
    form = form.child(
        row()
            .w_full()
            .gap(6.0)
            .center_y()
            .child(transport_chip(
                "本地命令（stdio）",
                kind == McpTransportKind::Local,
                McpTransportKind::Local,
                "在当前工作区启动本地 MCP 进程，通过标准输入输出通信",
            ))
            .child(transport_chip(
                "远程地址（HTTP）",
                kind == McpTransportKind::Remote,
                McpTransportKind::Remote,
                "连接远程 MCP 服务地址，支持自定义请求头与 OAuth",
            )),
    );
    match kind {
        McpTransportKind::Local => {
            form = form.child(
                TextInput::new(&s.ai_mcp_command)
                    .label("启动命令")
                    .placeholder("例如：npx -y @modelcontextprotocol/server-filesystem .")
                    .width(None)
                    .on_edit(|s: &mut App| &mut s.ai_mcp_command)
                    .on_change(|s: &mut App, _tx: &mut Tx| {
                        if s.ai_mcp.add_error.is_some() {
                            s.ai_mcp.add_error = None;
                        }
                    })
                    .on_submit(|s: &mut App, tx: &mut Tx| s.submit_ai_mcp_add_form(tx))
                    .build(k)
                    .key("ai-mcp-command-input"),
            );
            form = form.child(
                TextArea::new(&s.ai_mcp_env)
                    .label("环境变量（可选）")
                    .placeholder("KEY=VALUE，每行一个，例如：\nGITHUB_TOKEN=ghp_xxx")
                    .width(None)
                    .plain()
                    .return_inserts_newline(true)
                    .auto_grow(2, 4)
                    .on_edit(|s: &mut App| &mut s.ai_mcp_env)
                    .build(k)
                    .key("ai-mcp-env-input"),
            );
        }
        McpTransportKind::Remote => {
            form = form.child(
                TextInput::new(&s.ai_mcp_url)
                    .label("服务地址")
                    .placeholder("https://example.com/mcp")
                    .width(None)
                    .on_edit(|s: &mut App| &mut s.ai_mcp_url)
                    .on_change(|s: &mut App, _tx: &mut Tx| {
                        if s.ai_mcp.add_error.is_some() {
                            s.ai_mcp.add_error = None;
                        }
                    })
                    .on_submit(|s: &mut App, tx: &mut Tx| s.submit_ai_mcp_add_form(tx))
                    .build(k)
                    .key("ai-mcp-url-input"),
            );
            form = form.child(
                TextArea::new(&s.ai_mcp_env)
                    .label("请求头（可选）")
                    .placeholder("Header=Value，每行一个，例如：\nAuthorization=Bearer token")
                    .width(None)
                    .plain()
                    .return_inserts_newline(true)
                    .auto_grow(2, 4)
                    .on_edit(|s: &mut App| &mut s.ai_mcp_env)
                    .build(k)
                    .key("ai-mcp-env-input"),
            );
        }
    }
    if let Some(error) = &s.ai_mcp.add_error {
        form = form.child(
            row()
                .key("ai-mcp-add-error")
                .w_full()
                .min_w(0.0)
                .gap(6.0)
                .center_y()
                .padding(8.0)
                .radius(6.0)
                .fill(red().alpha(0.10))
                .border(0.5, red().alpha(0.30))
                .child(icon(&ic::WARNING, 12.0).color(red()))
                .child(
                    text(error.clone())
                        .font(ui(8.6, 480.0))
                        .color(text_hi())
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }
    let hint = match kind {
        McpTransportKind::Local => {
            "命令按空格拆分为参数，可用引号包裹含空格的路径 · 新服务会写入 deveco.json"
        }
        McpTransportKind::Remote => "仅支持 http:// 或 https:// 地址 · 新服务会写入 deveco.json",
    };
    let mut actions = row().w_full().min_w(0.0).gap(6.0).center_y().child(
        text(hint)
            .font(ui(8.2, 430.0))
            .color(text_low())
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    actions = actions.child(
        Button::new("取消")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(pending)
            .on_press(|s: &mut App, tx: &mut Tx| {
                s.close_ai_mcp_add_form();
                tx.focus("ai-mcp-add", true);
                tx.animated();
            })
            .build(k)
            .key("ai-mcp-add-cancel"),
    );
    actions = actions.child(
        Button::new(if pending {
            "添加中…"
        } else {
            "添加并连接"
        })
        .variant(ButtonVariant::Submit)
        .control_size(ControlSize::Small)
        .disabled(pending)
        .on_press(|s: &mut App, tx: &mut Tx| s.submit_ai_mcp_add_form(tx))
        .build(k)
        .key("ai-mcp-add-submit"),
    );
    form.child(actions)
}

fn server_row(s: &App, index: usize, server: &AgentMcpServer, k: &Kit) -> El {
    let pending = s.ai_mcp.pending.get(&server.name).copied();
    let status_color = if pending.is_some() {
        blue_soft()
    } else {
        mcp_status_color(&server.status)
    };
    let status_label = match pending {
        Some(action) => action.label().to_owned(),
        None => server.status.label().to_owned(),
    };
    let description = match pending {
        Some(McpPendingAction::Connecting) => "正在连接 MCP 服务，完成前暂不能重复操作".to_owned(),
        Some(McpPendingAction::Disconnecting) => "正在断开 MCP 服务连接".to_owned(),
        Some(McpPendingAction::Authenticating) => {
            "已打开浏览器授权页面，请完成登录后等待服务回调".to_owned()
        }
        None => mcp_status_description(&server.status),
    };
    let description_color = if pending.is_some() {
        text_low()
    } else {
        match &server.status {
            AgentMcpStatus::Failed { .. } | AgentMcpStatus::NeedsClientRegistration { .. } => {
                red().alpha(0.92)
            }
            AgentMcpStatus::NeedsAuth => amber(),
            _ => text_low(),
        }
    };
    let mut details = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(6.0)
                .center_y()
                .child(
                    text(server.name.clone())
                        .font(mono(9.4))
                        .color(text_hi())
                        .truncate()
                        .help(server.name.clone()),
                )
                .child(
                    text(status_label.clone())
                        .font(ui(7.6, 600.0))
                        .color(status_color)
                        .px(5.0)
                        .py(1.0)
                        .radius(4.0)
                        .fill(status_color.alpha(0.13)),
                ),
        )
        .child(
            text(description)
                .font(ui(8.4, 440.0))
                .color(description_color)
                .min_w(0.0)
                .wrap(),
        );
    if let Some((name, message)) = &s.ai_mcp.action_error
        && name == &server.name
    {
        details = details.child(
            row()
                .key(format!("ai-mcp-action-error-{index}"))
                .w_full()
                .min_w(0.0)
                .gap(4.0)
                .center_y()
                .child(icon(&ic::WARNING, 11.0).color(red()))
                .child(
                    text(format!("上次操作失败：{message}"))
                        .font(ui(8.2, 460.0))
                        .color(red())
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }
    let name = server.name.clone();
    let action: El = if let Some(action) = pending {
        Button::new(action.label())
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(true)
            .on_press(|_s: &mut App, _tx: &mut Tx| {})
            .build(k)
            .key(format!("ai-mcp-toggle-{index}"))
    } else {
        match server.status {
            AgentMcpStatus::Connected => Button::new("断开")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.toggle_ai_mcp_server(&name);
                    tx.animated();
                })
                .build(k)
                .key(format!("ai-mcp-toggle-{index}")),
            AgentMcpStatus::Pending => Button::new("连接中…")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .disabled(true)
                .on_press(|_s: &mut App, _tx: &mut Tx| {})
                .build(k)
                .key(format!("ai-mcp-toggle-{index}")),
            AgentMcpStatus::NeedsAuth => Button::new("认证")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.toggle_ai_mcp_server(&name);
                    tx.animated();
                })
                .build(k)
                .key(format!("ai-mcp-toggle-{index}")),
            AgentMcpStatus::Disabled
            | AgentMcpStatus::Failed { .. }
            | AgentMcpStatus::NeedsClientRegistration { .. } => Button::new("连接")
                .variant(ButtonVariant::Submit)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.toggle_ai_mcp_server(&name);
                    tx.animated();
                })
                .build(k)
                .key(format!("ai-mcp-toggle-{index}")),
        }
    };
    row()
        .key(format!("ai-mcp-row-{index}"))
        .w_full()
        .min_w(0.0)
        .min_h(54.0)
        .px(8.0)
        .py(7.0)
        .gap(10.0)
        .center_y()
        .radius(7.0)
        .hover_fill(Color::WHITE.alpha(0.025))
        .child(
            row()
                .size(14.0, 14.0)
                .center()
                .child(el().size(8.0, 8.0).radius(4.0).fill(status_color)),
        )
        .child(icon(&ic::MCP, 15.0).color(if server.status.is_connected() {
            green()
        } else {
            text_low()
        }))
        .child(details)
        .child(action)
}

fn empty_state(show_hint: bool) -> El {
    col()
        .key("ai-mcp-empty")
        .items_center()
        .gap(6.0)
        .child(icon(&ic::MCP, 26.0).color(text_low()))
        .child(
            text(if show_hint {
                "当前工作区还没有 MCP 服务"
            } else {
                "暂时无法读取 MCP 服务"
            })
                .font(ui(10.8, 560.0))
                .color(text_mid()),
        )
        .child(
            text(if show_hint {
                "MCP 服务可以为 AI 提供外部工具与数据。点击右上角「添加服务」，或在当前工作区的 deveco.json 中配置 mcp。"
            } else {
                "暂时无法读取 MCP 服务列表，请检查 deveco-code 服务连接后点击「重试」。"
            })
            .font(ui(9.0, 430.0))
            .color(text_low())
            .center()
            .wrap(),
        )
}

fn mcp_heading_status(
    loaded: bool,
    loading: bool,
    failed: bool,
    total: usize,
    connected: usize,
) -> String {
    if loaded {
        format!("{total} 个服务 · {connected} 个已连接")
    } else if loading {
        "正在读取…".to_owned()
    } else if failed {
        "读取失败".to_owned()
    } else {
        "尚未读取".to_owned()
    }
}

fn no_match_state() -> El {
    col()
        .key("ai-mcp-no-match")
        .items_center()
        .gap(6.0)
        .child(icon(&ic::MAGNIFYING_GLASS, 20.0).color(text_low()))
        .child(
            text("没有符合条件的 MCP 服务")
                .font(ui(10.0, 560.0))
                .color(text_mid()),
        )
        .child(
            text("调整状态筛选，或清空搜索关键词后再试。")
                .font(ui(8.8, 430.0))
                .color(text_low())
                .wrap(),
        )
        .child(
            row()
                .key("ai-mcp-clear-filters")
                .h(26.0)
                .px(10.0)
                .center_y()
                .radius(13.0)
                .fill(blue().alpha(0.14))
                .hover_fill(blue().alpha(0.20))
                .press_fill(blue().alpha(0.26))
                .press_scale(0.96)
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.06))
                .no_focus_ring()
                .role("button")
                .label("清除 MCP 服务搜索与筛选")
                .help("重置搜索关键词与状态筛选")
                .on_press(|s: &mut App, tx: &mut Tx| {
                    s.ai_mcp_search.replace_text("");
                    s.ai_mcp.filter = McpFilter::All;
                    tx.animated();
                })
                .child(text("清除筛选").font(ui(8.8, 560.0)).color(blue_soft())),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, status: AgentMcpStatus) -> AgentMcpServer {
        AgentMcpServer {
            name: name.to_owned(),
            status,
        }
    }

    #[test]
    fn mcp_heading_status_distinguishes_loading_failure_and_loaded_counts() {
        assert_eq!(
            mcp_heading_status(true, false, false, 3, 2),
            "3 个服务 · 2 个已连接"
        );
        assert_eq!(
            mcp_heading_status(true, false, true, 0, 0),
            "0 个服务 · 0 个已连接"
        );
        assert_eq!(mcp_heading_status(false, true, false, 0, 0), "正在读取…");
        assert_eq!(mcp_heading_status(false, false, true, 0, 0), "读取失败");
        assert_eq!(mcp_heading_status(false, false, false, 0, 0), "尚未读取");
    }

    #[test]
    fn validates_mcp_names_and_rejects_duplicates_or_unsafe_characters() {
        assert_eq!(validate_mcp_name("  docs ", &[]).unwrap(), "docs");
        assert!(validate_mcp_name("   ", &[]).is_err());
        assert!(validate_mcp_name("has space", &[]).is_err());
        assert!(validate_mcp_name("slash/name", &[]).is_err());
        assert!(validate_mcp_name(&"a".repeat(MAX_MCP_NAME_CHARS + 1), &[]).is_err());
        assert!(validate_mcp_name("a.b_c-1", &[]).is_ok());
        let servers = vec![server("Docs", AgentMcpStatus::Connected)];
        assert!(validate_mcp_name("docs", &servers).is_err());
        assert!(validate_mcp_name("docs-2", &servers).is_ok());
    }

    #[test]
    fn parses_mcp_commands_with_quotes_and_escapes() {
        assert_eq!(
            parse_mcp_command("npx -y @modelcontextprotocol/server-filesystem .").unwrap(),
            vec!["npx", "-y", "@modelcontextprotocol/server-filesystem", "."]
        );
        assert_eq!(
            parse_mcp_command(
                r#"/usr/local/bin/node "/tmp/My Server/index.js" --label='my server'"#
            )
            .unwrap(),
            vec![
                "/usr/local/bin/node",
                "/tmp/My Server/index.js",
                "--label=my server"
            ]
        );
        assert_eq!(
            parse_mcp_command(r#"tool --path /tmp/a\ b --empty="" "#).unwrap(),
            vec!["tool", "--path", "/tmp/a b", "--empty="]
        );
        assert!(parse_mcp_command("   ").is_err());
        assert!(parse_mcp_command(r#"tool "unterminated"#).is_err());
        assert!(parse_mcp_command(r#"tool trailing\"#).is_err());
        assert!(parse_mcp_command(r#""""#).is_err());
    }

    #[test]
    fn parses_key_value_lines_with_comments_quotes_and_duplicates() {
        let pairs = parse_mcp_key_values(
            "# comment\nTOKEN = abc \nURL=https://example.com?a=b\n\ntoken=override\nquoted=\"with = sign\"\n",
            "环境变量",
        )
        .unwrap();
        assert_eq!(
            pairs,
            vec![
                ("TOKEN".to_owned(), "override".to_owned()),
                ("URL".to_owned(), "https://example.com?a=b".to_owned()),
                ("quoted".to_owned(), "with = sign".to_owned()),
            ]
        );
        assert!(parse_mcp_key_values("missing_separator", "请求头").is_err());
        assert!(parse_mcp_key_values("=value", "请求头").is_err());
        assert!(parse_mcp_key_values("bad key=value", "请求头").is_err());
        assert!(parse_mcp_key_values("", "请求头").unwrap().is_empty());
        let too_many = (0..=MAX_MCP_KEY_VALUE_LINES)
            .map(|index| format!("K{index}=v"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(parse_mcp_key_values(&too_many, "请求头").is_err());
    }

    #[test]
    fn validates_remote_mcp_urls() {
        assert_eq!(
            validate_mcp_url(" https://example.com/mcp ").unwrap(),
            "https://example.com/mcp"
        );
        assert!(validate_mcp_url("http://127.0.0.1:3000/mcp").is_ok());
        assert!(validate_mcp_url("ftp://example.com/mcp").is_err());
        assert!(validate_mcp_url("example.com/mcp").is_err());
        assert!(validate_mcp_url("https://").is_err());
        assert!(validate_mcp_url("https://exa mple.com").is_err());
        assert!(validate_mcp_url("").is_err());
    }

    #[test]
    fn filters_and_searches_mcp_servers_by_status_and_error() {
        let state = McpState {
            servers: vec![
                server("docs", AgentMcpStatus::Connected),
                server("github", AgentMcpStatus::Disabled),
                server(
                    "homegraph",
                    AgentMcpStatus::Failed {
                        error: "connection refused".to_owned(),
                    },
                ),
                server("oauth", AgentMcpStatus::NeedsAuth),
            ],
            ..McpState::default()
        };
        assert_eq!(state.connected_count(), 1);
        assert_eq!(state.disabled_count(), 1);
        assert_eq!(state.attention_count(), 2);
        assert_eq!(state.visible("").len(), 4);
        assert_eq!(state.visible("GITHUB").len(), 1);
        assert_eq!(state.visible("connection refused").len(), 1);
        assert_eq!(state.visible("连接失败").len(), 1);
        assert_eq!(state.visible("需要认证").len(), 1);
        assert!(state.visible("no-such-server").is_empty());
        let connected = McpState {
            filter: McpFilter::Connected,
            ..state.clone()
        };
        assert_eq!(
            connected
                .visible("")
                .iter()
                .map(|server| server.name.as_str())
                .collect::<Vec<_>>(),
            vec!["docs"]
        );
        let attention = McpState {
            filter: McpFilter::Attention,
            ..state
        };
        assert_eq!(attention.visible("").len(), 2);
    }

    #[test]
    fn transport_json_matches_deveco_mcp_schema() {
        let local = AgentMcpTransport::Local {
            command: vec!["npx".to_owned(), "-y".to_owned(), "server".to_owned()],
            environment: vec![("TOKEN".to_owned(), "abc".to_owned())],
        };
        assert_eq!(
            local.to_json(),
            serde_json::json!({
                "type": "local",
                "command": ["npx", "-y", "server"],
                "environment": {"TOKEN": "abc"}
            })
        );
        let remote = AgentMcpTransport::Remote {
            url: "https://example.com/mcp".to_owned(),
            headers: vec![("Authorization".to_owned(), "Bearer token".to_owned())],
        };
        assert_eq!(
            remote.to_json(),
            serde_json::json!({
                "type": "remote",
                "url": "https://example.com/mcp",
                "headers": {"Authorization": "Bearer token"}
            })
        );
        assert_eq!(
            AgentMcpTransport::remote("https://example.com/mcp").to_json(),
            serde_json::json!({"type": "remote", "url": "https://example.com/mcp"})
        );
    }

    #[test]
    fn loaded_catalog_clears_stale_pending_and_action_errors() {
        let mut state = McpState {
            servers: vec![server("old", AgentMcpStatus::Disabled)],
            loading: true,
            error: Some("offline".to_owned()),
            pending: BTreeMap::from([
                ("docs".to_owned(), McpPendingAction::Connecting),
                ("removed".to_owned(), McpPendingAction::Disconnecting),
            ]),
            action_error: Some(("removed".to_owned(), "failed".to_owned())),
            ..McpState::default()
        };
        state.apply_loaded(vec![server("docs", AgentMcpStatus::Connected)]);
        assert!(state.loaded);
        assert!(!state.loading);
        assert_eq!(state.error, None);
        assert_eq!(state.servers.len(), 1);
        assert_eq!(
            state.pending.get("docs"),
            Some(&McpPendingAction::Connecting)
        );
        assert!(!state.pending.contains_key("removed"));
        assert_eq!(state.action_error, None);
    }

    #[test]
    fn load_failure_keeps_last_known_servers_for_retry() {
        let mut state = McpState {
            servers: vec![server("docs", AgentMcpStatus::Connected)],
            loaded: true,
            loading: true,
            ..McpState::default()
        };
        state.fail_load("service offline".to_owned());
        assert!(!state.loading);
        assert!(state.loaded);
        assert_eq!(state.servers.len(), 1);
        assert_eq!(state.error.as_deref(), Some("service offline"));
    }
}
