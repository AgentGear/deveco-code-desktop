use std::collections::{HashMap, HashSet};
use std::path::Path;

use rune::{Color, El, Icon, Key, KeyEvent, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};
use rune_theme_opencode::icons as ic;

use super::agent_notifications::{AgentNotification, AgentNotificationKind};
use super::agent_sessions::{AgentConversation, unix_now};
use super::ai_mode::{badge, relative_time};
use super::pages;
use super::{
    AgentItem, AgentPhase, App, WorkspaceMode, blue, blue_soft, mono, orange, text_hi, text_low,
    text_mid, ui,
};

const MAX_RECENT_ACTIVITY_ITEMS: usize = 5;
const MAX_PREVIEW_CHARS: usize = 88;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkspaceActivityKind {
    Attention,
    Working,
    Unread,
    Recent,
}

impl WorkspaceActivityKind {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Attention => "attention",
            Self::Working => "working",
            Self::Unread => "unread",
            Self::Recent => "recent",
        }
    }

    pub(super) fn section_label(self) -> &'static str {
        match self {
            Self::Attention => "需要处理",
            Self::Working => "运行中",
            Self::Unread => "未读",
            Self::Recent => "最近",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorkspaceActivityItem {
    pub(super) key: String,
    pub(super) kind: WorkspaceActivityKind,
    pub(super) conversation_id: String,
    pub(super) workspace_root: String,
    pub(super) workspace_name: String,
    pub(super) title: String,
    pub(super) detail: String,
    pub(super) badge: String,
    pub(super) notification_id: Option<u64>,
    pub(super) request_id: Option<String>,
    pub(super) updated_at: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct WorkspaceActivitySummary {
    pub(super) attention: usize,
    pub(super) working: usize,
    pub(super) unread: usize,
    pub(super) queued: usize,
    pub(super) sessions: usize,
    pub(super) last_activity_at: u64,
}

impl WorkspaceActivitySummary {
    pub(super) fn has_activity(&self) -> bool {
        self.attention > 0 || self.working > 0 || self.unread > 0 || self.queued > 0
    }

    pub(super) fn compact_badge(&self) -> Option<(String, Color)> {
        if self.attention > 0 {
            Some((format!("{} 待处理", self.attention), orange()))
        } else if self.working > 0 {
            Some((format!("{} 运行中", self.working), blue()))
        } else if self.unread > 0 {
            Some((format!("{} 未读", self.unread), blue_soft()))
        } else if self.queued > 0 {
            Some((format!("{} 排队", self.queued), text_low()))
        } else {
            None
        }
    }

    fn merge(&mut self, other: &Self) {
        self.attention = self.attention.saturating_add(other.attention);
        self.working = self.working.saturating_add(other.working);
        self.unread = self.unread.saturating_add(other.unread);
        self.queued = self.queued.saturating_add(other.queued);
        self.sessions = self.sessions.saturating_add(other.sessions);
        self.last_activity_at = self.last_activity_at.max(other.last_activity_at);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct WorkspaceActivitySnapshot {
    pub(super) items: Vec<WorkspaceActivityItem>,
    summaries: HashMap<String, WorkspaceActivitySummary>,
    pub(super) overall: WorkspaceActivitySummary,
}

impl WorkspaceActivitySnapshot {
    pub(super) fn summary(&self, root: &str) -> WorkspaceActivitySummary {
        self.summaries.get(root).cloned().unwrap_or_default()
    }

    pub(super) fn count_for_kind(&self, kind: WorkspaceActivityKind) -> usize {
        self.items.iter().filter(|item| item.kind == kind).count()
    }
}

#[derive(Clone, Debug, Default)]
struct ActiveRunInfo {
    workspace_root: String,
    conversation_id: Option<String>,
    busy: bool,
    queued: usize,
    automated: bool,
}

pub(super) fn snapshot(s: &App) -> WorkspaceActivitySnapshot {
    let notifications = s.agent_notifications.items().collect::<Vec<_>>();
    let current_root = s
        .workspace
        .as_ref()
        .map(|workspace| workspace.root().to_string_lossy().into_owned())
        .unwrap_or_default();
    let current_name = s
        .workspace
        .as_ref()
        .map(|workspace| workspace.snapshot().name.clone());
    let queued = s
        .agent_prompt_queue
        .items()
        .filter(|item| s.active_conversation.as_deref() == Some(item.conversation_id.as_str()))
        .count();
    let active = ActiveRunInfo {
        workspace_root: current_root.clone(),
        conversation_id: s.active_conversation.clone(),
        busy: s.agent_phase == AgentPhase::Busy
            || s.agent_command_pending.is_some()
            || s.agent_compaction_pending.is_some()
            || s.agent_revert_pending.is_some(),
        queued,
        automated: s.active_automation.is_some(),
    };
    build_snapshot(
        &s.agent_sessions.conversations,
        &notifications,
        &active,
        &current_root,
        current_name.as_deref(),
    )
}

fn build_snapshot(
    conversations: &[AgentConversation],
    notifications: &[&AgentNotification],
    active: &ActiveRunInfo,
    current_root: &str,
    current_name: Option<&str>,
) -> WorkspaceActivitySnapshot {
    let conversation_by_id = conversations
        .iter()
        .map(|conversation| (conversation.id.as_str(), conversation))
        .collect::<HashMap<_, _>>();
    let mut summaries: HashMap<String, WorkspaceActivitySummary> = HashMap::new();
    let mut items = Vec::new();
    let mut attention_conversations = HashSet::new();
    let mut listed_conversations = HashSet::new();

    let mut pending = notifications
        .iter()
        .copied()
        .filter(|notification| notification.kind.is_request() && !notification.resolved)
        .filter_map(|notification| {
            let conversation = conversation_by_id
                .get(notification.conversation_id.as_str())
                .copied()?;
            (conversation.archived_at.is_none()).then_some((notification, conversation))
        })
        .collect::<Vec<_>>();
    pending.sort_by(|(left, _), (right, _)| {
        right
            .created_at
            .cmp(&left.created_at)
            .then_with(|| right.id.cmp(&left.id))
    });
    for (notification, conversation) in pending {
        let root = activity_workspace_root(conversation, notification);
        if root.is_empty() {
            continue;
        }
        let updated_at = notification.created_at.max(conversation.updated_at);
        let summary = summaries.entry(root.to_owned()).or_default();
        summary.attention += 1;
        summary.last_activity_at = summary.last_activity_at.max(updated_at);
        attention_conversations.insert(conversation.id.clone());
        listed_conversations.insert(conversation.id.clone());
        let badge = match notification.kind {
            AgentNotificationKind::Permission => "授权",
            AgentNotificationKind::Question => "等待回答",
            _ => "待处理",
        };
        let title = activity_conversation_title(conversation, &notification.title);
        let detail = if notification.body.trim().is_empty() {
            format!("{} · 点击打开会话处理", notification.kind.label())
        } else {
            notification.body.clone()
        };
        items.push(WorkspaceActivityItem {
            key: format!("attention-{}", notification.id),
            kind: WorkspaceActivityKind::Attention,
            conversation_id: conversation.id.clone(),
            workspace_root: root.to_owned(),
            workspace_name: display_workspace_name(root, current_root, current_name),
            title,
            detail,
            badge: badge.to_owned(),
            notification_id: Some(notification.id),
            request_id: notification.request_id.clone(),
            updated_at,
        });
    }

    if active.busy && !active.workspace_root.is_empty() {
        let attention_active = active
            .conversation_id
            .as_deref()
            .is_some_and(|id| attention_conversations.contains(id));
        if !attention_active {
            let conversation = active
                .conversation_id
                .as_deref()
                .and_then(|id| conversation_by_id.get(id).copied());
            let updated_at = conversation.map_or_else(unix_now, |entry| entry.updated_at);
            let summary = summaries.entry(active.workspace_root.clone()).or_default();
            summary.working += 1;
            summary.last_activity_at = summary.last_activity_at.max(updated_at);
            if let Some(conversation) = conversation {
                listed_conversations.insert(conversation.id.clone());
            }
            let title = conversation
                .map(|entry| activity_conversation_title(entry, ""))
                .unwrap_or_else(|| "当前任务正在运行".to_owned());
            let detail = conversation
                .map(conversation_preview)
                .unwrap_or_else(|| "正在处理当前工作区任务".to_owned());
            items.push(WorkspaceActivityItem {
                key: "working-current".to_owned(),
                kind: WorkspaceActivityKind::Working,
                conversation_id: active.conversation_id.clone().unwrap_or_default(),
                workspace_root: active.workspace_root.clone(),
                workspace_name: display_workspace_name(
                    &active.workspace_root,
                    current_root,
                    current_name,
                ),
                title,
                detail,
                badge: if active.automated {
                    "自动化运行中".to_owned()
                } else {
                    "运行中".to_owned()
                },
                notification_id: None,
                request_id: None,
                updated_at,
            });
        }
    }

    if active.queued > 0 && !active.workspace_root.is_empty() {
        summaries
            .entry(active.workspace_root.clone())
            .or_default()
            .queued = active.queued;
    }

    for conversation in conversations {
        let root = conversation.workspace_root.trim();
        if root.is_empty() {
            continue;
        }
        let summary = summaries.entry(root.to_owned()).or_default();
        summary.last_activity_at = summary.last_activity_at.max(conversation.updated_at);
        if conversation.archived_at.is_some() {
            continue;
        }
        summary.sessions += 1;
        let unread_notification_at = notifications
            .iter()
            .filter(|notification| {
                !notification.read && notification.conversation_id == conversation.id
            })
            .map(|notification| notification.created_at)
            .max();
        let unread =
            conversation.unread || unread_notification_at.is_some_and(|created_at| created_at > 0);
        if !unread
            || conversation.muted
            || attention_conversations.contains(&conversation.id)
            || listed_conversations.contains(&conversation.id)
        {
            continue;
        }
        summary.unread += 1;
        listed_conversations.insert(conversation.id.clone());
        let updated_at = conversation
            .updated_at
            .max(unread_notification_at.unwrap_or(0));
        items.push(WorkspaceActivityItem {
            key: format!("unread-{}", conversation.id),
            kind: WorkspaceActivityKind::Unread,
            conversation_id: conversation.id.clone(),
            workspace_root: root.to_owned(),
            workspace_name: display_workspace_name(root, current_root, current_name),
            title: activity_conversation_title(conversation, ""),
            detail: conversation_preview(conversation),
            badge: "未读".to_owned(),
            notification_id: None,
            request_id: None,
            updated_at,
        });
    }

    let mut recent = conversations
        .iter()
        .filter(|conversation| {
            conversation.archived_at.is_none()
                && !conversation.workspace_root.trim().is_empty()
                && !listed_conversations.contains(&conversation.id)
        })
        .collect::<Vec<_>>();
    recent.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| right.created_at.cmp(&left.created_at))
    });
    for conversation in recent.into_iter().take(MAX_RECENT_ACTIVITY_ITEMS) {
        let root = conversation.workspace_root.trim();
        items.push(WorkspaceActivityItem {
            key: format!("recent-{}", conversation.id),
            kind: WorkspaceActivityKind::Recent,
            conversation_id: conversation.id.clone(),
            workspace_root: root.to_owned(),
            workspace_name: display_workspace_name(root, current_root, current_name),
            title: activity_conversation_title(conversation, ""),
            detail: conversation_preview(conversation),
            badge: "最近".to_owned(),
            notification_id: None,
            request_id: None,
            updated_at: conversation.updated_at,
        });
    }

    let mut overall = WorkspaceActivitySummary::default();
    for summary in summaries.values() {
        overall.merge(summary);
    }
    WorkspaceActivitySnapshot {
        items,
        summaries,
        overall,
    }
}

fn activity_workspace_root<'a>(
    conversation: &'a AgentConversation,
    notification: &'a AgentNotification,
) -> &'a str {
    let root = conversation.workspace_root.trim();
    if root.is_empty() {
        notification.workspace_root.trim()
    } else {
        root
    }
}

