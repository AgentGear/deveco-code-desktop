use std::collections::HashSet;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use deveco_agent::AgentPrompt;
use serde::{Deserialize, Serialize};

use super::AiPromptImage;

pub(super) const MAX_OUTBOX_ENTRIES: usize = 12;
pub(super) const MAX_OUTBOX_BYTES: usize = 40 * 1024 * 1024;
pub(super) const MAX_OUTBOX_ERROR_CHARS: usize = 300;
const OUTBOX_VERSION: u32 = 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum SendOutboxStatus {
    #[default]
    Pending,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SendOutboxEntry {
    pub id: u64,
    pub conversation_id: String,
    pub workspace_root: String,
    pub message_id: String,
    pub display_prompt: String,
    pub request: AgentPrompt,
    pub context: Vec<String>,
    pub images: Vec<AiPromptImage>,
    pub status: SendOutboxStatus,
    pub attempts: u32,
    pub last_error: String,
    pub created_at: u64,
    pub updated_at: u64,
}

impl SendOutboxEntry {
    pub(super) fn preview(&self) -> String {
        let collapsed = self
            .display_prompt
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if collapsed.is_empty() {
            if self.request.files.is_empty() {
                "（空消息）".to_owned()
            } else {
                "（图片消息）".to_owned()
            }
        } else {
            collapsed
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct OutboxFile {
    version: u32,
    next_id: u64,
    items: Vec<SendOutboxEntry>,
}

impl Default for OutboxFile {
    fn default() -> Self {
        Self {
            version: OUTBOX_VERSION,
            next_id: 1,
            items: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub(super) struct SendOutbox {
    items: Vec<SendOutboxEntry>,
    next_id: u64,
    path: Option<PathBuf>,
}

impl Default for SendOutbox {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            next_id: 1,
            path: None,
        }
    }
}

pub(super) fn default_send_outbox_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_OUTBOX_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_OUTBOX_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    let session_path = deveco_core::user_session_path()?;
    Ok(session_path.with_file_name("send-outbox.json"))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_owned();
    }
    let mut truncated = text
        .chars()
        .take(limit.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

fn summarize_error(error: &str) -> String {
    let collapsed = error.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        "发送失败，未收到服务确认".to_owned()
    } else {
        truncate_chars(&collapsed, MAX_OUTBOX_ERROR_CHARS)
    }
}

fn entry_payload_bytes(entry: &SendOutboxEntry) -> usize {
    entry.request.text.len()
        + entry
            .request
            .mentions
            .iter()
            .map(|mention| mention.name.len() + mention.value.len() + 16)
            .sum::<usize>()
        + entry
            .request
            .files
            .iter()
            .map(|file| file.mime.len() + file.filename.len() + file.url.len())
            .sum::<usize>()
        + entry.display_prompt.len()
        + entry.context.iter().map(String::len).sum::<usize>()
}

impl SendOutbox {
    pub(super) fn load(path: PathBuf) -> Self {
        if !path.exists() {
            return Self {
                path: Some(path),
                ..Self::default()
            };
        }
        let file = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<OutboxFile>(&text).ok())
            .filter(|file| file.version == OUTBOX_VERSION);
        let Some(file) = file else {
            return Self {
                path: Some(path),
                ..Self::default()
            };
        };
        Self {
            items: file.items,
            next_id: file.next_id,
            path: Some(path),
        }
        .normalized()
    }

    fn normalized(mut self) -> Self {
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for mut item in self.items.drain(..) {
            item.conversation_id = item.conversation_id.trim().to_owned();
            if item.conversation_id.is_empty() {
                continue;
            }
            item.workspace_root = item.workspace_root.trim().to_owned();
            item.message_id = item.message_id.trim().to_owned();
            item.display_prompt = item.display_prompt.trim().to_owned();
            item.request.text = item.request.text.trim().to_owned();
            if item.request.text.is_empty() && item.request.files.is_empty() {
                continue;
            }
            item.context.retain(|label| !label.trim().is_empty());
            item.context.truncate(64);
            let mut seen_images = HashSet::new();
            item.images = item
                .images
                .into_iter()
                .filter_map(AiPromptImage::normalized)
                .filter(|image| seen_images.insert(image.path.clone()))
                .take(8)
                .collect();
            item.last_error = summarize_error(&item.last_error);
            if item.status == SendOutboxStatus::Pending {
                item.status = SendOutboxStatus::Failed;
                item.last_error = "上次发送未收到服务确认（应用已退出或中断）".to_owned();
            }
            item.attempts = item.attempts.max(1);
            if item.id == 0 || !seen.insert(item.id) {
                item.id = self.next_id.max(1);
                self.next_id = item.id.saturating_add(1);
                seen.insert(item.id);
            } else {
                self.next_id = self.next_id.max(item.id.saturating_add(1));
            }
            items.push(item);
        }
        self.next_id = self.next_id.max(1);
        items.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        items.truncate(MAX_OUTBOX_ENTRIES);
        let mut total_bytes = 0usize;
        let mut kept = Vec::with_capacity(items.len());
        for item in items {
            let bytes = entry_payload_bytes(&item);
            if !kept.is_empty() && total_bytes.saturating_add(bytes) > MAX_OUTBOX_BYTES {
                continue;
            }
            total_bytes = total_bytes.saturating_add(bytes);
            kept.push(item);
        }
        self.items = kept;
        self
    }

    fn sort(&mut self) {
        self.items.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.id.cmp(&left.id))
        });
    }

    fn payload_bytes(&self) -> usize {
        self.items.iter().map(entry_payload_bytes).sum()
    }

    fn trim_to_limits(&mut self) {
        while self.items.len() > MAX_OUTBOX_ENTRIES {
            self.items.pop();
        }
        while self.items.len() > 1 && self.payload_bytes() > MAX_OUTBOX_BYTES {
            self.items.pop();
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    pub(super) fn get(&self, id: u64) -> Option<&SendOutboxEntry> {
        self.items.iter().find(|item| item.id == id)
    }

    pub(super) fn has_pending(&self) -> bool {
        self.items
            .iter()
            .any(|item| item.status == SendOutboxStatus::Pending)
    }

    /// 记录一条已提交给运行时、尚未收到服务确认的请求。
    /// 会话为空或请求为空时返回 `None`，不进入 Outbox。
    #[cfg(test)]
    pub(super) fn record_pending(
        &mut self,
        workspace_root: &str,
        conversation_id: &str,
        display_prompt: &str,
        request: &AgentPrompt,
        context: &[String],
    ) -> Option<u64> {
        self.record_pending_with_images(
            workspace_root,
            conversation_id,
            display_prompt,
            request,
            context,
            Vec::new(),
        )
    }

    pub(super) fn record_pending_with_images(
        &mut self,
        workspace_root: &str,
        conversation_id: &str,
        display_prompt: &str,
        request: &AgentPrompt,
        context: &[String],
        images: Vec<AiPromptImage>,
    ) -> Option<u64> {
        let conversation_id = conversation_id.trim();
        if conversation_id.is_empty()
            || (request.text.trim().is_empty() && request.files.is_empty())
        {
            return None;
        }
        let message_id = request.message_id.clone().unwrap_or_default();
        let mut seen_images = HashSet::new();
        let images = images
            .into_iter()
            .filter_map(AiPromptImage::normalized)
            .filter(|image| seen_images.insert(image.path.clone()))
            .take(8)
            .collect();
        if !message_id.is_empty() {
            self.items.retain(|item| {
                !(item.conversation_id == conversation_id && item.message_id == message_id)
            });
        }
        self.next_id = self.next_id.max(1);
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let now = unix_now();
        self.items.insert(
            0,
            SendOutboxEntry {
                id,
                conversation_id: conversation_id.to_owned(),
                workspace_root: workspace_root.trim().to_owned(),
                message_id,
                display_prompt: display_prompt.trim().to_owned(),
                request: request.clone(),
                context: context.to_vec(),
                images,
                status: SendOutboxStatus::Pending,
                attempts: 1,
                last_error: String::new(),
                created_at: now,
                updated_at: now,
            },
        );
        self.sort();
        self.trim_to_limits();
        Some(id)
    }

    /// 服务确认接收后移除该条记录。
    pub(super) fn mark_delivered(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        self.items.len() != before
    }

    /// 服务确认接收时按客户端 message_id 移除发送中的记录。
    pub(super) fn mark_delivered_by_message_id(&mut self, message_id: &str) -> usize {
        let message_id = message_id.trim();
        if message_id.is_empty() {
            return 0;
        }
        let before = self.items.len();
        self.items.retain(|item| {
            !(item.message_id == message_id && item.status == SendOutboxStatus::Pending)
        });
        before.saturating_sub(self.items.len())
    }

    pub(super) fn mark_latest_pending_delivered(&mut self) -> bool {
        let Some(id) = self
            .items
            .iter()
            .find(|item| item.status == SendOutboxStatus::Pending)
            .map(|item| item.id)
        else {
            return false;
        };
        self.mark_delivered(id)
    }

    /// 发送失败：保留请求快照并记录错误原因，供重试或取回编辑。
    pub(super) fn mark_failed(&mut self, id: u64, error: &str) -> bool {
        let Some(entry) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        entry.status = SendOutboxStatus::Failed;
        entry.last_error = summarize_error(error);
        entry.updated_at = unix_now().max(entry.created_at);
        self.sort();
        true
    }

    pub(super) fn mark_failed_by_message_id(&mut self, message_id: &str, error: &str) -> bool {
        let message_id = message_id.trim();
        if message_id.is_empty() {
            return false;
        }
        let summary = summarize_error(error);
        let now = unix_now();
        let Some(entry) = self
            .items
            .iter_mut()
            .find(|item| item.message_id == message_id && item.status == SendOutboxStatus::Pending)
        else {
            return false;
        };
        entry.status = SendOutboxStatus::Failed;
        entry.last_error = summary;
        entry.updated_at = now.max(entry.created_at);
        self.sort();
        true
    }

    pub(super) fn mark_latest_pending_failed(&mut self, error: &str) -> bool {
        let Some(id) = self
            .items
            .iter()
            .find(|item| item.status == SendOutboxStatus::Pending)
            .map(|item| item.id)
        else {
            return false;
        };
        self.mark_failed(id, error)
    }

    /// 连接停止或切换工作区时，把尚未确认的发送全部转为失败。
    pub(super) fn fail_all_pending(&mut self, error: &str) -> usize {
        let summary = summarize_error(error);
        let now = unix_now();
        let mut count = 0usize;
        for item in &mut self.items {
            if item.status == SendOutboxStatus::Pending {
                item.status = SendOutboxStatus::Failed;
                item.last_error = summary.clone();
                item.updated_at = now.max(item.created_at);
                count += 1;
            }
        }
        if count > 0 {
            self.sort();
        }
        count
    }

    /// 重试前把失败项重新标记为发送中并累加尝试次数。
    pub(super) fn mark_retrying(&mut self, id: u64) -> bool {
        let Some(entry) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if entry.status != SendOutboxStatus::Failed {
            return false;
        }
        entry.status = SendOutboxStatus::Pending;
        entry.attempts = entry.attempts.saturating_add(1);
        entry.last_error.clear();
        entry.updated_at = unix_now().max(entry.created_at);
        self.sort();
        true
    }

    /// 重试前同步请求快照（例如补齐缺失的 message_id），保持与待确认记录一致。
    pub(super) fn sync_request(&mut self, id: u64, request: &AgentPrompt) -> bool {
        let Some(entry) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        entry.message_id = request.message_id.clone().unwrap_or_default();
        entry.request = request.clone();
        entry.updated_at = unix_now().max(entry.created_at);
        true
    }

    pub(super) fn failed_for(
        &self,
        conversation_id: &str,
    ) -> impl Iterator<Item = &SendOutboxEntry> {
        let conversation_id = conversation_id.trim().to_owned();
        self.items.iter().filter(move |item| {
            item.conversation_id == conversation_id && item.status == SendOutboxStatus::Failed
        })
    }

    pub(super) fn failed_by_message_id(
        &self,
        conversation_id: &str,
        message_id: &str,
    ) -> Option<u64> {
        let conversation_id = conversation_id.trim();
        let message_id = message_id.trim();
        if message_id.is_empty() {
            return None;
        }
        self.items
            .iter()
            .find(|item| {
                item.conversation_id == conversation_id
                    && item.message_id == message_id
                    && item.status == SendOutboxStatus::Failed
            })
            .map(|item| item.id)
    }

    pub(super) fn remove(&mut self, id: u64) -> Option<SendOutboxEntry> {
        let index = self.items.iter().position(|item| item.id == id)?;
        Some(self.items.remove(index))
    }

    pub(super) fn take_conversation(&mut self, conversation_id: &str) -> Vec<SendOutboxEntry> {
        let conversation_id = conversation_id.trim();
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            if item.conversation_id == conversation_id {
                removed.push(item);
            } else {
                kept.push(item);
            }
        }
        self.items = kept;
        removed
    }

    pub(super) fn restore_removed(&mut self, entries: Vec<SendOutboxEntry>) {
        for entry in entries {
            if self.items.iter().any(|item| item.id == entry.id) {
                continue;
            }
            self.next_id = self.next_id.max(entry.id.saturating_add(1));
            self.items.push(entry);
        }
        self.sort();
        self.trim_to_limits();
    }

    pub(super) fn retain_conversations(&mut self, valid: &HashSet<String>) -> usize {
        let before = self.items.len();
        self.items
            .retain(|item| valid.contains(&item.conversation_id));
        before.saturating_sub(self.items.len())
    }

    pub(super) fn save(&self) -> Result<(), String> {
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        let file = OutboxFile {
            version: OUTBOX_VERSION,
            next_id: self.next_id.max(1),
            items: self.items.clone(),
        };
        save_outbox_file(path, &file)
    }
}

fn save_outbox_file(path: &Path, file: &OutboxFile) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("未送达消息存储路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建未送达消息目录 {}: {error}", parent.display()))?;
    let mut encoded = serde_json::to_string_pretty(file)
        .map_err(|error| format!("无法序列化未送达消息: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".send-outbox-{}-{nonce}-{sequence}.tmp",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut handle = options.open(&temporary).map_err(|error| {
        format!(
            "无法创建临时未送达消息文件 {}: {error}",
            temporary.display()
        )
    })?;
    if let Err(error) = handle
        .write_all(encoded.as_bytes())
        .and_then(|()| handle.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时未送达消息文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(handle);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换未送达消息文件 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法安装未送达消息文件 {}: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use deveco_agent::AgentPromptFile;

    use super::*;

    fn temporary_directory(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "deveco-send-outbox-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn request(text: &str) -> AgentPrompt {
        let mut prompt = AgentPrompt::new(text);
        prompt.assign_fresh_message_id();
        prompt
    }

    #[test]
    fn record_pending_tracks_request_and_clears_on_delivery() {
        let mut outbox = SendOutbox::default();
        let prompt = request("解释这段代码");
        let id = outbox
            .record_pending(
                "/tmp/alpha",
                "chat-a",
                "解释这段代码",
                &prompt,
                &["src/main.rs".to_owned()],
            )
            .unwrap();
        let entry = outbox.get(id).unwrap();
        assert_eq!(entry.status, SendOutboxStatus::Pending);
        assert_eq!(entry.attempts, 1);
        assert_eq!(entry.request.text, "解释这段代码");
        assert_eq!(entry.context, ["src/main.rs"]);
        assert_eq!(entry.message_id, prompt.message_id.clone().unwrap());
        assert!(outbox.failed_for("chat-a").next().is_none());
        assert!(outbox.mark_delivered(id));
        assert!(!outbox.mark_delivered(id));
        assert_eq!(outbox.len(), 0);
    }

    #[test]
    fn record_pending_requires_conversation_and_content() {
        let mut outbox = SendOutbox::default();
        let prompt = request("hello");
        assert!(
            outbox
                .record_pending("/tmp", "", "hello", &prompt, &[])
                .is_none()
        );
        assert!(
            outbox
                .record_pending("/tmp", "chat", "", &AgentPrompt::default(), &[])
                .is_none()
        );
        let mut image_only = AgentPrompt::default();
        image_only.files.push(AgentPromptFile::from_bytes(
            "image/png",
            "a.png",
            &[1, 2, 3],
        ));
        image_only.assign_fresh_message_id();
        let id = outbox
            .record_pending("/tmp", "chat", "", &image_only, &[])
            .unwrap();
        assert_eq!(outbox.get(id).unwrap().preview(), "（图片消息）");
    }

    #[test]
    fn pending_prompt_images_are_normalized_and_deduplicated() {
        let mut outbox = SendOutbox::default();
        let prompt = request("compare screenshots");
        let image = AiPromptImage {
            path: PathBuf::from("/tmp/shot.png"),
            filename: "  ".to_owned(),
            mime: " image/png ".to_owned(),
        };
        let id = outbox
            .record_pending_with_images(
                "/tmp",
                "chat",
                "compare screenshots",
                &prompt,
                &[],
                vec![image.clone(), image],
            )
            .unwrap();
        let entry = outbox.get(id).unwrap();
        assert_eq!(entry.images.len(), 1);
        assert_eq!(entry.images[0].filename, "shot.png");
        assert_eq!(entry.images[0].mime, "image/png");
    }

    #[test]
    fn failed_entries_surface_per_conversation_and_retry_increments_attempts() {
        let mut outbox = SendOutbox::default();
        let first = request("first");
        let first_id = outbox
            .record_pending("/tmp/alpha", "chat-a", "first", &first, &[])
            .unwrap();
        let second = request("second");
        let second_id = outbox
            .record_pending("/tmp/alpha", "chat-b", "second", &second, &[])
            .unwrap();
        assert!(outbox.mark_failed(first_id, "连接超时\n请重试"));
        assert!(outbox.mark_failed(second_id, "服务不可用"));
        let alpha = outbox.failed_for("chat-a").collect::<Vec<_>>();
        assert_eq!(alpha.len(), 1);
        assert_eq!(alpha[0].last_error, "连接超时 请重试");
        assert_eq!(
            outbox.failed_by_message_id("chat-a", first.message_id.as_deref().unwrap()),
            Some(first_id)
        );
        assert_eq!(
            outbox.failed_by_message_id("chat-b", first.message_id.as_deref().unwrap()),
            None
        );
        assert!(outbox.mark_retrying(first_id));
        assert!(!outbox.mark_retrying(first_id));
        let retried = outbox.get(first_id).unwrap();
        assert_eq!(retried.status, SendOutboxStatus::Pending);
        assert_eq!(retried.attempts, 2);
        assert!(retried.last_error.is_empty());
        assert!(outbox.mark_failed(first_id, "仍然失败"));
        assert_eq!(outbox.get(first_id).unwrap().attempts, 2);
        assert_eq!(outbox.get(first_id).unwrap().last_error, "仍然失败");
    }

    #[test]
    fn long_errors_are_collapsed_and_truncated() {
        let mut outbox = SendOutbox::default();
        let prompt = request("hello");
        let id = outbox
            .record_pending("/tmp", "chat", "hello", &prompt, &[])
            .unwrap();
        let long = format!("  失败\n{}  ", "原因".repeat(MAX_OUTBOX_ERROR_CHARS));
        outbox.mark_failed(id, &long);
        let error = &outbox.get(id).unwrap().last_error;
        assert!(!error.contains('\n'));
        assert_eq!(error.chars().count(), MAX_OUTBOX_ERROR_CHARS);
        assert!(error.ends_with('…'));
    }

    #[test]
    fn remove_take_and_retain_conversations_scope_entries() {
        let mut outbox = SendOutbox::default();
        let a1 = outbox
            .record_pending("/tmp", "chat-a", "a1", &request("a1"), &[])
            .unwrap();
        let a2 = outbox
            .record_pending("/tmp", "chat-a", "a2", &request("a2"), &[])
            .unwrap();
        let b1 = outbox
            .record_pending("/tmp", "chat-b", "b1", &request("b1"), &[])
            .unwrap();
        assert_eq!(outbox.take_conversation("chat-a").len(), 2);
        assert!(outbox.get(a1).is_none() && outbox.get(a2).is_none());
        assert_eq!(outbox.remove(b1).unwrap().display_prompt, "b1");
        assert!(outbox.remove(b1).is_none());
        for index in 0..4 {
            outbox
                .record_pending("/tmp", &format!("chat-{index}"), "x", &request("x"), &[])
                .unwrap();
        }
        let valid = HashSet::from(["chat-0".to_owned(), "chat-1".to_owned()]);
        assert_eq!(outbox.retain_conversations(&valid), 2);
        assert_eq!(outbox.len(), 2);
    }

    #[test]
    fn outbox_caps_entry_count_and_total_payload() {
        let mut outbox = SendOutbox::default();
        let mut ids = Vec::new();
        for index in 0..MAX_OUTBOX_ENTRIES + 3 {
            let prompt = request(&format!("prompt {index}"));
            ids.push(
                outbox
                    .record_pending("/tmp", "chat", &format!("prompt {index}"), &prompt, &[])
                    .unwrap(),
            );
        }
        assert_eq!(outbox.len(), MAX_OUTBOX_ENTRIES);
        let oldest = ids.first().copied().unwrap();
        assert!(outbox.get(oldest).is_none());
        let mut big = SendOutbox::default();
        let chunk = "x".repeat(MAX_OUTBOX_BYTES / 3);
        for index in 0..3 {
            let prompt = request(&chunk);
            big.record_pending("/tmp", "chat", &format!("big {index}"), &prompt, &[])
                .unwrap();
        }
        assert!(big.len() < 3);
        assert!(big.payload_bytes() <= MAX_OUTBOX_BYTES);
    }

    #[test]
    fn duplicate_message_id_replaces_previous_pending_entry() {
        let mut outbox = SendOutbox::default();
        let prompt = request("hello");
        let first = outbox
            .record_pending("/tmp", "chat", "hello", &prompt, &[])
            .unwrap();
        let second = outbox
            .record_pending("/tmp", "chat", "hello again", &prompt, &[])
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox.get(second).unwrap().display_prompt, "hello again");
    }

    #[test]
    fn load_converts_pending_to_failed_and_round_trips_requests() {
        let directory = temporary_directory("roundtrip");
        let path = directory.join("send-outbox.json");
        let mut outbox = SendOutbox::load(path.clone());
        let mut prompt = AgentPrompt::new("带图片的请求");
        prompt.assign_fresh_message_id();
        prompt.files.push(AgentPromptFile::from_bytes(
            "image/png",
            "shot.png",
            &[9, 8, 7],
        ));
        outbox
            .record_pending(
                "/tmp/alpha",
                "chat-a",
                "带图片的请求",
                &prompt,
                &["工作区记忆 ×1".to_owned()],
            )
            .unwrap();
        outbox.save().unwrap();
        let reloaded = SendOutbox::load(path.clone());
        assert_eq!(reloaded.len(), 1);
        let entry = reloaded.failed_for("chat-a").next().unwrap();
        assert_eq!(entry.status, SendOutboxStatus::Failed);
        assert!(entry.last_error.contains("未收到服务确认"));
        assert_eq!(entry.request.files.len(), 1);
        assert_eq!(entry.request.files[0].filename, "shot.png");
        assert_eq!(entry.request.mentions.len(), 0);
        assert_eq!(entry.context, ["工作区记忆 ×1"]);
        assert_eq!(entry.attempts, 1);
        fs::write(&path, "{broken").unwrap();
        assert_eq!(SendOutbox::load(path.clone()).len(), 0);
        fs::write(&path, "{\"version\":999,\"next_id\":1,\"items\":[]}").unwrap();
        assert_eq!(SendOutbox::load(path).len(), 0);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn load_drops_empty_entries_and_repairs_ids() {
        let directory = temporary_directory("normalize");
        let path = directory.join("send-outbox.json");
        let file = OutboxFile {
            version: OUTBOX_VERSION,
            next_id: 5,
            items: vec![
                SendOutboxEntry {
                    id: 2,
                    conversation_id: "chat-a".to_owned(),
                    request: AgentPrompt::new("keep"),
                    message_id: "m1".to_owned(),
                    ..SendOutboxEntry::default()
                },
                SendOutboxEntry {
                    id: 2,
                    conversation_id: "chat-a".to_owned(),
                    request: AgentPrompt::new("duplicate"),
                    message_id: "m2".to_owned(),
                    attempts: 0,
                    ..SendOutboxEntry::default()
                },
                SendOutboxEntry {
                    id: 3,
                    conversation_id: "  ".to_owned(),
                    request: AgentPrompt::new("drop"),
                    ..SendOutboxEntry::default()
                },
                SendOutboxEntry {
                    id: 4,
                    conversation_id: "chat-b".to_owned(),
                    request: AgentPrompt::default(),
                    ..SendOutboxEntry::default()
                },
            ],
        };
        fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        let outbox = SendOutbox::load(path);
        assert_eq!(outbox.len(), 2);
        let ids = outbox.items.iter().map(|item| item.id).collect::<Vec<_>>();
        assert!(ids.contains(&2));
        assert!(ids.iter().any(|id| *id >= 5));
        assert!(outbox.items.iter().all(|item| item.attempts >= 1));
        assert!(
            outbox
                .items
                .iter()
                .all(|item| item.status == SendOutboxStatus::Failed)
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn delivery_and_failure_correlate_by_message_id_and_ignore_other_pending() {
        let mut outbox = SendOutbox::default();
        let first = request("first");
        let second = request("second");
        outbox
            .record_pending("/tmp", "chat", "first", &first, &[])
            .unwrap();
        outbox
            .record_pending("/tmp", "chat", "second", &second, &[])
            .unwrap();
        assert!(outbox.has_pending());
        assert_eq!(outbox.mark_delivered_by_message_id("msg_unknown"), 0);
        assert_eq!(
            outbox.mark_delivered_by_message_id(first.message_id.as_deref().unwrap()),
            1
        );
        assert_eq!(outbox.len(), 1);
        assert_eq!(
            outbox.get(outbox.items[0].id).unwrap().message_id,
            second.message_id.clone().unwrap()
        );
        assert!(outbox.has_pending());
        assert!(
            outbox.mark_failed_by_message_id(second.message_id.as_deref().unwrap(), "服务拒绝请求")
        );
        assert!(!outbox.has_pending());
        assert_eq!(
            outbox.failed_for("chat").next().unwrap().last_error,
            "服务拒绝请求"
        );
        assert!(
            !outbox
                .mark_failed_by_message_id(second.message_id.as_deref().unwrap(), "重复失败事件")
        );
        assert_eq!(
            outbox.failed_for("chat").next().unwrap().last_error,
            "服务拒绝请求"
        );
        assert_eq!(
            outbox.mark_delivered_by_message_id(second.message_id.as_deref().unwrap()),
            0
        );
        assert_eq!(outbox.failed_for("chat").count(), 1);
    }

    #[test]
    fn latest_pending_fallbacks_and_fail_all_pending() {
        let mut outbox = SendOutbox::default();
        assert!(!outbox.mark_latest_pending_delivered());
        assert!(!outbox.mark_latest_pending_failed("无记录"));
        let first = request("first");
        let second = request("second");
        outbox
            .record_pending("/tmp", "chat-a", "first", &first, &[])
            .unwrap();
        outbox
            .record_pending("/tmp", "chat-b", "second", &second, &[])
            .unwrap();
        assert!(outbox.mark_latest_pending_delivered());
        assert_eq!(outbox.len(), 1);
        assert_eq!(
            outbox.items[0].message_id,
            first.message_id.clone().unwrap()
        );
        assert!(outbox.mark_latest_pending_failed("连接中断"));
        assert!(!outbox.mark_latest_pending_failed("重复"));
        assert_eq!(outbox.failed_for("chat-a").count(), 1);
        for _ in 0..3 {
            let prompt = request("pending");
            outbox
                .record_pending("/tmp", "chat", "pending", &prompt, &[])
                .unwrap();
        }
        assert_eq!(outbox.fail_all_pending("服务已停止"), 3);
        assert!(!outbox.has_pending());
        assert_eq!(outbox.failed_for("chat").count(), 3);
        assert_eq!(outbox.fail_all_pending("不再有发送中"), 0);
    }

    #[test]
    fn removing_and_restoring_a_conversation_preserves_its_outbox_entries() {
        let mut outbox = SendOutbox::default();
        outbox
            .record_pending("/tmp", "chat-a", "first", &request("first"), &[])
            .unwrap();
        outbox
            .record_pending("/tmp", "chat-b", "second", &request("second"), &[])
            .unwrap();

        let removed = outbox.take_conversation("chat-a");

        assert_eq!(removed.len(), 1);
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox.failed_for("chat-a").count(), 0);

        outbox.restore_removed(removed);

        assert_eq!(outbox.len(), 2);
        assert_eq!(
            outbox
                .items
                .iter()
                .filter(|entry| entry.conversation_id == "chat-a")
                .count(),
            1
        );
        assert_eq!(
            outbox
                .items
                .iter()
                .filter(|entry| entry.conversation_id == "chat-b")
                .count(),
            1
        );
    }
}
