use std::collections::{HashSet, VecDeque};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub(super) const MAX_AGENT_NOTIFICATIONS: usize = 60;
pub(super) const MAX_NOTIFICATION_BODY_CHARS: usize = 140;
const NOTIFICATIONS_VERSION: u32 = 1;
pub(super) const NOTIFICATION_UNDO_SECONDS: u64 = 8;
pub(super) const NOTIFICATION_UNDO_DURATION: Duration =
    Duration::from_secs(NOTIFICATION_UNDO_SECONDS);
const NOTIFICATION_UNDO_TITLE_CHARS: usize = 18;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub(super) struct PendingNotificationUndo {
    pub(super) removed: Vec<(usize, AgentNotification)>,
    pub(super) summary: String,
    pub(super) undo_notice: String,
    pub(super) expires_at: Instant,
    pub(super) expires_unix: f64,
}

impl PendingNotificationUndo {
    pub(super) fn new(removed: Vec<(usize, AgentNotification)>, now: Instant, clock: f64) -> Self {
        let count = removed.len();
        let summary = if count == 1 {
            let title = summarize_notification_title(&removed[0].1.title);
            if title.is_empty() {
                "已移除通知".to_owned()
            } else {
                format!("已移除通知「{title}」")
            }
        } else {
            format!("已清空 {count} 条通知")
        };
        let undo_notice = if count == 1 {
            "已恢复通知".to_owned()
        } else {
            format!("已恢复 {count} 条通知")
        };
        Self {
            removed,
            summary,
            undo_notice,
            expires_at: now + NOTIFICATION_UNDO_DURATION,
            expires_unix: clock + NOTIFICATION_UNDO_SECONDS as f64,
        }
    }

    pub(super) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub(super) fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}