fn activity_conversation_title(conversation: &AgentConversation, fallback: &str) -> String {
    let title = conversation.title.trim();
    if !title.is_empty() {
        return title.to_owned();
    }
    let fallback = fallback.trim();
    if !fallback.is_empty() {
        return fallback.to_owned();
    }
    "新对话".to_owned()
}

fn conversation_preview(conversation: &AgentConversation) -> String {
    let raw = conversation
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            AgentItem::Assistant { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
            AgentItem::User { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
            AgentItem::Error { message, .. } if !message.trim().is_empty() => {
                Some(message.as_str())
            }
            AgentItem::Tool { title, .. } if !title.trim().is_empty() => Some(title.as_str()),
            AgentItem::Compaction { summary, .. } if !summary.trim().is_empty() => {
                Some(summary.as_str())
            }
            _ => None,
        })
        .or_else(|| {
            let prompt = conversation.draft.prompt.trim();
            (!prompt.is_empty()).then_some(prompt).or_else(|| {
                conversation
                    .draft
                    .comments
                    .first()
                    .map(|comment| comment.comment.trim())
                    .filter(|comment| !comment.is_empty())
            })
        })
        .unwrap_or("打开会话继续查看");
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_PREVIEW_CHARS {
        return collapsed;
    }
    let mut preview = collapsed
        .chars()
        .take(MAX_PREVIEW_CHARS.saturating_sub(1))
        .collect::<String>();
    preview.push('…');
    preview
}

