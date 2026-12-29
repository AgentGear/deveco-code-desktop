use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rune::{Color, El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, TextInput};
use rune_theme_opencode::icons as ic;

use super::agent_changes::ReviewDecision;
use super::agent_sessions::unix_now;
use super::ai_mode::relative_time;
use super::ai_tools::workspace_file_references;
use super::pages::{self, PageHeader};
use super::{
    AgentItem, AiInspectorTab, App, WorkspaceMode, amber, blue_soft, green, line, mono, red,
    text_hi, text_low, text_mid, theme, ui,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AiLibraryKind {
    Code,
    Document,
    Image,
    Other,
}

impl AiLibraryKind {
    fn label(self) -> &'static str {
        match self {
            Self::Code => "代码",
            Self::Document => "文档",
            Self::Image => "图片",
            Self::Other => "其他",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Self::Code => &ic::CODE,
            Self::Document => &ic::FILE_DOCUMENT,
            Self::Image => &ic::PHOTO,
            Self::Other => &ic::ARCHIVE,
        }
    }

    fn color(self) -> Color {
        match self {
            Self::Code => blue_soft(),
            Self::Document => amber(),
            Self::Image => green(),
            Self::Other => text_low(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum AiLibraryFilter {
    #[default]
    All,
    Pending,
    Code,
    Document,
    Image,
}

impl AiLibraryFilter {
    pub(super) const ALL: [Self; 5] = [
        Self::All,
        Self::Pending,
        Self::Code,
        Self::Document,
        Self::Image,
    ];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Pending => "pending",
            Self::Code => "code",
            Self::Document => "document",
            Self::Image => "image",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Pending => "待审阅",
            Self::Code => "代码",
            Self::Document => "文档",
            Self::Image => "图片",
        }
    }

    pub(super) fn help(self) -> &'static str {
        match self {
            Self::All => "显示全部 AI 产物",
            Self::Pending => "只显示仍有待审阅改动的 AI 产物",
            Self::Code => "只显示源码与配置文件",
            Self::Document => "只显示文档与表格文件",
            Self::Image => "只显示图片资源",
        }
    }

    pub(super) fn matches(self, item: &AiLibraryItem) -> bool {
        match self {
            Self::All => true,
            Self::Pending => item.pending_review,
            Self::Code => item.kind == AiLibraryKind::Code,
            Self::Document => item.kind == AiLibraryKind::Document,
            Self::Image => item.kind == AiLibraryKind::Image,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AiLibraryItem {
    pub(super) relative_path: PathBuf,
    pub(super) kind: AiLibraryKind,
    pub(super) edits: usize,
    pub(super) added: usize,
    pub(super) removed: usize,
    pub(super) pending_review: bool,
    pub(super) decision: Option<String>,
    pub(super) updated_at: u64,
    pub(super) conversation_id: Option<String>,
    pub(super) conversation_title: String,
    pub(super) exists: bool,
    pub(super) last_action: String,
}

fn normalized_workspace_root(root: &str) -> String {
    root.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned()
}

fn same_workspace(candidate: &str, current: &str) -> bool {
    let candidate = normalized_workspace_root(candidate);
    !candidate.is_empty() && candidate == normalized_workspace_root(current)
}

fn normalized_tool_name(name: &str) -> String {
    name.chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_write_tool(name: &str) -> bool {
    matches!(
        normalized_tool_name(name).as_str(),
        "write"
            | "edit"
            | "applypatch"
            | "patch"
            | "multiedit"
            | "planwrite"
            | "createfile"
            | "writefile"
    )
}

fn tool_action_label(name: &str) -> &'static str {
    match normalized_tool_name(name).as_str() {
        "write" | "planwrite" | "createfile" | "writefile" => "写入",
        _ => "编辑",
    }
}

pub(super) fn classify_ai_library_kind(path: &Path) -> AiLibraryKind {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "c" | "cc" | "cpp"
        | "h" | "hpp" | "java" | "kt" | "kts" | "swift" | "cs" | "rb" | "php" | "sh" | "bash"
        | "zsh" | "fish" | "html" | "htm" | "css" | "scss" | "sass" | "less" | "json" | "json5"
        | "jsonc" | "toml" | "yaml" | "yml" | "xml" | "sql" | "vue" | "svelte" | "dart" | "lua"
        | "gradle" | "proto" | "graphql" | "gql" | "dockerfile" | "makefile" => AiLibraryKind::Code,
        "md" | "markdown" | "mdx" | "txt" | "rst" | "adoc" | "pdf" | "doc" | "docx" | "ppt"
        | "pptx" | "xls" | "xlsx" | "csv" | "tsv" => AiLibraryKind::Document,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "tif" | "tiff"
        | "heic" | "avif" => AiLibraryKind::Image,
        _ => AiLibraryKind::Other,
    }
}

fn library_query_matches(item: &AiLibraryItem, query: &str) -> bool {
    let terms = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if terms.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {} {}",
        item.relative_path.to_string_lossy(),
        item.conversation_title,
        item.last_action,
        item.decision.as_deref().unwrap_or(""),
        item.kind.label(),
    )
    .to_lowercase();
    terms.iter().all(|term| haystack.contains(term))
}

fn library_item_matches(
    item: &AiLibraryItem,
    filter: AiLibraryFilter,
    query: &str,
    conversation: Option<&str>,
) -> bool {
    filter.matches(item)
        && library_query_matches(item, query)
        && conversation
            .is_none_or(|conversation| item.conversation_id.as_deref() == Some(conversation))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AiLibrarySource {
    id: String,
    title: String,
    count: usize,
}

fn library_source_summaries<'a>(
    items: impl IntoIterator<Item = &'a AiLibraryItem>,
) -> Vec<AiLibrarySource> {
    let mut sources = Vec::<AiLibrarySource>::new();
    for item in items {
        let Some(id) = item
            .conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        if let Some(source) = sources.iter_mut().find(|source| source.id == id) {
            source.count += 1;
        } else {
            sources.push(AiLibrarySource {
                id: id.to_owned(),
                title: if item.conversation_title.trim().is_empty() {
                    "未命名会话".to_owned()
                } else {
                    item.conversation_title.trim().to_owned()
                },
                count: 1,
            });
        }
    }
    sources
}

fn visible_library_sources(
    mut sources: Vec<AiLibrarySource>,
    selected: Option<&str>,
) -> Vec<AiLibrarySource> {
    sources.retain(|source| source.count > 0 || selected == Some(source.id.as_str()));
    sources
}

fn truncate_for_reference_scan(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn update_library_source(
    item: &mut AiLibraryItem,
    conversation_id: &str,
    conversation_title: &str,
    updated_at: u64,
    exists: bool,
) {
    item.exists = exists;
    if updated_at >= item.updated_at {
        item.updated_at = updated_at;
        item.conversation_id = Some(conversation_id.to_owned());
        item.conversation_title = if conversation_title.trim().is_empty() {
            "未命名会话".to_owned()
        } else {
            conversation_title.trim().to_owned()
        };
    }
}

pub(super) fn collect_ai_library_items(s: &App) -> Vec<AiLibraryItem> {
    let root_text = s.workspace_root_string();
    if root_text.trim().is_empty() {
        return Vec::new();
    }
    let root = PathBuf::from(&root_text);
    let entries = s
        .workspace
        .as_ref()
        .map(|workspace| workspace.snapshot().entries.clone())
        .unwrap_or_default();
    let mut items = HashMap::<String, AiLibraryItem>::new();

    for conversation in &s.agent_sessions.conversations {
        if !same_workspace(&conversation.workspace_root, &root_text) {
            continue;
        }
        for entry in &conversation.items {
            let AgentItem::Tool {
                name,
                status,
                title,
                command,
                detail,
                ..
            } = entry
            else {
                continue;
            };
            if status == "error" || !is_write_tool(name) {
                continue;
            }
            let command_text = command.as_deref().unwrap_or("");
            let detail_text = detail
                .as_deref()
                .map(|detail| truncate_for_reference_scan(detail, 1800))
                .unwrap_or("");
            let scan = format!("{title} {command_text} {detail_text}");
            let references = workspace_file_references(&scan, &root, &entries, 8);
            for relative_path in references {
                let key = relative_path.to_string_lossy().replace('\\', "/");
                let action = tool_action_label(name);
                let exists = root.join(&relative_path).is_file();
                let item = items.entry(key).or_insert_with(|| AiLibraryItem {
                    kind: classify_ai_library_kind(&relative_path),
                    relative_path,
                    edits: 0,
                    added: 0,
                    removed: 0,
                    pending_review: false,
                    decision: None,
                    updated_at: 0,
                    conversation_id: None,
                    conversation_title: String::new(),
                    exists,
                    last_action: String::new(),
                });
                item.edits += 1;
                item.last_action = action.to_owned();
                update_library_source(
                    item,
                    &conversation.id,
                    &conversation.title,
                    conversation.updated_at,
                    exists,
                );
            }
        }
    }

    for review in &s.change_reviews {
        if !same_workspace(&review.workspace_root.to_string_lossy(), &root_text) {
            continue;
        }
        let conversation = review
            .conversation_id
            .as_deref()
            .and_then(|id| s.agent_sessions.find(id));
        let conversation_id = review
            .conversation_id
            .clone()
            .unwrap_or_else(|| "change-review".to_owned());
        let conversation_title = conversation
            .map(|conversation| conversation.title.clone())
            .unwrap_or_else(|| "变更审阅".to_owned());
        let updated_at = conversation.map_or(0, |conversation| conversation.updated_at);
        for file in &review.files {
            let key = file.relative_path.to_string_lossy().replace('\\', "/");
            let exists = root.join(&file.relative_path).is_file();
            let item = items.entry(key).or_insert_with(|| AiLibraryItem {
                kind: classify_ai_library_kind(&file.relative_path),
                relative_path: file.relative_path.clone(),
                edits: 0,
                added: 0,
                removed: 0,
                pending_review: false,
                decision: None,
                updated_at: 0,
                conversation_id: None,
                conversation_title: String::new(),
                exists,
                last_action: "审阅".to_owned(),
            });
            item.added = item.added.max(file.diff.added);
            item.removed = item.removed.max(file.diff.removed);
            item.decision = Some(file.decision.label().to_owned());
            item.pending_review = item.pending_review
                || matches!(
                    file.decision,
                    ReviewDecision::Pending | ReviewDecision::Partial
                );
            update_library_source(
                item,
                &conversation_id,
                &conversation_title,
                updated_at,
                exists,
            );
        }
    }

    let mut items = items.into_values().collect::<Vec<_>>();
    items.sort_by(|left, right| {
        right
            .pending_review
            .cmp(&left.pending_review)
            .then_with(|| right.updated_at.cmp(&left.updated_at))
            .then_with(|| left.relative_path.cmp(&right.relative_path))
    });
    items
}

impl App {
    pub(super) fn open_ai_library_page(&mut self, tx: &mut Tx) {
        if self.ai_prompt_history.is_search_open() {
            self.cancel_ai_prompt_history_search(tx);
        }
        self.close_ai_prompt_reference_popovers();
        self.close_feature_pages();
        self.settings_open = false;
        self.ai_library_search.replace_text("");
        self.ai_library_filter = AiLibraryFilter::All;
        self.ai_library_conversation = None;
        self.ai_library_open = true;
        tx.animated();
    }

    pub(super) fn close_ai_library_page_state(&mut self) {
        self.ai_library_open = false;
        self.ai_library_search.replace_text("");
        self.ai_library_filter = AiLibraryFilter::All;
        self.ai_library_conversation = None;
    }

    pub(super) fn set_ai_library_filter(&mut self, filter: AiLibraryFilter) {
        self.ai_library_filter = filter;
    }

    pub(super) fn set_ai_library_conversation(&mut self, conversation: Option<String>) {
        self.ai_library_conversation = conversation;
    }

    pub(super) fn open_ai_library_item(&mut self, relative_path: PathBuf, tx: &mut Tx) {
        let root = self.workspace_root_string();
        if !root.trim().is_empty() && !Path::new(&root).join(&relative_path).is_file() {
            self.notice = Some(format!("文件已不存在：{}", relative_path.display()));
            return;
        }
        self.close_ai_library_page_state();
        if !self.open_relative_path(relative_path.clone(), None)
            && !self.open_agent_file_relative_path(relative_path.clone())
        {
            self.notice = Some(format!("无法打开 {}", relative_path.display()));
            return;
        }
        self.show_ai_inspector_tab(AiInspectorTab::Editor);
        self.notice = Some(format!(
            "已在检查器编辑器中打开 {}",
            relative_path.display()
        ));
        self.focus_editor(tx);
        tx.animated();
    }

    #[cfg(debug_assertions)]
    pub(super) fn install_debug_library(&mut self, tx: &mut Tx) {
        let root = self.workspace_root_string();
        if root.is_empty() {
            self.workspace_mode = WorkspaceMode::Ai;
            return;
        }
        self.agent_sessions
            .conversations
            .retain(|conversation| conversation.workspace_root != root);
        let now = unix_now();
        let mut polish = super::agent_sessions::AgentConversation::create(&root);
        polish.id = "debug-library-polish".to_owned();
        polish.title = "打磨欢迎页与输入区".to_owned();
        polish.created_at = now.saturating_sub(5400);
        polish.updated_at = now.saturating_sub(45);
        polish.items = vec![
            AgentItem::User {
                text: "调整欢迎页光影并更新资料库页面。".to_owned(),
                context: Vec::new(),
                message_id: Some("msg_debug_library_polish".to_owned()),
                images: Vec::new(),
            },
            AgentItem::Tool {
                name: "write".to_owned(),
                status: "completed".to_owned(),
                title: "写入 packages/app/src/app/ai_library.rs".to_owned(),
                detail: None,
                command: None,
                subtask: None,
                duration_ms: Some(820),
            },
            AgentItem::Tool {
                name: "edit".to_owned(),
                status: "completed".to_owned(),
                title: "编辑 packages/app/src/app/ai_mode.rs".to_owned(),
                detail: None,
                command: None,
                subtask: None,
                duration_ms: Some(310),
            },
            AgentItem::Tool {
                name: "edit".to_owned(),
                status: "completed".to_owned(),
                title: "更新 docs/project-structure.html".to_owned(),
                detail: None,
                command: None,
                subtask: None,
                duration_ms: Some(190),
            },
        ];
        self.agent_sessions.upsert(polish);

        let mut release = super::agent_sessions::AgentConversation::create(&root);
        release.id = "debug-library-release".to_owned();
        release.title = "整理图标与发布材料".to_owned();
        release.created_at = now.saturating_sub(7200);
        release.updated_at = now.saturating_sub(480);
        release.items = vec![
            AgentItem::User {
                text: "更新应用图标与说明文档。".to_owned(),
                context: Vec::new(),
                message_id: Some("msg_debug_library_release".to_owned()),
                images: Vec::new(),
            },
            AgentItem::Tool {
                name: "write".to_owned(),
                status: "completed".to_owned(),
                title: "写入 packaging/AppIcon.png".to_owned(),
                detail: None,
                command: None,
                subtask: None,
                duration_ms: Some(120),
            },
            AgentItem::Tool {
                name: "edit".to_owned(),
                status: "completed".to_owned(),
                title: "编辑 README.md".to_owned(),
                detail: None,
                command: None,
                subtask: None,
                duration_ms: Some(240),
            },
        ];
        self.agent_sessions.upsert(release);

        let diff = |added, removed| deveco_core::ReviewDiff {
            lines: Vec::new(),
            hunks: Vec::new(),
            added,
            removed,
            truncated: false,
        };
        let review = super::agent_changes::ChangeReview {
            id: "debug-library-review".to_owned(),
            conversation_id: Some("debug-library-polish".to_owned()),
            workspace_root: PathBuf::from(&root),
            files: vec![
                super::agent_changes::ReviewedFile {
                    relative_path: PathBuf::from("packages/app/src/app/ai_library.rs"),
                    before: None,
                    after: None,
                    diff: diff(186, 0),
                    decision: ReviewDecision::Pending,
                    hunk_decisions: Vec::new(),
                },
                super::agent_changes::ReviewedFile {
                    relative_path: PathBuf::from("docs/project-structure.html"),
                    before: None,
                    after: None,
                    diff: diff(12, 3),
                    decision: ReviewDecision::Accepted,
                    hunk_decisions: Vec::new(),
                },
            ],
            complete: true,
            anchor_item_count: self
                .agent_sessions
                .find("debug-library-polish")
                .map_or(0, |conversation| conversation.items.len()),
        };
        self.change_reviews
            .retain(|review| review.id != "debug-library-review");
        self.change_reviews.push_front(review);
        self.workspace_mode = WorkspaceMode::Ai;
        self.open_ai_library_page(tx);
    }
}

fn library_filter_chip(label: String, active: bool, filter: AiLibraryFilter) -> El {
    row()
        .key(format!("ai-library-filter-{}", filter.key()))
        .h(24.0)
        .px(7.0)
        .center_y()
        .radius(6.0)
        .fill(if active {
            blue_soft().alpha(0.16)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(Color::WHITE.alpha(0.06))
        .press_fill(Color::WHITE.alpha(0.09))
        .press_scale(0.96)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(label.clone())
        .help(filter.help())
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.set_ai_library_filter(filter);
            tx.animated();
        })
        .child(
            text(label)
                .font(ui(8.0, if active { 620.0 } else { 480.0 }))
                .color(if active { blue_soft() } else { text_mid() }),
        )
}

fn library_source_chip(
    key: String,
    label: String,
    active: bool,
    conversation: Option<String>,
    help: &'static str,
) -> El {
    let accent = theme::brand_cyan();
    row()
        .key(key)
        .h(24.0)
        .px(7.0)
        .center_y()
        .radius(6.0)
        .fill(if active {
            accent.alpha(0.14)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(accent.alpha(0.09))
        .press_fill(accent.alpha(0.18))
        .press_scale(0.96)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(label.clone())
        .help(help)
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.set_ai_library_conversation(conversation.clone());
            tx.animated();
        })
        .child(
            text(label)
                .font(ui(8.0, if active { 590.0 } else { 460.0 }))
                .color(if active { accent } else { text_mid() })
                .max_w(198.0)
                .truncate(),
        )
}

fn library_badge(label: impl Into<String>, color: Color) -> El {
    text(label.into())
        .font(ui(7.8, 560.0))
        .color(color)
        .px(5.0)
        .py(1.5)
        .radius(4.0)
        .fill(color.alpha(0.12))
}

fn library_empty_state() -> El {
    col()
        .key("ai-library-empty")
        .w_full()
        .py(36.0)
        .gap(8.0)
        .items_center()
        .child(
            el().size(38.0, 38.0)
                .center()
                .radius(10.0)
                .fill(blue_soft().alpha(0.12))
                .child(icon(&ic::ARCHIVE, 18.0).color(blue_soft())),
        )
        .child(
            text("当前工作区还没有 AI 产物")
                .font(ui(10.4, 600.0))
                .color(text_hi()),
        )
        .child(
            text(
                "让 DevEco Code 写入、编辑或审阅文件后，产物会汇总在这里，可按类型筛选并直接打开。",
            )
            .font(ui(8.8, 440.0))
            .color(text_low())
            .max_w(480.0)
            .wrap(),
        )
}

fn library_no_matches_state() -> El {
    row()
        .key("ai-library-no-matches")
        .w_full()
        .min_h(48.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .child(icon(&ic::MAGNIFYING_GLASS, 14.0).color(text_low()))
        .child(
            text("没有匹配的 AI 产物，试试更短的关键词、切换类型或来源会话")
                .font(ui(9.0, 460.0))
                .color(text_low()),
        )
}

fn library_row(index: usize, item: &AiLibraryItem, now: u64) -> El {
    let kind = item.kind;
    let file_name = item
        .relative_path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| item.relative_path.to_string_lossy().into_owned());
    let relative = item.relative_path.to_string_lossy().replace('\\', "/");
    let open_path = item.relative_path.clone();
    let mut meta = row().w_full().min_w(0.0).gap(6.0).center_y();
    meta = meta.child(
        text(relative.clone())
            .font(mono(7.7))
            .color(text_low())
            .grow(1.0)
            .min_w(0.0)
            .truncate()
            .help(relative.clone()),
    );
    if !item.conversation_title.is_empty() {
        meta = meta.child(
            text(format!("最近来自《{}》", item.conversation_title))
                .font(ui(7.8, 430.0))
                .color(text_low())
                .max_w(190.0)
                .truncate()
                .help(item.conversation_title.clone()),
        );
    }
    if item.updated_at > 0 {
        meta = meta.child(
            text(relative_time(item.updated_at, now))
                .font(mono(7.6))
                .color(text_low()),
        );
    }

    let mut title_row = row().w_full().min_w(0.0).gap(6.0).center_y();
    title_row = title_row.child(
        text(file_name.clone())
            .font(ui(9.8, 580.0))
            .color(if item.exists { text_hi() } else { text_mid() })
            .truncate()
            .help(file_name),
    );
    if item.pending_review {
        title_row = title_row.child(library_badge("待审阅", amber()));
    } else if let Some(decision) = item.decision.as_deref() {
        let color = match decision {
            "已接受" => green(),
            "已回滚" => red(),
            _ => text_low(),
        };
        title_row = title_row.child(library_badge(decision.to_owned(), color));
    }
    if item.added > 0 || item.removed > 0 {
        title_row = title_row.child(library_badge(
            format!("+{} −{}", item.added, item.removed),
            if item.removed > 0 { amber() } else { green() },
        ));
    } else if item.edits > 0 {
        title_row = title_row.child(library_badge(
            format!("{} 次{}", item.edits, item.last_action),
            blue_soft(),
        ));
    }
    title_row = title_row.child(el().grow(1.0));
    title_row = title_row.child(library_badge(kind.label(), kind.color()));

    let mut entry = row()
        .key(format!("ai-library-row-{index}"))
        .w_full()
        .min_h(54.0)
        .px(8.0)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .radius(8.0)
        .hover_fill(Color::WHITE.alpha(0.045))
        .press_fill(Color::WHITE.alpha(0.075))
        .press_scale(0.995)
        .focusable(item.exists)
        .disabled(!item.exists)
        .role("button")
        .label(format!("打开 AI 产物 {relative}"))
        .help(if item.exists {
            format!("在检查器编辑器中打开 {relative}")
        } else {
            format!("文件已从工作区移除：{relative}")
        })
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.open_ai_library_item(open_path.clone(), tx);
        })
        .child(
            el().size(32.0, 32.0)
                .center()
                .radius(8.0)
                .fill(kind.color().alpha(0.14))
                .child(icon(kind.icon(), 15.0).color(kind.color())),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(title_row)
                .child(meta),
        );
    entry = entry.child(if item.exists {
        row()
            .size(26.0, 26.0)
            .center()
            .radius(6.0)
            .fill(Color::WHITE.alpha(0.04))
            .child(icon(&ic::ARROW_UP_RIGHT, 12.0).color(text_low()))
    } else {
        library_badge("已移除", text_low())
    });
    entry
}

pub(super) fn library_page(s: &App, k: &Kit) -> El {
    let all = collect_ai_library_items(s);
    let query = s.ai_library_search.text.trim();
    let base = all
        .iter()
        .filter(|item| s.ai_library_filter.matches(item) && library_query_matches(item, query))
        .collect::<Vec<_>>();
    let conversation = s.ai_library_conversation.as_deref();
    let filtered = all
        .iter()
        .filter(|item| library_item_matches(item, s.ai_library_filter, query, conversation))
        .collect::<Vec<_>>();
    let mut sources = library_source_summaries(all.iter());
    for source in &mut sources {
        source.count = base
            .iter()
            .filter(|item| item.conversation_id.as_deref() == Some(source.id.as_str()))
            .count();
    }
    let sources = visible_library_sources(sources, conversation);
    let pending = all.iter().filter(|item| item.pending_review).count();
    let counts = |filter: AiLibraryFilter| all.iter().filter(|item| filter.matches(item)).count();
    let searching =
        !query.is_empty() || s.ai_library_filter != AiLibraryFilter::All || conversation.is_some();
    let workspace_name = s.workspace.as_ref().map_or_else(
        || "未打开工作区".to_owned(),
        |workspace| workspace.snapshot().name.clone(),
    );
    let mut actions = Vec::new();
    if pending > 0 {
        actions.push(
            Button::new(format!("待审阅 {pending}"))
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut App, tx: &mut Tx| {
                    s.close_ai_library_page_state();
                    s.workspace_mode = WorkspaceMode::Ai;
                    s.show_ai_inspector_tab(AiInspectorTab::Changes);
                    tx.animated();
                })
                .build(k)
                .key("ai-library-open-changes"),
        );
    }
    let header = PageHeader {
        key: "library",
        icon: &ic::ARCHIVE,
        accent: if pending > 0 { amber() } else { blue_soft() },
        title: "资料库".to_owned(),
        subtitle: format!("{workspace_name} · 汇总 DevEco Code 写入、修改与审阅过的文件"),
        badge: Some((
            if all.is_empty() {
                "暂无".to_owned()
            } else if pending > 0 {
                format!("{} 项 · {pending} 待审阅", all.len())
            } else {
                format!("{} 项", all.len())
            },
            if pending > 0 { amber() } else { blue_soft() },
        )),
        back_key: "ai-library-back",
        back_help: "返回对话（Esc）",
        on_back: |s: &mut App, tx: &mut Tx| {
            s.close_ai_library_page_state();
            tx.focus("ai-prompt", true);
            tx.animated();
        },
        actions,
    };
    let search_bar = row().w_full().child(
        TextInput::new(&s.ai_library_search)
            .label("筛选 AI 产物")
            .placeholder("搜索路径、会话名称或操作，多个词用空格分隔…")
            .leading_icon(&ic::MAGNIFYING_GLASS)
            .leading_icon_size(13.0)
            .width(None)
            .clear_button()
            .clear_button_label("清除 AI 产物筛选")
            .on_action(|s: &mut App, tx: &mut Tx| {
                s.ai_library_search.replace_text("");
                tx.focus("ai-library-search-input", true);
                tx.animated();
            })
            .on_edit(|s: &mut App| &mut s.ai_library_search)
            .on_change(|_s: &mut App, tx: &mut Tx| {
                tx.animated();
            })
            .build(k)
            .key("ai-library-search-input"),
    );
    let filter_bar = row()
        .w_full()
        .gap(4.0)
        .center_y()
        .children(AiLibraryFilter::ALL.iter().map(|&filter| {
            library_filter_chip(
                format!("{} {}", filter.label(), counts(filter)),
                s.ai_library_filter == filter,
                filter,
            )
        }))
        .child(el().grow(1.0))
        .child(
            text(if searching {
                format!("显示 {} / {} 项", filtered.len(), all.len())
            } else {
                format!("当前工作区 · {} 项 AI 产物", all.len())
            })
            .font(ui(8.8, 500.0))
            .color(text_low()),
        );
    let source_bar = if sources.len() > 1 || conversation.is_some() {
        let mut chips = row()
            .w_full()
            .min_w(0.0)
            .gap(4.0)
            .center_y()
            .flex_wrap()
            .child(text("来源").font(ui(8.0, 540.0)).color(text_low()).mr(2.0))
            .child(library_source_chip(
                "ai-library-source-all".to_owned(),
                format!("全部会话 {}", base.len()),
                conversation.is_none(),
                None,
                "显示所有来源会话生成的 AI 产物",
            ));
        for (index, source) in sources.iter().enumerate() {
            chips = chips.child(library_source_chip(
                format!("ai-library-source-{index}"),
                format!("{} {}", source.title, source.count),
                conversation == Some(source.id.as_str()),
                Some(source.id.clone()),
                "只显示该会话生成的 AI 产物",
            ));
        }
        Some(chips)
    } else {
        None
    };

    let mut content = col()
        .key("ai-library-content-column")
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(search_bar)
        .child(filter_bar);
    if let Some(source_bar) = source_bar {
        content = content.child(source_bar);
    }
    if all.is_empty() {
        content = content.child(pages::empty_card(library_empty_state()));
    } else if filtered.is_empty() {
        content = content.child(
            pages::content_card()
                .key("ai-library-list-card")
                .child(library_no_matches_state()),
        );
    } else {
        let now = unix_now();
        let mut list = col().key("ai-library-list").w_full().min_w(0.0).gap(2.0);
        for (index, item) in filtered.iter().enumerate() {
            list = list.child(library_row(index, item, now));
            if index + 1 < filtered.len() {
                list = list.child(el().w_full().h(1.0).fill(line().alpha(0.55)));
            }
        }
        content = content.child(
            pages::content_card()
                .key("ai-library-list-card")
                .child(list),
        );
    }
    pages::page_frame(header, content)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, kind: AiLibraryKind, pending: bool, updated_at: u64) -> AiLibraryItem {
        AiLibraryItem {
            relative_path: PathBuf::from(path),
            kind,
            edits: 1,
            added: 0,
            removed: 0,
            pending_review: pending,
            decision: pending.then(|| "待审阅".to_owned()),
            updated_at,
            conversation_id: Some("c1".to_owned()),
            conversation_title: "优化欢迎页".to_owned(),
            exists: true,
            last_action: "编辑".to_owned(),
        }
    }

    #[test]
    fn classifies_common_artifact_extensions() {
        assert_eq!(
            classify_ai_library_kind(Path::new("src/app.ts")),
            AiLibraryKind::Code
        );
        assert_eq!(
            classify_ai_library_kind(Path::new("README.MD")),
            AiLibraryKind::Document
        );
        assert_eq!(
            classify_ai_library_kind(Path::new("assets/icon.png")),
            AiLibraryKind::Image
        );
        assert_eq!(
            classify_ai_library_kind(Path::new("build/archive.bin")),
            AiLibraryKind::Other
        );
    }

    #[test]
    fn query_matches_path_conversation_and_action_with_and_terms() {
        let item = item(
            "packages/app/src/app/ai_mode.rs",
            AiLibraryKind::Code,
            false,
            10,
        );
        assert!(library_query_matches(&item, ""));
        assert!(library_query_matches(&item, "AI_MODE 欢迎页"));
        assert!(library_query_matches(&item, "编辑"));
        assert!(!library_query_matches(&item, "ai_mode missing-term"));
    }

    #[test]
    fn conversation_filter_combines_with_type_and_query() {
        let first = item("src/app.rs", AiLibraryKind::Code, false, 10);
        let mut second = item("README.md", AiLibraryKind::Document, false, 20);
        second.conversation_id = Some("c2".to_owned());
        second.conversation_title = "发布准备".to_owned();

        assert!(library_item_matches(
            &first,
            AiLibraryFilter::Code,
            "app",
            Some("c1")
        ));
        assert!(!library_item_matches(
            &first,
            AiLibraryFilter::Code,
            "app",
            Some("c2")
        ));
        assert!(!library_item_matches(
            &second,
            AiLibraryFilter::Code,
            "",
            Some("c2")
        ));
        assert!(library_item_matches(
            &second,
            AiLibraryFilter::Document,
            "README",
            Some("c2")
        ));

        let sources = library_source_summaries([&first, &second]);
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].id, "c1");
        assert_eq!(sources[0].title, "优化欢迎页");
        assert_eq!(sources[1].count, 1);
    }

    #[test]
    fn source_summaries_hide_empty_unselected_conversations() {
        let sources = vec![
            AiLibrarySource {
                id: "c1".to_owned(),
                title: "优化欢迎页".to_owned(),
                count: 2,
            },
            AiLibrarySource {
                id: "c2".to_owned(),
                title: "发布准备".to_owned(),
                count: 0,
            },
            AiLibrarySource {
                id: "c3".to_owned(),
                title: "图标整理".to_owned(),
                count: 1,
            },
        ];
        let ids = |sources: Vec<AiLibrarySource>| {
            sources
                .into_iter()
                .map(|source| source.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(visible_library_sources(sources.clone(), None)),
            vec!["c1", "c3"]
        );
        assert_eq!(
            ids(visible_library_sources(sources, Some("c2"))),
            vec!["c1", "c2", "c3"]
        );
    }

    #[test]
    fn filters_split_pending_and_kinds() {
        let pending = item("src/a.rs", AiLibraryKind::Code, true, 20);
        let document = item("README.md", AiLibraryKind::Document, false, 10);
        assert!(AiLibraryFilter::All.matches(&pending));
        assert!(AiLibraryFilter::Pending.matches(&pending));
        assert!(!AiLibraryFilter::Pending.matches(&document));
        assert!(AiLibraryFilter::Code.matches(&pending));
        assert!(AiLibraryFilter::Document.matches(&document));
        assert!(!AiLibraryFilter::Image.matches(&document));
    }

    #[test]
    fn write_tool_detection_covers_patch_variants() {
        assert!(is_write_tool("write"));
        assert!(is_write_tool("apply_patch"));
        assert!(is_write_tool("MultiEdit"));
        assert!(!is_write_tool("read"));
        assert!(!is_write_tool("bash"));
        assert_eq!(tool_action_label("write"), "写入");
        assert_eq!(tool_action_label("edit"), "编辑");
    }
}
