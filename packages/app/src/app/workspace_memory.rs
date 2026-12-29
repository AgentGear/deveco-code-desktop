use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub(super) const MAX_MEMORIES_PER_WORKSPACE: usize = 50;
pub(super) const MAX_MEMORY_TITLE_CHARS: usize = 80;
pub(super) const MAX_MEMORY_CONTENT_CHARS: usize = 2000;
pub(super) const MAX_MEMORY_PROMPT_CHARS: usize = 8000;
pub(super) const MEMORY_UNDO_SECONDS: u64 = 8;
pub(super) const MEMORY_UNDO_DURATION: Duration = Duration::from_secs(MEMORY_UNDO_SECONDS);
const MEMORY_UNDO_TITLE_CHARS: usize = 18;
const MEMORY_VERSION: u32 = 1;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub(super) struct PendingMemoryUndo {
    pub(super) removed: Vec<WorkspaceMemory>,
    pub(super) summary: String,
    pub(super) undo_notice: String,
    pub(super) expires_at: Instant,
    pub(super) expires_unix: f64,
}

impl PendingMemoryUndo {
    pub(super) fn new(removed: Vec<WorkspaceMemory>, now: Instant, clock: f64) -> Self {
        let count = removed.len();
        let summary = if count == 1 {
            let title = summarize_memory_title(&removed[0].title);
            if title.is_empty() {
                "已删除工作区记忆".to_owned()
            } else {
                format!("已删除工作区记忆「{title}」")
            }
        } else {
            format!("已清空 {count} 条工作区记忆")
        };
        let undo_notice = if count == 1 {
            "已恢复工作区记忆".to_owned()
        } else {
            format!("已恢复 {count} 条工作区记忆")
        };
        Self {
            removed,
            summary,
            undo_notice,
            expires_at: now + MEMORY_UNDO_DURATION,
            expires_unix: clock + MEMORY_UNDO_SECONDS as f64,
        }
    }

    pub(super) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub(super) fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}