fn display_workspace_name(root: &str, current_root: &str, current_name: Option<&str>) -> String {
    if root == current_root
        && let Some(name) = current_name.map(str::trim).filter(|name| !name.is_empty())
    {
        return name.to_owned();
    }
    Path::new(root)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map_or_else(|| root.to_owned(), str::to_owned)
}

impl App {
    fn activity_item_count(&self) -> usize {
        snapshot(self).items.len()
    }

    fn clamp_workspace_activity_selection(&mut self) {
        let count = self.activity_item_count();
        if count == 0 {
            self.ai_activity_selected = 0;
        } else {
            self.ai_activity_selected = self.ai_activity_selected.min(count - 1);
        }
    }

    pub(super) fn open_workspace_activity(&mut self, tx: &mut Tx) {
        self.settings_open = false;
        self.workspace_switcher_open = false;
        self.ai_workspace_switcher_open = false;
        self.ai_notifications_open = false;
        self.ai_notifications_settings_open = false;
        self.ai_permission_popover_open = false;
        self.ai_group_popover_open = false;
        self.ai_context_menu_open = false;
        self.ai_model_variant_popover_open = false;
        self.ai_commands.close();
        self.ai_mentions.close();
        self.ai_command_menu.close();
        self.close_ai_memory_popover_state();
        self.close_ai_automation_popover_state();
        self.close_ai_skills_popover_state();
        self.close_ai_project_rules_popover_state();
        if self.workspace_mode != WorkspaceMode::Ai {
            self.enter_ai_mode(tx);
        }
        self.ai_activity_open = true;
        self.ai_activity_selected = 0;
        tx.focus("workspace-activity-button", true);
        tx.animated();
    }