fn summarize_notification_title(title: &str) -> String {
    let collapsed = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= NOTIFICATION_UNDO_TITLE_CHARS {
        return collapsed;
    }
    let mut truncated = collapsed
        .chars()
        .take(NOTIFICATION_UNDO_TITLE_CHARS.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

pub(super) fn unix_clock() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_secs_f64())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AgentNotificationKind {
    #[default]
    Completed,
    Failed,
    Permission,
    Question,
}

impl AgentNotificationKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Completed => "回复完成",
            Self::Failed => "运行失败",
            Self::Permission => "需要授权",
            Self::Question => "等待回答",
        }
    }

    pub(super) fn is_request(self) -> bool {
        matches!(self, Self::Permission | Self::Question)
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Permission => "permission",
            Self::Question => "question",
        }
    }

    pub(super) fn pref(self, prefs: &AgentNotificationPrefs) -> bool {
        match self {
            Self::Completed => prefs.completed,
            Self::Failed => prefs.failed,
            Self::Permission => prefs.permission,
            Self::Question => prefs.question,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct AgentNotificationPrefs {
    pub completed: bool,
    pub failed: bool,
    pub permission: bool,
    pub question: bool,
    pub desktop: bool,
}

impl Default for AgentNotificationPrefs {
    fn default() -> Self {
        Self {
            completed: true,
            failed: true,
            permission: true,
            question: true,
            desktop: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct AgentNotification {
    pub id: u64,
    pub kind: AgentNotificationKind,
    pub conversation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default)]
    pub workspace_root: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub resolved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct NotificationFile {
    version: u32,
    next_id: u64,
    prefs: AgentNotificationPrefs,
    items: Vec<AgentNotification>,
}

impl Default for NotificationFile {
    fn default() -> Self {
        Self {
            version: NOTIFICATIONS_VERSION,
            next_id: 1,
            prefs: AgentNotificationPrefs::default(),
            items: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub(super) struct AgentNotificationCenter {
    items: VecDeque<AgentNotification>,
    next_id: u64,
    prefs: AgentNotificationPrefs,
    path: Option<PathBuf>,
}

pub(super) fn default_agent_notifications_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_NOTIFICATIONS_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_NOTIFICATIONS_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    let session_path = deveco_core::user_session_path()?;
    Ok(session_path.with_file_name("notifications.json"))
}

pub(super) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

/// 把助手回复、错误或请求说明压成单行摘要，供通知列表和系统通知正文使用。
pub(super) fn summarize_notification_text(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_NOTIFICATION_BODY_CHARS {
        return collapsed;
    }
    let mut truncated = collapsed
        .chars()
        .take(MAX_NOTIFICATION_BODY_CHARS.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

fn sanitize_field(value: &str) -> String {
    value.trim().to_owned()
}

impl Default for AgentNotificationCenter {
    fn default() -> Self {
        Self {
            items: VecDeque::new(),
            next_id: 1,
            prefs: AgentNotificationPrefs::default(),
            path: None,
        }
    }
}

impl AgentNotificationCenter {
    pub(super) fn load(path: PathBuf) -> Self {
        let prefs = AgentNotificationPrefs::default();
        if !path.exists() {
            return Self {
                path: Some(path),
                ..Self::default()
            };
        }
        let file = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<NotificationFile>(&text).ok())
            .filter(|file| file.version == NOTIFICATIONS_VERSION);
        let Some(file) = file else {
            return Self {
                prefs,
                path: Some(path),
                ..Self::default()
            };
        };
        Self {
            items: file.items.into_iter().collect(),
            next_id: file.next_id,
            prefs: file.prefs,
            path: Some(path),
        }
        .normalized()
    }

    pub(super) fn normalized(mut self) -> Self {
        let mut seen = HashSet::new();
        let mut items = VecDeque::new();
        for mut item in self.items.drain(..) {
            item.conversation_id = sanitize_field(&item.conversation_id);
            if item.conversation_id.is_empty() {
                continue;
            }
            item.title = sanitize_field(&item.title);
            if item.title.is_empty() {
                item.title = "新对话".to_owned();
            }
            item.body = summarize_notification_text(&item.body);
            item.workspace_root = sanitize_field(&item.workspace_root);
            item.request_id = item
                .request_id
                .map(|id| sanitize_field(&id))
                .filter(|id| !id.is_empty());
            if item.kind.is_request() && item.request_id.is_none() {
                item.request_id = Some(format!("legacy-{}", item.id));
            }
            if item.id == 0 || !seen.insert(item.id) {
                item.id = self.next_id.max(1);
                self.next_id = item.id.saturating_add(1);
                seen.insert(item.id);
            } else {
                self.next_id = self.next_id.max(item.id.saturating_add(1));
            }
            if item.resolved {
                item.read = true;
            }
            if items.len() < MAX_AGENT_NOTIFICATIONS {
                items.push_back(item);
            }
        }
        items.make_contiguous().sort_by(|left, right| {
            right
                .id
                .cmp(&left.id)
                .then_with(|| right.created_at.cmp(&left.created_at))
        });
        self.items = items;
        self.next_id = self.next_id.max(1);
        self
    }

    pub(super) fn items(&self) -> impl Iterator<Item = &AgentNotification> {
        self.items.iter()
    }

    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn get(&self, id: u64) -> Option<&AgentNotification> {
        self.items.iter().find(|item| item.id == id)
    }

    pub(super) fn prefs(&self) -> &AgentNotificationPrefs {
        &self.prefs
    }

    pub(super) fn set_pref(&mut self, kind: AgentNotificationKind, enabled: bool) {
        match kind {
            AgentNotificationKind::Completed => self.prefs.completed = enabled,
            AgentNotificationKind::Failed => self.prefs.failed = enabled,
            AgentNotificationKind::Permission => self.prefs.permission = enabled,
            AgentNotificationKind::Question => self.prefs.question = enabled,
        }
    }

    pub(super) fn set_desktop_enabled(&mut self, enabled: bool) {
        self.prefs.desktop = enabled;
    }

    pub(super) fn reset_prefs(&mut self) {
        self.prefs = AgentNotificationPrefs::default();
    }

    pub(super) fn is_enabled(&self, kind: AgentNotificationKind) -> bool {
        kind.pref(&self.prefs)
    }

    /// 记录一条通知。请求类通知按 `request_id` 去重，重复事件只刷新文案。
    /// 返回新分配的通知 id；被偏好过滤、重复或空会话时不记录。
    pub(super) fn record(&mut self, mut entry: AgentNotification) -> Option<u64> {
        if !self.is_enabled(entry.kind) {
            return None;
        }
        entry.conversation_id = sanitize_field(&entry.conversation_id);
        if entry.conversation_id.is_empty() {
            return None;
        }
        entry.request_id = entry
            .request_id
            .map(|id| sanitize_field(&id))
            .filter(|id| !id.is_empty());
        let request_id = entry.request_id.as_deref().map(str::to_owned);
        if let Some(request_id) = request_id.as_deref()
            && let Some(existing) = self.items.iter_mut().find(|item| {
                item.kind == entry.kind && item.request_id.as_deref() == Some(request_id)
            })
        {
            existing.title = if entry.title.is_empty() {
                existing.title.clone()
            } else {
                entry.title
            };
            if !entry.body.is_empty() {
                existing.body = entry.body;
            }
            return Some(existing.id);
        }
        if entry.id == 0 {
            entry.id = self.next_id.max(1);
            self.next_id = entry.id.saturating_add(1);
        } else {
            self.next_id = self.next_id.max(entry.id.saturating_add(1));
        }
        if entry.title.is_empty() {
            entry.title = "新对话".to_owned();
        }
        entry.body = summarize_notification_text(&entry.body);
        if entry.created_at == 0 {
            entry.created_at = unix_now();
        }
        if entry.resolved {
            entry.read = true;
        }
        let id = entry.id;
        self.items.push_front(entry);
        while self.items.len() > MAX_AGENT_NOTIFICATIONS {
            self.items.pop_back();
        }
        Some(id)
    }

    pub(super) fn unread_count(&self) -> usize {
        self.items.iter().filter(|item| !item.read).count()
    }

    pub(super) fn pending_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.kind.is_request() && !item.resolved)
            .count()
    }

    pub(super) fn unread_count_for(&self, conversation_id: &str) -> usize {
        self.items
            .iter()
            .filter(|item| !item.read && item.conversation_id == conversation_id)
            .count()
    }

    pub(super) fn mark_read(&mut self, id: u64) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if item.read {
            return false;
        }
        item.read = true;
        true
    }

    pub(super) fn mark_all_read(&mut self) -> Vec<u64> {
        let mut changed = Vec::new();
        for item in &mut self.items {
            if !item.read {
                item.read = true;
                changed.push(item.id);
            }
        }
        changed
    }

    pub(super) fn mark_conversation_read(&mut self, conversation_id: &str) -> Vec<u64> {
        let mut changed = Vec::new();
        for item in &mut self.items {
            if !item.read && item.conversation_id == conversation_id {
                item.read = true;
                changed.push(item.id);
            }
        }
        changed
    }

    /// 服务端确认请求已处理（授权/回答）后，把对应通知标为已处理并已读。
    pub(super) fn resolve_request(&mut self, request_id: &str) -> Option<u64> {
        let item = self
            .items
            .iter_mut()
            .find(|item| item.request_id.as_deref() == Some(request_id) && !item.resolved)?;
        item.resolved = true;
        item.read = true;
        Some(item.id)
    }

    pub(super) fn take_for_undo(&mut self, id: u64) -> Option<(usize, AgentNotification)> {
        let index = self.items.iter().position(|item| item.id == id)?;
        self.items.remove(index).map(|item| (index, item))
    }

    pub(super) fn take_all_for_undo(&mut self) -> Vec<(usize, AgentNotification)> {
        self.items.drain(..).enumerate().collect()
    }

    pub(super) fn take_conversation(
        &mut self,
        conversation_id: &str,
    ) -> Vec<(usize, AgentNotification)> {
        let mut removed = Vec::new();
        let previous = std::mem::take(&mut self.items);
        for (index, item) in previous.into_iter().enumerate() {
            if item.conversation_id == conversation_id {
                removed.push((index, item));
            } else {
                self.items.push_back(item);
            }
        }
        removed
    }

    pub(super) fn restore_removed(&mut self, entries: Vec<(usize, AgentNotification)>) {
        for (index, entry) in entries {
            if self.items.iter().any(|item| item.id == entry.id) {
                continue;
            }
            self.next_id = self.next_id.max(entry.id.saturating_add(1));
            let index = index.min(self.items.len());
            self.items.insert(index, entry);
        }
        while self.items.len() > MAX_AGENT_NOTIFICATIONS {
            self.items.pop_back();
        }
    }

    pub(super) fn retain_conversations(&mut self, valid: &HashSet<String>) -> Vec<u64> {
        let mut removed = Vec::new();
        let mut kept = VecDeque::with_capacity(self.items.len());
        while let Some(item) = self.items.pop_front() {
            if valid.contains(&item.conversation_id) {
                kept.push_back(item);
            } else {
                removed.push(item.id);
            }
        }
        self.items = kept;
        removed
    }

    pub(super) fn save(&self) -> Result<(), String> {
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        let file = NotificationFile {
            version: NOTIFICATIONS_VERSION,
            next_id: self.next_id,
            prefs: self.prefs.clone(),
            items: self.items.iter().cloned().collect(),
        };
        save_notifications(path, &file)
    }
}

fn save_notifications(path: &Path, file: &NotificationFile) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("通知存储路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建通知存储目录 {}: {error}", parent.display()))?;
    let mut encoded =
        serde_json::to_string_pretty(file).map_err(|error| format!("无法序列化通知: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".notifications-{}-{nonce}-{sequence}.tmp",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut handle = options
        .open(&temporary)
        .map_err(|error| format!("无法创建临时通知文件 {}: {error}", temporary.display()))?;
    if let Err(error) = handle
        .write_all(encoded.as_bytes())
        .and_then(|()| handle.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时通知文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(handle);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换通知文件 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法安装通知文件 {}: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: AgentNotificationKind, conversation: &str, body: &str) -> AgentNotification {
        AgentNotification {
            kind,
            conversation_id: conversation.to_owned(),
            title: "示例会话".to_owned(),
            body: body.to_owned(),
            created_at: 1_700_000_000,
            ..AgentNotification::default()
        }
    }

    #[test]
    fn notification_records_unread_entries_and_tracks_counts() {
        let mut center = AgentNotificationCenter::default();
        let first = center
            .record(entry(
                AgentNotificationKind::Completed,
                "chat-a",
                "已完成重构，并通过全部测试",
            ))
            .unwrap();
        let second = center
            .record(entry(AgentNotificationKind::Failed, "chat-b", "构建失败"))
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(center.len(), 2);
        assert_eq!(center.unread_count(), 2);
        assert_eq!(center.unread_count_for("chat-a"), 1);
        assert!(center.mark_read(first));
        assert!(!center.mark_read(first));
        assert_eq!(center.unread_count(), 1);
        assert_eq!(center.mark_all_read(), vec![second]);
        assert_eq!(center.unread_count(), 0);
    }

    #[test]
    fn request_notifications_dedupe_and_resolve_by_request_id() {
        let mut center = AgentNotificationCenter::default();
        let mut permission = entry(AgentNotificationKind::Permission, "chat-a", "请求执行 bash");
        permission.request_id = Some("req-1".to_owned());
        let first = center.record(permission.clone()).unwrap();
        let mut again = permission;
        again.body = "请求执行 pnpm test".to_owned();
        assert_eq!(center.record(again), Some(first));
        assert_eq!(center.len(), 1);
        assert_eq!(center.pending_count(), 1);
        assert_eq!(center.unread_count(), 1);
        let body = center.items().next().unwrap().body.clone();
        assert_eq!(body, "请求执行 pnpm test");
        assert_eq!(center.resolve_request("req-1"), Some(first));
        assert_eq!(center.pending_count(), 0);
        assert_eq!(center.unread_count(), 0);
        assert!(center.resolve_request("req-1").is_none());
        assert!(center.get(first).unwrap().resolved);
        assert!(center.get(first).unwrap().read);
    }

    #[test]
    fn request_resolution_is_global_across_conversation_views() {
        let mut center = AgentNotificationCenter::default();
        let mut permission = entry(AgentNotificationKind::Permission, "chat-a", "请求执行 bash");
        permission.request_id = Some("req-a".to_owned());
        let permission_id = center.record(permission).unwrap();
        let mut question = entry(AgentNotificationKind::Question, "chat-b", "确认发布范围");
        question.request_id = Some("req-b".to_owned());
        let question_id = center.record(question).unwrap();
        assert_eq!(center.pending_count(), 2);

        assert_eq!(center.resolve_request("req-a"), Some(permission_id));
        assert_eq!(center.pending_count(), 1);
        assert!(center.get(permission_id).unwrap().resolved);
        assert!(!center.get(question_id).unwrap().resolved);
        assert_eq!(center.resolve_request("req-b"), Some(question_id));
        assert_eq!(center.pending_count(), 0);
    }

    #[test]
    fn notification_preferences_filter_new_entries_and_can_be_changed() {
        let mut center = AgentNotificationCenter::default();
        center.set_pref(AgentNotificationKind::Completed, false);
        assert!(
            center
                .record(entry(AgentNotificationKind::Completed, "chat-a", "reply"))
                .is_none()
        );
        assert!(center.is_empty());
        center.set_pref(AgentNotificationKind::Completed, true);
        assert!(
            center
                .record(entry(AgentNotificationKind::Completed, "chat-a", "reply"))
                .is_some()
        );
        assert_eq!(center.len(), 1);
        assert!(center.prefs().desktop);
        center.set_desktop_enabled(false);
        assert!(!center.prefs().desktop);
        center.reset_prefs();
        assert_eq!(center.prefs(), &AgentNotificationPrefs::default());
    }

    #[test]
    fn notification_body_is_collapsed_and_truncated_on_char_boundaries() {
        let long = format!("  第一行\n\n  {}\t末尾 ", "中文".repeat(120));
        let summary = summarize_notification_text(&long);
        assert!(!summary.contains('\n'));
        assert!(summary.ends_with('…'));
        assert_eq!(summary.chars().count(), MAX_NOTIFICATION_BODY_CHARS);
        assert_eq!(summarize_notification_text("  短 回复 \n"), "短 回复");
    }

    #[test]
    fn notification_center_caps_entries_and_prunes_conversations() {
        let mut center = AgentNotificationCenter::default();
        for index in 0..(MAX_AGENT_NOTIFICATIONS + 5) {
            center
                .record(entry(
                    AgentNotificationKind::Completed,
                    if index % 2 == 0 { "chat-a" } else { "chat-b" },
                    &format!("reply {index}"),
                ))
                .unwrap();
        }
        assert_eq!(center.len(), MAX_AGENT_NOTIFICATIONS);
        let newest = center.items().next().unwrap().body.clone();
        assert!(newest.contains(&(MAX_AGENT_NOTIFICATIONS + 4).to_string()));
        let removed = center.take_conversation("chat-a");
        assert!(!removed.is_empty());
        assert!(center.items().all(|item| item.conversation_id == "chat-b"));
        let valid = HashSet::from(["chat-b".to_owned()]);
        assert!(center.retain_conversations(&valid).is_empty());
        let none = HashSet::new();
        assert!(!center.retain_conversations(&none).is_empty());
        assert!(center.is_empty());
    }

    #[test]
    fn taking_and_restoring_a_conversation_keeps_other_notifications() {
        let mut center = AgentNotificationCenter::default();
        center
            .record(entry(AgentNotificationKind::Completed, "chat-a", "已完成"))
            .unwrap();
        center
            .record(entry(AgentNotificationKind::Failed, "chat-b", "构建失败"))
            .unwrap();

        let removed = center.take_conversation("chat-a");

        assert_eq!(removed.len(), 1);
        assert_eq!(center.len(), 1);
        assert_eq!(center.items().next().unwrap().conversation_id, "chat-b");

        center.restore_removed(removed);

        assert_eq!(center.len(), 2);
        assert_eq!(center.items().next().unwrap().conversation_id, "chat-b");
        assert_eq!(center.items().nth(1).unwrap().conversation_id, "chat-a");
    }

    #[test]
    fn notifications_round_trip_through_versioned_file() {
        let directory = env::temp_dir().join(format!(
            "rune-notifications-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("notifications.json");
        let mut center = AgentNotificationCenter::load(path.clone());
        let mut request = entry(AgentNotificationKind::Permission, "chat-a", "请求执行 bash");
        request.request_id = Some("req-9".to_owned());
        center.record(request).unwrap();
        center
            .record(entry(AgentNotificationKind::Completed, "chat-b", "完成"))
            .unwrap();
        center.set_pref(AgentNotificationKind::Question, false);
        center.set_desktop_enabled(false);
        center.mark_all_read();
        center.save().unwrap();
        let mut reloaded = AgentNotificationCenter::load(path.clone());
        assert_eq!(reloaded.len(), 2);
        assert_eq!(reloaded.unread_count(), 0);
        assert_eq!(reloaded.pending_count(), 1);
        assert!(!reloaded.prefs().question);
        assert!(!reloaded.prefs().desktop);
        let newest = reloaded
            .record(entry(AgentNotificationKind::Failed, "chat-c", "失败"))
            .unwrap();
        assert!(newest > 2);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn malformed_or_unknown_notification_file_falls_back_to_defaults() {
        let directory = env::temp_dir().join(format!(
            "rune-notifications-bad-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ));
        fs::create_dir_all(&directory).unwrap();
        let broken = directory.join("broken.json");
        fs::write(&broken, "{ not json").unwrap();
        let center = AgentNotificationCenter::load(broken);
        assert!(center.is_empty());
        assert!(center.prefs().permission);
        let future = directory.join("future.json");
        fs::write(&future, r#"{"version":99,"items":[{"kind":"completed"}]}"#).unwrap();
        let center = AgentNotificationCenter::load(future);
        assert!(center.is_empty());
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn undo_restores_removed_notifications_at_original_positions() {
        let mut center = AgentNotificationCenter::default();
        let first = center
            .record(entry(AgentNotificationKind::Completed, "chat-a", "一"))
            .unwrap();
        let second = center
            .record(entry(AgentNotificationKind::Failed, "chat-a", "二"))
            .unwrap();
        let third = center
            .record(entry(AgentNotificationKind::Permission, "chat-b", "三"))
            .unwrap();
        let ids = |center: &AgentNotificationCenter| {
            center.items().map(|item| item.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(&center), vec![third, second, first]);

        let removed = center.take_for_undo(second).unwrap();
        assert_eq!(removed.0, 1);
        let pending = PendingNotificationUndo::new(vec![removed.clone()], Instant::now(), 10.0);
        assert_eq!(pending.summary, "已移除通知「示例会话」");
        assert_eq!(pending.undo_notice, "已恢复通知");
        assert_eq!(ids(&center), vec![third, first]);
        center.restore_removed(vec![removed]);
        assert_eq!(ids(&center), vec![third, second, first]);

        let cleared = center.take_all_for_undo();
        assert_eq!(
            cleared
                .iter()
                .map(|(index, item)| (*index, item.id))
                .collect::<Vec<_>>(),
            vec![(0, third), (1, second), (2, first)]
        );
        let pending = PendingNotificationUndo::new(cleared.clone(), Instant::now(), 10.0);
        assert_eq!(pending.summary, "已清空 3 条通知");
        assert_eq!(pending.undo_notice, "已恢复 3 条通知");
        assert!(center.is_empty());
        center.restore_removed(cleared);
        assert_eq!(ids(&center), vec![third, second, first]);
    }

    #[test]
    fn pending_notification_undo_expires_and_truncates_long_titles() {
        let mut long = entry(AgentNotificationKind::Completed, "chat-a", "正文");
        long.title = "一个非常非常长的会话标题超过了撤销提示允许的显示长度".to_owned();
        let now = Instant::now();
        let pending = PendingNotificationUndo::new(vec![(0, long)], now, 100.0);
        assert!(pending.summary.starts_with("已移除通知「"));
        assert!(pending.summary.ends_with("…」"));
        assert!(!pending.is_expired(now));
        assert!(pending.is_expired(now + NOTIFICATION_UNDO_DURATION));
        assert_eq!(
            pending.expires_unix,
            100.0 + NOTIFICATION_UNDO_SECONDS as f64
        );
    }
}