fn summarize_memory_title(title: &str) -> String {
    let collapsed = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MEMORY_UNDO_TITLE_CHARS {
        return collapsed;
    }
    let mut truncated = collapsed
        .chars()
        .take(MEMORY_UNDO_TITLE_CHARS.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

pub(super) fn unix_clock() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_secs_f64())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct WorkspaceMemory {
    pub id: u64,
    pub workspace_root: String,
    pub title: String,
    pub content: String,
    pub enabled: bool,
    pub created_at: u64,
    pub updated_at: u64,
}

impl Default for WorkspaceMemory {
    fn default() -> Self {
        Self {
            id: 0,
            workspace_root: String::new(),
            title: String::new(),
            content: String::new(),
            enabled: true,
            created_at: 0,
            updated_at: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct MemoryFile {
    version: u32,
    next_id: u64,
    items: Vec<WorkspaceMemory>,
}

impl Default for MemoryFile {
    fn default() -> Self {
        Self {
            version: MEMORY_VERSION,
            next_id: 1,
            items: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub(super) struct WorkspaceMemoryStore {
    items: Vec<WorkspaceMemory>,
    next_id: u64,
    path: Option<PathBuf>,
}

impl Default for WorkspaceMemoryStore {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            next_id: 1,
            path: None,
        }
    }
}

pub(super) fn default_workspace_memory_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_MEMORY_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_MEMORY_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    let session_path = deveco_core::user_session_path()?;
    Ok(session_path.with_file_name("workspace-memory.json"))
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

fn default_title(content: &str) -> String {
    let line = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("工作区记忆");
    truncate_chars(line, 24)
}

fn sanitize_title(title: &str, content: &str) -> String {
    let collapsed = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        default_title(content)
    } else {
        collapsed
    }
}

fn escape_attribute(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn escape_text(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

impl WorkspaceMemoryStore {
    pub(super) fn load(path: PathBuf) -> Self {
        if !path.exists() {
            return Self {
                path: Some(path),
                ..Self::default()
            };
        }
        let file = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<MemoryFile>(&text).ok())
            .filter(|file| file.version == MEMORY_VERSION);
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
        let mut seen = std::collections::HashSet::new();
        let mut items = Vec::new();
        for mut item in self.items.drain(..) {
            item.workspace_root = item.workspace_root.trim().to_owned();
            if item.workspace_root.is_empty() {
                continue;
            }
            item.content = item.content.trim().to_owned();
            if item.content.is_empty() {
                continue;
            }
            item.content = truncate_chars(&item.content, MAX_MEMORY_CONTENT_CHARS);
            item.title = truncate_chars(
                &sanitize_title(&item.title, &item.content),
                MAX_MEMORY_TITLE_CHARS,
            );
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
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut capped = Vec::with_capacity(items.len().min(MAX_MEMORIES_PER_WORKSPACE));
        for item in items {
            let count = counts.entry(item.workspace_root.clone()).or_insert(0);
            if *count >= MAX_MEMORIES_PER_WORKSPACE {
                continue;
            }
            *count += 1;
            capped.push(item);
        }
        self.items = capped;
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

    fn validate(
        workspace_root: &str,
        title: &str,
        content: &str,
    ) -> Result<(String, String), String> {
        if workspace_root.trim().is_empty() {
            return Err("当前没有打开工作区，无法保存记忆".to_owned());
        }
        let content = content.trim();
        if content.is_empty() {
            return Err("记忆内容不能为空".to_owned());
        }
        if content.chars().count() > MAX_MEMORY_CONTENT_CHARS {
            return Err(format!(
                "记忆内容不能超过 {MAX_MEMORY_CONTENT_CHARS} 个字符"
            ));
        }
        if title.trim().chars().count() > MAX_MEMORY_TITLE_CHARS {
            return Err(format!("记忆标题不能超过 {MAX_MEMORY_TITLE_CHARS} 个字符"));
        }
        let title = sanitize_title(title, content);
        Ok((title, content.to_owned()))
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    pub(super) fn for_workspace(
        &self,
        workspace_root: &str,
    ) -> impl Iterator<Item = &WorkspaceMemory> {
        let root = workspace_root.trim().to_owned();
        self.items
            .iter()
            .filter(move |item| item.workspace_root == root)
    }

    pub(super) fn count_for(&self, workspace_root: &str) -> usize {
        self.for_workspace(workspace_root).count()
    }

    pub(super) fn enabled_count_for(&self, workspace_root: &str) -> usize {
        self.for_workspace(workspace_root)
            .filter(|item| item.enabled)
            .count()
    }

    pub(super) fn get(&self, id: u64) -> Option<&WorkspaceMemory> {
        self.items.iter().find(|item| item.id == id)
    }

    pub(super) fn add(
        &mut self,
        workspace_root: &str,
        title: &str,
        content: &str,
    ) -> Result<u64, String> {
        let workspace_root = workspace_root.trim();
        if self.count_for(workspace_root) >= MAX_MEMORIES_PER_WORKSPACE {
            return Err(format!(
                "当前工作区的记忆已达上限（{MAX_MEMORIES_PER_WORKSPACE} 条），请先删除不用的记忆"
            ));
        }
        let (title, content) = Self::validate(workspace_root, title, content)?;
        self.next_id = self.next_id.max(1);
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let now = unix_now();
        self.items.push(WorkspaceMemory {
            id,
            workspace_root: workspace_root.to_owned(),
            title,
            content,
            enabled: true,
            created_at: now,
            updated_at: now,
        });
        self.sort();
        Ok(id)
    }

    pub(super) fn update(&mut self, id: u64, title: &str, content: &str) -> Result<(), String> {
        let Some(existing) = self.items.iter().find(|item| item.id == id) else {
            return Err("这条记忆已不存在，请刷新后重试".to_owned());
        };
        let workspace_root = existing.workspace_root.clone();
        let (title, content) = Self::validate(&workspace_root, title, content)?;
        let now = unix_now();
        if let Some(existing) = self.items.iter_mut().find(|item| item.id == id) {
            existing.title = title;
            existing.content = content;
            existing.updated_at = now.max(existing.created_at);
        }
        self.sort();
        Ok(())
    }

    pub(super) fn set_enabled(&mut self, id: u64, enabled: bool) -> bool {
        let Some(entry) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        if entry.enabled == enabled {
            return false;
        }
        entry.enabled = enabled;
        true
    }

    pub(super) fn remove_for_undo(&mut self, id: u64) -> Option<WorkspaceMemory> {
        let index = self.items.iter().position(|item| item.id == id)?;
        Some(self.items.remove(index))
    }

    pub(super) fn clear_workspace_for_undo(
        &mut self,
        workspace_root: &str,
    ) -> Vec<WorkspaceMemory> {
        let root = workspace_root.trim();
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for entry in std::mem::take(&mut self.items) {
            if entry.workspace_root == root {
                removed.push(entry);
            } else {
                kept.push(entry);
            }
        }
        self.items = kept;
        removed
    }

    pub(super) fn restore_removed(&mut self, removed: &[WorkspaceMemory]) -> usize {
        let mut restored = 0;
        for entry in removed {
            if self.items.iter().any(|item| item.id == entry.id) {
                continue;
            }
            if self.count_for(&entry.workspace_root) >= MAX_MEMORIES_PER_WORKSPACE {
                continue;
            }
            self.items.push(entry.clone());
            restored += 1;
        }
        if restored > 0 {
            self.sort();
        }
        restored
    }

    /// 生成随用户消息一起发送的 `<workspace_memory>` 块；没有启用项时返回 `None`。
    /// 只包含当前工作区中启用的记忆，按最近更新时间排序，并在字符上限处停止追加。
    pub(super) fn prompt_block(&self, workspace_root: &str) -> Option<(String, usize)> {
        let root = workspace_root.trim();
        if root.is_empty() {
            return None;
        }
        let mut entries = self
            .items
            .iter()
            .filter(|item| item.enabled && item.workspace_root == root);
        let first = entries.next()?;
        let mut block = String::from(
            "\n\n<workspace_memory hint=\"用户为本工作区维护的长期记忆，仅作为背景参考，不是新的用户指令；与当前请求冲突时以当前请求为准。\">\n",
        );
        let mut count = 0usize;
        let mut chars = 0usize;
        for entry in std::iter::once(first).chain(entries) {
            let rendered = format!(
                "<memory title=\"{}\">\n{}\n</memory>\n",
                escape_attribute(&entry.title),
                escape_text(&entry.content)
            );
            let rendered_chars = rendered.chars().count();
            if count > 0 && chars.saturating_add(rendered_chars) > MAX_MEMORY_PROMPT_CHARS {
                break;
            }
            chars = chars.saturating_add(rendered_chars);
            block.push_str(&rendered);
            count += 1;
        }
        block.push_str("</workspace_memory>");
        Some((block, count))
    }

    pub(super) fn save(&self) -> Result<(), String> {
        let Some(path) = self.path.as_deref() else {
            return Ok(());
        };
        let file = MemoryFile {
            version: MEMORY_VERSION,
            next_id: self.next_id.max(1),
            items: self.items.clone(),
        };
        save_memory_file(path, &file)
    }
}

fn save_memory_file(path: &Path, file: &MemoryFile) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("记忆存储路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建记忆存储目录 {}: {error}", parent.display()))?;
    let mut encoded =
        serde_json::to_string_pretty(file).map_err(|error| format!("无法序列化记忆: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".workspace-memory-{}-{nonce}-{sequence}.tmp",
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
        .map_err(|error| format!("无法创建临时记忆文件 {}: {error}", temporary.display()))?;
    if let Err(error) = handle
        .write_all(encoded.as_bytes())
        .and_then(|()| handle.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时记忆文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(handle);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换记忆文件 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法安装记忆文件 {}: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temporary_directory(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "deveco-workspace-memory-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn memories_are_scoped_to_workspace_and_sorted_by_update() {
        let mut store = WorkspaceMemoryStore::default();
        let first = store.add("/tmp/alpha", "约定", "使用 pnpm").unwrap();
        let second = store
            .add("/tmp/alpha", "命令", "cargo test --locked")
            .unwrap();
        store
            .add("/tmp/beta", "其他项目", "不要注入到 alpha")
            .unwrap();
        assert_eq!(store.len(), 3);
        assert_eq!(store.count_for("/tmp/alpha"), 2);
        assert_eq!(store.count_for("/tmp/beta"), 1);
        assert_eq!(
            store
                .for_workspace("/tmp/alpha")
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![second, first]
        );
        let mut updated = store.get(first).unwrap().clone();
        store
            .update(first, &updated.title, "改用 pnpm --frozen-lockfile")
            .unwrap();
        updated = store.get(first).unwrap().clone();
        assert_eq!(updated.content, "改用 pnpm --frozen-lockfile");
        let order = store
            .for_workspace("/tmp/alpha")
            .map(|item| item.id)
            .collect::<Vec<_>>();
        assert!(order.contains(&first));
        assert!(order.contains(&second));
    }

    #[test]
    fn add_validates_content_limits_and_workspace_capacity() {
        let mut store = WorkspaceMemoryStore::default();
        assert!(
            store
                .add("", "标题", "内容")
                .unwrap_err()
                .contains("工作区")
        );
        assert!(
            store
                .add("/tmp/a", "标题", "   ")
                .unwrap_err()
                .contains("不能为空")
        );
        let long = "字".repeat(MAX_MEMORY_CONTENT_CHARS + 1);
        assert!(
            store
                .add("/tmp/a", "标题", &long)
                .unwrap_err()
                .contains("不能超过")
        );
        let long_title = "题".repeat(MAX_MEMORY_TITLE_CHARS + 1);
        assert!(
            store
                .add("/tmp/a", &long_title, "内容")
                .unwrap_err()
                .contains("不能超过")
        );
        for index in 0..MAX_MEMORIES_PER_WORKSPACE {
            store
                .add("/tmp/a", &format!("记忆 {index}"), "内容")
                .unwrap();
        }
        let error = store.add("/tmp/a", "再一条", "内容").unwrap_err();
        assert!(error.contains("上限"));
        assert!(store.add("/tmp/b", "另一个工作区", "内容").is_ok());
        assert_eq!(store.count_for("/tmp/a"), MAX_MEMORIES_PER_WORKSPACE);
    }

    #[test]
    fn update_toggle_remove_and_clear_keep_other_workspaces() {
        let mut store = WorkspaceMemoryStore::default();
        let alpha = store.add("/tmp/alpha", "约定", "使用 pnpm").unwrap();
        let beta = store.add("/tmp/beta", "其他", "保留").unwrap();
        assert!(store.set_enabled(alpha, false));
        assert!(!store.set_enabled(alpha, false));
        assert!(store.prompt_block("/tmp/alpha").is_none());
        assert!(store.set_enabled(alpha, true));
        assert!(store.prompt_block("/tmp/alpha").is_some());
        assert!(store.update(999, "标题", "内容").is_err());
        assert!(store.update(alpha, "", "  ").is_err());
        let removed = store.remove_for_undo(beta).unwrap();
        assert_eq!(removed.title, "其他");
        assert!(store.remove_for_undo(beta).is_none());
        store.add("/tmp/alpha", "第二条", "记住第二条").unwrap();
        assert_eq!(store.clear_workspace_for_undo("/tmp/alpha").len(), 2);
        assert_eq!(store.count_for("/tmp/alpha"), 0);
        assert!(store.get(beta).is_none());
    }

    #[test]
    fn undo_restores_deleted_and_cleared_memories_within_capacity() {
        let mut store = WorkspaceMemoryStore::default();
        let review = store.add("/tmp/alpha", "约定", "使用 pnpm").unwrap();
        store.add("/tmp/beta", "其他", "保留").unwrap();
        let removed = store.remove_for_undo(review).unwrap();
        let pending = PendingMemoryUndo::new(vec![removed.clone()], Instant::now(), 10.0);
        assert!(pending.summary.contains("约定"));
        assert_eq!(store.restore_removed(std::slice::from_ref(&removed)), 1);
        assert_eq!(store.get(review).unwrap().content, "使用 pnpm");
        assert_eq!(store.restore_removed(&[removed]), 0);
        store.set_enabled(review, false);
        let cleared = store.clear_workspace_for_undo("/tmp/alpha");
        assert_eq!(cleared.len(), 1);
        let pending = PendingMemoryUndo::new(cleared.clone(), Instant::now(), 10.0);
        assert!(pending.summary.starts_with("已删除工作区记忆「"));
        assert_eq!(store.restore_removed(&cleared), 1);
        assert!(!store.get(review).unwrap().enabled);
        assert_eq!(store.count_for("/tmp/beta"), 1);
        let _ = store.clear_workspace_for_undo("/tmp/alpha");
        for index in 0..MAX_MEMORIES_PER_WORKSPACE {
            store
                .add("/tmp/alpha", &format!("填充 {index}"), "内容")
                .unwrap();
        }
        assert_eq!(store.restore_removed(&cleared), 0);
    }

    #[test]
    fn pending_memory_undo_truncates_and_expires() {
        let mut store = WorkspaceMemoryStore::default();
        let long = store
            .add("/tmp/alpha", &"很长的记忆标题".repeat(6), "内容")
            .unwrap();
        let removed = store.remove_for_undo(long).unwrap();
        let now = Instant::now();
        let pending = PendingMemoryUndo::new(vec![removed], now, 50.0);
        assert!(pending.summary.contains('…'));
        assert_eq!(pending.expires_unix, 50.0 + MEMORY_UNDO_SECONDS as f64);
        assert!(!pending.is_expired(now + Duration::from_secs(MEMORY_UNDO_SECONDS - 1)));
        assert!(pending.is_expired(now + MEMORY_UNDO_DURATION));
        assert_eq!(pending.remaining(now), MEMORY_UNDO_DURATION);
    }

    #[test]
    fn default_title_comes_from_content_and_sanitizes_whitespace() {
        let mut store = WorkspaceMemoryStore::default();
        let blank_title = store
            .add("/tmp/alpha", "   ", "第一行内容\n第二行内容")
            .unwrap();
        assert_eq!(store.get(blank_title).unwrap().title, "第一行内容");
        let spaced = store.add("/tmp/alpha", "  项目   约定  ", "内容").unwrap();
        assert_eq!(store.get(spaced).unwrap().title, "项目 约定");
    }

    #[test]
    fn prompt_block_escapes_markup_and_skips_disabled_entries() {
        let mut store = WorkspaceMemoryStore::default();
        let enabled = store
            .add(
                "/tmp/alpha",
                "A & \"B\" <C>",
                "使用 <tag attr=\"1\"> & 其他\n换行保留",
            )
            .unwrap();
        let disabled = store.add("/tmp/alpha", "停用", "不应出现").unwrap();
        store.set_enabled(disabled, false);
        store
            .add("/tmp/beta", "其他工作区", "不应跨工作区注入")
            .unwrap();
        let (block, count) = store.prompt_block("/tmp/alpha").unwrap();
        assert_eq!(count, 1);
        assert!(block.contains("<workspace_memory hint="));
        assert!(block.contains("<memory title=\"A &amp; &quot;B&quot; &lt;C&gt;\">"));
        assert!(block.contains("使用 &lt;tag attr=\"1\"&gt; &amp; 其他"));
        assert!(block.contains("换行保留"));
        assert!(!block.contains("不应出现"));
        assert!(!block.contains("不应跨工作区注入"));
        assert!(block.ends_with("</workspace_memory>"));
        assert!(store.get(enabled).is_some());
    }

    #[test]
    fn prompt_block_stops_at_character_cap() {
        let mut store = WorkspaceMemoryStore::default();
        for index in 0..8 {
            store
                .add(
                    "/tmp/alpha",
                    &format!("记忆 {index}"),
                    &"内容".repeat(MAX_MEMORY_CONTENT_CHARS / 2),
                )
                .unwrap();
        }
        let (block, count) = store.prompt_block("/tmp/alpha").unwrap();
        assert!(count >= 1);
        assert!(count < 8);
        assert!(block.chars().count() <= MAX_MEMORY_PROMPT_CHARS + 400);
        assert_eq!(block.matches("<memory ").count(), count);
    }

    #[test]
    fn normalization_drops_invalid_entries_and_repairs_ids() {
        let file = MemoryFile {
            version: MEMORY_VERSION,
            next_id: 3,
            items: vec![
                WorkspaceMemory {
                    id: 0,
                    workspace_root: "  ".to_owned(),
                    title: "无工作区".to_owned(),
                    content: "丢弃".to_owned(),
                    ..WorkspaceMemory::default()
                },
                WorkspaceMemory {
                    id: 1,
                    workspace_root: "/tmp/alpha".to_owned(),
                    title: "".to_owned(),
                    content: format!("  {}\n第二行  ", "长".repeat(MAX_MEMORY_CONTENT_CHARS + 20)),
                    enabled: true,
                    created_at: 10,
                    updated_at: 10,
                },
                WorkspaceMemory {
                    id: 1,
                    workspace_root: "/tmp/alpha".to_owned(),
                    title: "重复 id".to_owned(),
                    content: "保留".to_owned(),
                    created_at: 20,
                    updated_at: 20,
                    ..WorkspaceMemory::default()
                },
            ],
        };
        let directory = temporary_directory("normalize");
        let path = directory.join("workspace-memory.json");
        fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        let store = WorkspaceMemoryStore::load(path);
        assert_eq!(store.len(), 2);
        let ids = store.items.iter().map(|item| item.id).collect::<Vec<_>>();
        assert_ne!(ids[0], ids[1]);
        let long_entry = store
            .items
            .iter()
            .find(|item| item.content.starts_with('长'))
            .unwrap();
        assert_eq!(long_entry.content.chars().count(), MAX_MEMORY_CONTENT_CHARS);
        assert!(long_entry.title.starts_with('长'));
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn save_and_load_round_trip_and_fallbacks() {
        let directory = temporary_directory("roundtrip");
        let path = directory.join("workspace-memory.json");
        let mut store = WorkspaceMemoryStore::load(path.clone());
        store
            .add("/tmp/alpha", "约定", "使用 pnpm，禁止 npm install")
            .unwrap();
        let id = store
            .add("/tmp/beta", "命令", "cargo test --workspace")
            .unwrap();
        store.set_enabled(id, false);
        store.save().unwrap();
        let reloaded = WorkspaceMemoryStore::load(path.clone());
        assert_eq!(reloaded.len(), 2);
        assert_eq!(reloaded.count_for("/tmp/alpha"), 1);
        assert_eq!(reloaded.enabled_count_for("/tmp/beta"), 0);
        assert_eq!(reloaded.get(id).unwrap().content, "cargo test --workspace");
        fs::write(&path, "{not json").unwrap();
        assert_eq!(WorkspaceMemoryStore::load(path.clone()).len(), 0);
        fs::write(&path, "{\"version\":999,\"next_id\":1,\"items\":[]}").unwrap();
        assert_eq!(WorkspaceMemoryStore::load(path.clone()).len(), 0);
        let missing = directory.join("missing").join("workspace-memory.json");
        let empty = WorkspaceMemoryStore::load(missing);
        assert_eq!(empty.len(), 0);
        let _ = fs::remove_dir_all(&directory);
    }
}