    pub(super) fn close_workspace_activity(&mut self, tx: &mut Tx) {
        self.ai_activity_open = false;
        self.ai_activity_selected = 0;
        if self.workspace_mode == WorkspaceMode::Ai {
            tx.focus("ai-prompt", true);
        } else {
            tx.focus("workspace-activity-button", true);
        }
        tx.animated();
    }

    pub(super) fn handle_workspace_activity_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.ai_activity_open {
            return false;
        }
        if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift {
            return false;
        }
        let count = self.activity_item_count();
        if count == 0 {
            return match event.key {
                Key::Escape => {
                    self.close_workspace_activity(tx);
                    true
                }
                _ => false,
            };
        }
        let last = count - 1;
        let current = self.ai_activity_selected.min(last);
        match event.key {
            Key::Escape => {
                self.close_workspace_activity(tx);
                true
            }
            Key::Up => {
                self.ai_activity_selected = current.saturating_sub(1);
                tx.animated();
                true
            }
            Key::Down => {
                self.ai_activity_selected = (current + 1).min(last);
                tx.animated();
                true
            }
            Key::PageUp => {
                self.ai_activity_selected = current.saturating_sub(5);
                tx.animated();
                true
            }
            Key::PageDown => {
                self.ai_activity_selected = (current + 5).min(last);
                tx.animated();
                true
            }
            Key::Home => {
                self.ai_activity_selected = 0;
                tx.animated();
                true
            }
            Key::End => {
                self.ai_activity_selected = last;
                tx.animated();
                true
            }
            Key::Enter => {
                self.open_workspace_activity_item(current, tx);
                true
            }
            _ => false,
        }
    }

    pub(super) fn open_workspace_activity_item(&mut self, index: usize, tx: &mut Tx) {
        let snapshot = snapshot(self);
        let Some(item) = snapshot.items.get(index).cloned() else {
            return;
        };
        self.ai_activity_open = false;
        self.ai_activity_selected = 0;
        self.workspace_mode = WorkspaceMode::Ai;
        self.select_conversation(item.conversation_id.clone(), tx);
        if self.active_conversation.as_deref() != Some(item.conversation_id.as_str()) {
            return;
        }
        if let (Some(notification_id), Some(request_id)) =
            (item.notification_id, item.request_id.as_deref())
        {
            self.mark_agent_notification_read(notification_id);
            if self
                .permissions
                .iter()
                .any(|request| request.request_id == request_id)
            {
                self.pending_agent_focus = Some(super::AgentInteractionFocus::Permission(
                    request_id.to_owned(),
                ));
            } else if self
                .questions
                .iter()
                .any(|request| request.request_id == request_id)
            {
                self.pending_agent_focus = Some(super::AgentInteractionFocus::Question(
                    request_id.to_owned(),
                ));
            }
        }
        tx.animated();
    }

    pub(super) fn mark_all_workspace_activity_read(&mut self) {
        self.mark_all_agent_notifications_read();
        let mut changed = false;
        let conversation_ids = self
            .agent_sessions
            .conversations
            .iter()
            .filter(|conversation| {
                conversation.unread && conversation.archived_at.is_none() && !conversation.muted
            })
            .map(|conversation| conversation.id.clone())
            .collect::<Vec<_>>();
        for id in conversation_ids {
            if self.agent_sessions.set_unread(&id, false) {
                changed = true;
            }
        }
        if changed {
            self.persist_agent_sessions();
        }
        self.clamp_workspace_activity_selection();
        self.notice = Some("已将全部工作区活动标为已读".to_owned());
        self.persist_agent_notifications();
    }
}

fn activity_status(snapshot: &WorkspaceActivitySnapshot) -> (String, Color) {
    let overall = &snapshot.overall;
    if overall.attention > 0 {
        (format!("{} 项待处理", overall.attention), orange())
    } else if overall.working > 0 {
        (format!("{} 项运行中", overall.working), blue())
    } else if overall.unread > 0 {
        (format!("{} 条未读", overall.unread), blue_soft())
    } else if overall.sessions > 0 {
        ("暂无新活动".to_owned(), text_low())
    } else {
        ("暂无活动".to_owned(), text_low())
    }
}

pub(super) fn workspace_activity_page(s: &App, k: &Kit) -> El {
    let snapshot = snapshot(s);
    let now = unix_now();
    let overall = &snapshot.overall;
    let (status_label, status_color) = activity_status(&snapshot);
    let total = snapshot.items.len();
    let selected = if total == 0 {
        None
    } else {
        Some(s.ai_activity_selected.min(total - 1))
    };
    let mut actions = Vec::new();
    if overall.unread > 0 || s.agent_notifications.unread_count() > 0 {
        actions.push(
            Button::new("全部已读")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut App| s.mark_all_workspace_activity_read())
                .build(k)
                .key("ai-workspace-activity-mark-all"),
        );
    }
    let header = pages::PageHeader {
        key: "activity",
        icon: &ic::CHECKLIST,
        accent: if overall.has_activity() {
            blue_soft()
        } else {
            text_low()
        },
        title: "工作区活动".to_owned(),
        subtitle: "跨工作区汇总待处理请求、运行中的任务和未读会话".to_owned(),
        badge: Some((status_label, status_color)),
        back_key: "activity-back",
        back_help: "返回对话（Esc）",
        on_back: |s: &mut App, tx: &mut Tx| s.close_workspace_activity(tx),
        actions,
    };
    let mut content = col().w_full().min_w(0.0).gap(10.0);
    if total == 0 {
        content = content.child(pages::empty_card(
            col()
                .key("ai-workspace-activity-empty")
                .items_center()
                .gap(6.0)
                .child(icon(&ic::CHECKLIST, 26.0).color(text_low()))
                .child(
                    text("暂无进行中的活动")
                        .font(ui(10.8, 560.0))
                        .color(text_mid()),
                )
                .child(
                    text("待处理请求、运行中的任务和未读会话会跨工作区汇总到这里")
                        .font(ui(9.0, 430.0))
                        .color(text_low())
                        .wrap(),
                ),
        ));
    } else {
        content = content.child(pages::column_heading(
            "活动列表",
            Some(format!("共 {total} 项")),
        ));
        let mut card = pages::content_card().key("ai-workspace-activity-list");
        let mut current_kind = None;
        for (index, item) in snapshot.items.iter().enumerate() {
            if current_kind != Some(item.kind) {
                card = card.child(activity_section_header(
                    item.kind,
                    snapshot.count_for_kind(item.kind),
                ));
                current_kind = Some(item.kind);
            }
            card = card.child(workspace_activity_row(
                item,
                index,
                selected == Some(index),
                now,
            ));
        }
        content = content.child(card).child(
            text("↑↓ 选择 · ↵ 打开 · Esc 返回")
                .font(ui(8.8, 430.0))
                .color(text_low()),
        );
    }
    let mut meta = Vec::new();
    if overall.sessions > 0 {
        meta.push(format!("{} 个会话", overall.sessions));
    }
    if overall.queued > 0 {
        meta.push(format!("{} 条排队", overall.queued));
    }
    if overall.last_activity_at > 0 {
        meta.push(format!(
            "最近活动 {}",
            relative_time(overall.last_activity_at, now)
        ));
    }
    if !meta.is_empty() {
        content = content.child(
            text(meta.join(" · "))
                .font(ui(8.8, 440.0))
                .color(text_low()),
        );
    }
    pages::page_frame(header, content)
}

fn activity_section_header(kind: WorkspaceActivityKind, count: usize) -> El {
    let color = match kind {
        WorkspaceActivityKind::Attention => orange(),
        WorkspaceActivityKind::Working => blue(),
        WorkspaceActivityKind::Unread => blue_soft(),
        WorkspaceActivityKind::Recent => text_low(),
    };
    row()
        .key(format!("ai-workspace-activity-section-{}", kind.key()))
        .w_full()
        .px(9.0)
        .pt(6.0)
        .pb(2.0)
        .gap(5.0)
        .center_y()
        .child(
            text(kind.section_label())
                .font(ui(8.4, 620.0))
                .color(color)
                .grow(1.0),
        )
        .child(
            text(count.to_string())
                .font(mono(7.4))
                .color(text_low())
                .px(4.0)
                .py(1.0)
                .radius(3.0)
                .fill(Color::WHITE.alpha(0.045)),
        )
}

fn workspace_activity_row(
    item: &WorkspaceActivityItem,
    index: usize,
    selected: bool,
    now: u64,
) -> El {
    let (color, glyph): (Color, &'static Icon) = match item.kind {
        WorkspaceActivityKind::Attention => {
            if item.badge == "授权" {
                (orange(), &ic::SHIELD)
            } else {
                (blue_soft(), &ic::HELP)
            }
        }
        WorkspaceActivityKind::Working => (blue(), &ic::OUTLINE_ROTATE_CLOCKWISE),
        WorkspaceActivityKind::Unread => (blue_soft(), &ic::COMMENT),
        WorkspaceActivityKind::Recent => (text_low(), &ic::COMMENT),
    };
    let title_row = row()
        .w_full()
        .min_w(0.0)
        .gap(5.0)
        .center_y()
        .child(
            text(item.title.clone())
                .font(ui(9.4, 600.0))
                .color(if item.kind == WorkspaceActivityKind::Recent {
                    text_mid()
                } else {
                    text_hi()
                })
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(badge(item.badge.clone(), color))
        .child(
            text(relative_time(item.updated_at, now))
                .font(ui(8.0, 420.0))
                .color(text_low()),
        );
    let detail_row = row()
        .w_full()
        .min_w(0.0)
        .gap(5.0)
        .center_y()
        .child(
            text(item.workspace_name.clone())
                .font(ui(7.8, 580.0))
                .color(text_mid())
                .px(4.0)
                .py(1.0)
                .radius(3.0)
                .max_w(120.0)
                .fill(Color::WHITE.alpha(0.055))
                .truncate(),
        )
        .child(
            text(item.detail.clone())
                .font(ui(8.6, 440.0))
                .color(text_mid())
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .help(item.detail.clone()),
        );
    let accessible = format!(
        "{}：{}，工作区 {}，{}",
        item.badge, item.title, item.workspace_name, item.detail
    );
    row()
        .key(format!("ai-workspace-activity-item-{}", item.key))
        .w_full()
        .min_w(0.0)
        .min_h(46.0)
        .px(7.0)
        .py(5.0)
        .gap(8.0)
        .radius(6.0)
        .fill(if selected {
            blue().alpha(0.14)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(if selected {
            blue().alpha(0.18)
        } else {
            Color::WHITE.alpha(0.045)
        })
        .press_fill(Color::WHITE.alpha(0.08))
        .press_scale(0.994)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(accessible)
        .help("点击切换到该会话并打开")
        .on_press(move |s: &mut App, tx: &mut Tx| s.open_workspace_activity_item(index, tx))
        .child(
            col()
                .size(24.0, 24.0)
                .center()
                .radius(6.0)
                .fill(color.alpha(0.14))
                .child(icon(glyph, 13.0).color(color)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(title_row)
                .child(detail_row),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ai_context::{AgentConversationDraft, AiContextList};

    fn conversation(id: &str, root: &str, title: &str, updated_at: u64) -> AgentConversation {
        AgentConversation {
            id: id.to_owned(),
            remote_session_id: None,
            workspace_root: root.to_owned(),
            title: title.to_owned(),
            mode: "build".to_owned(),
            model: None,
            permission_policy: None,
            created_at: updated_at,
            updated_at,
            archived_at: None,
            pinned_at: None,
            unread: false,
            muted: false,
            manual_order: None,
            group_id: None,
            cleared_at: None,
            branch: None,
            revert_message_id: None,
            goal: None,
            items: vec![AgentItem::User {
                text: format!("{title} 的消息"),
                context: Vec::new(),
                message_id: None,
                images: Vec::new(),
            }],
            message_feedback: Default::default(),
            todos: Vec::new(),
            usage: None,
            draft: AgentConversationDraft::default(),
        }
    }

    fn notification(
        id: u64,
        conversation_id: &str,
        root: &str,
        kind: AgentNotificationKind,
        request_id: &str,
        created_at: u64,
    ) -> AgentNotification {
        AgentNotification {
            id,
            kind,
            conversation_id: conversation_id.to_owned(),
            request_id: Some(request_id.to_owned()),
            workspace_root: root.to_owned(),
            title: "会话".to_owned(),
            body: format!("{} 请求", kind.label()),
            created_at,
            read: false,
            resolved: false,
        }
    }

    fn refs(notifications: &[AgentNotification]) -> Vec<&AgentNotification> {
        notifications.iter().collect()
    }

    #[test]
    fn attention_items_come_first_and_count_per_workspace() {
        let mut permission = conversation("alpha-1", "/work/alpha", "修复布局", 10);
        permission.unread = true;
        let mut archived = conversation("alpha-2", "/work/alpha", "已归档会话", 12);
        archived.archived_at = Some(9);
        let question = conversation("beta-1", "/work/beta", "确认方案", 20);
        let conversations = vec![permission, archived, question];
        let notifications = vec![
            notification(
                1,
                "alpha-1",
                "/work/alpha",
                AgentNotificationKind::Permission,
                "perm-1",
                30,
            ),
            notification(
                2,
                "alpha-2",
                "/work/alpha",
                AgentNotificationKind::Permission,
                "perm-2",
                31,
            ),
            notification(
                3,
                "beta-1",
                "/work/beta",
                AgentNotificationKind::Question,
                "question-1",
                25,
            ),
            AgentNotification {
                id: 4,
                kind: AgentNotificationKind::Permission,
                conversation_id: "alpha-1".to_owned(),
                request_id: Some("resolved".to_owned()),
                workspace_root: "/work/alpha".to_owned(),
                title: "已解决".to_owned(),
                body: String::new(),
                created_at: 99,
                read: true,
                resolved: true,
            },
        ];
        let snapshot = build_snapshot(
            &conversations,
            &refs(&notifications),
            &ActiveRunInfo::default(),
            "/work/alpha",
            Some("Alpha 项目"),
        );
        let attention = snapshot
            .items
            .iter()
            .filter(|item| item.kind == WorkspaceActivityKind::Attention)
            .collect::<Vec<_>>();
        assert_eq!(attention.len(), 2);
        assert_eq!(attention[0].conversation_id, "alpha-1");
        assert_eq!(attention[0].badge, "授权");
        assert_eq!(attention[0].workspace_name, "Alpha 项目");
        assert_eq!(attention[0].request_id.as_deref(), Some("perm-1"));
        assert_eq!(attention[1].conversation_id, "beta-1");
        assert_eq!(attention[1].badge, "等待回答");
        assert_eq!(attention[1].workspace_name, "beta");

        let alpha = snapshot.summary("/work/alpha");
        assert_eq!(alpha.attention, 1);
        assert_eq!(alpha.unread, 0);
        assert_eq!(alpha.sessions, 1);
        let beta = snapshot.summary("/work/beta");
        assert_eq!(beta.attention, 1);
        assert_eq!(beta.sessions, 1);
        assert_eq!(snapshot.overall.attention, 2);
        assert_eq!(snapshot.count_for_kind(WorkspaceActivityKind::Attention), 2);
    }

    #[test]
    fn unread_excludes_muted_archived_attention_and_working_conversations() {
        let mut unread = conversation("alpha-unread", "/work/alpha", "未读会话", 20);
        unread.unread = true;
        let mut muted = conversation("alpha-muted", "/work/alpha", "静音会话", 25);
        muted.unread = true;
        muted.muted = true;
        let mut archived = conversation("alpha-archived", "/work/alpha", "归档会话", 30);
        archived.unread = true;
        archived.archived_at = Some(5);
        let attention = conversation("alpha-attention", "/work/alpha", "待处理会话", 40);
        let working = conversation("beta-working", "/work/beta", "运行中会话", 50);
        let mut notification_unread = conversation("beta-notified", "/work/beta", "通知未读", 60);
        notification_unread.unread = false;
        let conversations = vec![
            unread,
            muted,
            archived,
            attention,
            working,
            notification_unread,
        ];
        let notifications = vec![
            notification(
                1,
                "alpha-attention",
                "/work/alpha",
                AgentNotificationKind::Permission,
                "perm-1",
                45,
            ),
            AgentNotification {
                id: 2,
                kind: AgentNotificationKind::Completed,
                conversation_id: "beta-notified".to_owned(),
                request_id: None,
                workspace_root: "/work/beta".to_owned(),
                title: "通知未读".to_owned(),
                body: "完成".to_owned(),
                created_at: 70,
                read: false,
                resolved: false,
            },
        ];
        let active = ActiveRunInfo {
            workspace_root: "/work/beta".to_owned(),
            conversation_id: Some("beta-working".to_owned()),
            busy: true,
            queued: 2,
            automated: false,
        };
        let snapshot = build_snapshot(
            &conversations,
            &refs(&notifications),
            &active,
            "/work/beta",
            None,
        );
        let unread_items = snapshot
            .items
            .iter()
            .filter(|item| item.kind == WorkspaceActivityKind::Unread)
            .map(|item| item.conversation_id.as_str())
            .collect::<Vec<_>>();
        assert!(unread_items.contains(&"alpha-unread"));
        assert!(unread_items.contains(&"beta-notified"));
        assert!(!unread_items.contains(&"alpha-muted"));
        assert!(!unread_items.contains(&"alpha-archived"));
        assert!(!unread_items.contains(&"alpha-attention"));
        assert!(!unread_items.contains(&"beta-working"));
        let working_items = snapshot
            .items
            .iter()
            .filter(|item| item.kind == WorkspaceActivityKind::Working)
            .collect::<Vec<_>>();
        assert_eq!(working_items.len(), 1);
        assert_eq!(working_items[0].conversation_id, "beta-working");
        assert_eq!(working_items[0].badge, "运行中");
        assert_eq!(snapshot.summary("/work/alpha").unread, 1);
        assert_eq!(snapshot.summary("/work/beta").unread, 1);
        assert_eq!(snapshot.summary("/work/beta").working, 1);
        assert_eq!(snapshot.summary("/work/beta").queued, 2);
        assert_eq!(snapshot.overall.unread, 2);
        assert_eq!(snapshot.overall.working, 1);
        assert_eq!(snapshot.overall.queued, 2);
    }

    #[test]
    fn working_conversation_waiting_for_permission_stays_in_attention_only() {
        let conversation = conversation("alpha-1", "/work/alpha", "等待授权", 10);
        let conversations = vec![conversation];
        let notifications = vec![notification(
            1,
            "alpha-1",
            "/work/alpha",
            AgentNotificationKind::Permission,
            "perm-1",
            20,
        )];
        let active = ActiveRunInfo {
            workspace_root: "/work/alpha".to_owned(),
            conversation_id: Some("alpha-1".to_owned()),
            busy: true,
            queued: 0,
            automated: false,
        };
        let snapshot = build_snapshot(
            &conversations,
            &refs(&notifications),
            &active,
            "/work/alpha",
            None,
        );
        assert_eq!(snapshot.count_for_kind(WorkspaceActivityKind::Attention), 1);
        assert_eq!(snapshot.count_for_kind(WorkspaceActivityKind::Working), 0);
        assert_eq!(snapshot.overall.attention, 1);
        assert_eq!(snapshot.overall.working, 0);
    }

    #[test]
    fn recent_items_exclude_listed_sessions_and_cap_the_tail() {
        let mut conversations = vec![
            conversation("alpha-unread", "/work/alpha", "未读", 10),
            conversation("working", "/work/beta", "运行中", 11),
        ];
        conversations[0].unread = true;
        for index in 0..7u64 {
            conversations.push(conversation(
                &format!("recent-{index}"),
                "/work/gamma",
                &format!("最近会话 {index}"),
                100 + index,
            ));
        }
        let mut archived = conversation("archived", "/work/gamma", "归档", 200);
        archived.archived_at = Some(1);
        conversations.push(archived);
        let active = ActiveRunInfo {
            workspace_root: "/work/beta".to_owned(),
            conversation_id: Some("working".to_owned()),
            busy: true,
            queued: 0,
            automated: true,
        };
        let snapshot = build_snapshot(&conversations, &[], &active, "/work/beta", None);
        let recent = snapshot
            .items
            .iter()
            .filter(|item| item.kind == WorkspaceActivityKind::Recent)
            .collect::<Vec<_>>();
        assert_eq!(recent.len(), MAX_RECENT_ACTIVITY_ITEMS);
        assert_eq!(recent[0].conversation_id, "recent-6");
        assert!(
            recent
                .iter()
                .all(|item| item.conversation_id.starts_with("recent-"))
        );
        assert!(
            snapshot
                .items
                .iter()
                .any(|item| item.badge == "自动化运行中")
        );
        assert!(
            snapshot
                .items
                .iter()
                .all(|item| item.conversation_id != "alpha-unread"
                    || item.kind == WorkspaceActivityKind::Unread)
        );
        assert!(
            snapshot
                .items
                .iter()
                .all(|item| item.conversation_id != "archived")
        );
    }

    #[test]
    fn notifications_for_missing_conversations_are_ignored() {
        let notifications = vec![notification(
            1,
            "missing",
            "/work/alpha",
            AgentNotificationKind::Permission,
            "perm-1",
            10,
        )];
        let snapshot = build_snapshot(
            &[],
            &refs(&notifications),
            &ActiveRunInfo::default(),
            "/work/alpha",
            None,
        );
        assert!(snapshot.items.is_empty());
        assert_eq!(snapshot.overall, WorkspaceActivitySummary::default());
    }

    #[test]
    fn preview_collapses_whitespace_and_truncates_by_characters() {
        let mut conversation = conversation("alpha", "/work/alpha", "预览", 1);
        conversation.items = vec![AgentItem::Assistant {
            text: format!("第一行\n\n  第二行 {}", "长".repeat(120)),
            streaming: false,
        }];
        let preview = conversation_preview(&conversation);
        assert!(!preview.contains('\n'));
        assert!(preview.ends_with('…'));
        assert!(preview.chars().count() <= MAX_PREVIEW_CHARS);
    }

    #[test]
    fn empty_conversation_preview_falls_back_to_the_draft() {
        let mut conversation = conversation("alpha", "/work/alpha", "草稿", 1);
        conversation.items.clear();
        conversation.draft = AgentConversationDraft {
            prompt: "继续完善输入区".to_owned(),
            contexts: AiContextList::default().attachments().to_vec(),
            comments: Vec::new(),
            quotes: Vec::new(),
        };
        assert_eq!(conversation_preview(&conversation), "继续完善输入区");
    }
}
