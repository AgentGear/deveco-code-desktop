use std::collections::VecDeque;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rune::{Key, KeyEvent, TextEdit, Tx};
use serde::{Deserialize, Serialize};

use super::{AgentItem, App};

const PROMPT_HISTORY_VERSION: u32 = 1;
const MAX_AI_PROMPT_HISTORY: usize = 200;
const MAX_AI_PROMPT_HISTORY_BYTES: usize = 2 * 1024 * 1024;
const MAX_AI_PROMPT_HISTORY_ENTRY_BYTES: usize = 1024 * 1024;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct PromptHistoryFile {
    version: u32,
    entries: Vec<String>,
}

impl Default for PromptHistoryFile {
    fn default() -> Self {
        Self {
            version: PROMPT_HISTORY_VERSION,
            entries: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct PromptHistoryStore {
    entries: Vec<String>,
}

impl PromptHistoryStore {
    pub(super) fn entries(&self) -> &[String] {
        &self.entries
    }

    pub(super) fn from_entries(entries: impl IntoIterator<Item = String>) -> Self {
        let mut normalized = Vec::new();
        let mut used = 0usize;
        for raw in entries {
            let Some(prompt) = normalize_prompt(&raw) else {
                continue;
            };
            if normalized.last() == Some(&prompt) {
                continue;
            }
            let size = prompt.len();
            if normalized.len() >= MAX_AI_PROMPT_HISTORY
                || (!normalized.is_empty()
                    && used.saturating_add(size) > MAX_AI_PROMPT_HISTORY_BYTES)
            {
                break;
            }
            used = used.saturating_add(size);
            normalized.push(prompt);
        }
        Self {
            entries: normalized,
        }
    }

    pub(super) fn normalized(self) -> Self {
        Self::from_entries(self.entries)
    }

    pub(super) fn record(&mut self, prompt: &str) -> bool {
        let Some(prompt) = normalize_prompt(prompt) else {
            return false;
        };
        if self.entries.first() == Some(&prompt) {
            return false;
        }
        self.entries.insert(0, prompt);
        *self = std::mem::take(self).normalized();
        true
    }

    pub(super) fn remove(&mut self, prompt: &str) -> bool {
        let Some(prompt) = normalize_prompt(prompt) else {
            return false;
        };
        let before = self.entries.len();
        self.entries.retain(|entry| entry != &prompt);
        self.entries.len() != before
    }
}

fn normalize_prompt(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut end = trimmed.len().min(MAX_AI_PROMPT_HISTORY_ENTRY_BYTES);
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Some(trimmed[..end].to_owned())
}

fn contains_casefold(haystack: &str, needle: &[char]) -> bool {
    if needle.is_empty() {
        return true;
    }
    let mut window = VecDeque::with_capacity(needle.len());
    for character in haystack.chars().flat_map(char::to_lowercase) {
        if window.len() == needle.len() {
            window.pop_front();
        }
        window.push_back(character);
        if window.len() == needle.len() && window.iter().eq(needle.iter()) {
            return true;
        }
    }
    false
}

pub(super) fn default_prompt_history_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_PROMPT_HISTORY_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_PROMPT_HISTORY_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    Ok(deveco_core::user_session_path()?.with_file_name("prompt-history.json"))
}

pub(super) fn load_prompt_history(path: &Path) -> Result<Option<PromptHistoryStore>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取提示词历史 {}: {error}", path.display()))?;
    let file = serde_json::from_str::<PromptHistoryFile>(&text)
        .map_err(|error| format!("无法解析提示词历史 {}: {error}", path.display()))?;
    if file.version != PROMPT_HISTORY_VERSION {
        return Ok(None);
    }
    Ok(Some(PromptHistoryStore::from_entries(file.entries)))
}

pub(super) fn save_prompt_history(path: &Path, store: &PromptHistoryStore) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("提示词历史路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建提示词历史目录 {}: {error}", parent.display()))?;
    let file = PromptHistoryFile {
        version: PROMPT_HISTORY_VERSION,
        entries: store.entries.clone(),
    };
    let mut encoded = serde_json::to_string_pretty(&file)
        .map_err(|error| format!("无法序列化提示词历史: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".prompt-history-{}-{nonce}-{sequence}.tmp",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(|error| {
        format!(
            "无法创建临时提示词历史文件 {}: {error}",
            temporary.display()
        )
    })?;
    if let Err(error) = file
        .write_all(encoded.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时提示词历史文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(file);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换提示词历史 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法保存提示词历史 {}: {error}", path.display())
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AiPromptHistoryState {
    entries: Vec<String>,
    index: Option<usize>,
    saved_draft: String,
    shown_text: String,
    search_open: bool,
    search_results: Vec<usize>,
    search_selected: usize,
    search_saved_draft: String,
}

impl AiPromptHistoryState {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn is_browsing(&self) -> bool {
        self.index.is_some()
    }

    pub(super) fn is_search_open(&self) -> bool {
        self.search_open
    }

    pub(super) fn search_result_count(&self) -> usize {
        self.search_results.len()
    }

    pub(super) fn search_selected(&self) -> usize {
        self.search_selected
    }

    pub(super) fn search_result_text(&self, position: usize) -> Option<&str> {
        let entry = *self.search_results.get(position)?;
        self.entries.get(entry).map(String::as_str)
    }

    pub(super) fn position(&self, current_text: &str) -> Option<(usize, usize)> {
        if self.shown_text != current_text {
            return None;
        }
        let index = self.index?;
        Some((index + 1, self.entries.len()))
    }

    pub(super) fn reconcile_text(&mut self, current_text: &str) -> bool {
        if (self.index.is_some() || self.search_open) && self.shown_text != current_text {
            self.reset();
            true
        } else {
            false
        }
    }

    pub(super) fn begin(&mut self, entries: Vec<String>, draft: String) -> Option<String> {
        let entries = PromptHistoryStore::from_entries(entries).entries;
        if entries.is_empty() {
            self.reset();
            return None;
        }
        self.entries = entries;
        self.saved_draft = draft;
        self.index = Some(0);
        let shown_text = self.entries.first()?.clone();
        self.shown_text = shown_text.clone();
        Some(shown_text)
    }

    pub(super) fn older(&mut self) -> Option<String> {
        let index = self.index?;
        let next = index + 1;
        let shown_text = self.entries.get(next)?.clone();
        self.index = Some(next);
        self.shown_text = shown_text.clone();
        Some(shown_text)
    }

    pub(super) fn newer(&mut self) -> Option<String> {
        let index = self.index?;
        if index > 0 {
            let next = index - 1;
            let shown_text = self.entries.get(next)?.clone();
            self.index = Some(next);
            self.shown_text = shown_text.clone();
            return Some(shown_text);
        }
        let draft = std::mem::take(&mut self.saved_draft);
        self.reset();
        Some(draft)
    }

    pub(super) fn cancel(&mut self) -> Option<String> {
        self.index?;
        let draft = std::mem::take(&mut self.saved_draft);
        self.reset();
        Some(draft)
    }

    pub(super) fn open_search(&mut self, entries: &[String], saved_draft: String) -> bool {
        self.reset();
        let entries = PromptHistoryStore::from_entries(entries.iter().cloned()).entries;
        if entries.is_empty() {
            return false;
        }
        self.entries = entries;
        self.search_open = true;
        self.search_results = (0..self.entries.len()).collect();
        self.search_saved_draft = saved_draft;
        let shown_text = self.entries.first().cloned().unwrap_or_default();
        self.shown_text = shown_text;
        true
    }

    pub(super) fn refresh_search(&mut self, query: &str) -> Option<String> {
        if !self.search_open {
            return None;
        }
        let query = query.trim().to_lowercase().chars().collect::<Vec<_>>();
        self.search_results = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| contains_casefold(entry, &query).then_some(index))
            .collect();
        self.search_selected = 0;
        let preview = self
            .selected_search_text()
            .map_or_else(|| self.search_saved_draft.clone(), str::to_owned);
        self.shown_text = preview.clone();
        Some(preview)
    }

    pub(super) fn move_search(&mut self, delta: isize) -> Option<String> {
        if !self.search_open {
            return None;
        }
        if self.search_results.is_empty() {
            self.shown_text = self.search_saved_draft.clone();
            return Some(self.shown_text.clone());
        }
        let last = self.search_results.len() - 1;
        self.search_selected =
            (self.search_selected.min(last) as isize + delta).clamp(0, last as isize) as usize;
        let preview = self
            .selected_search_text()
            .map(str::to_owned)
            .unwrap_or_else(|| self.search_saved_draft.clone());
        self.shown_text = preview.clone();
        Some(preview)
    }

    pub(super) fn select_search(&mut self, position: usize) -> Option<String> {
        if !self.search_open || position >= self.search_results.len() {
            return None;
        }
        self.search_selected = position;
        let preview = self.selected_search_text()?.to_owned();
        self.shown_text = preview.clone();
        Some(preview)
    }

    pub(super) fn take_search_selection(&mut self) -> Option<String> {
        if !self.search_open {
            return None;
        }
        let selected = self.selected_search_text().map(str::to_owned);
        let draft = (!self.search_results.is_empty()).then(|| self.search_saved_draft.clone());
        self.reset();
        selected.or(draft)
    }

    pub(super) fn cancel_search(&mut self) -> Option<String> {
        if !self.search_open {
            return None;
        }
        let draft = std::mem::take(&mut self.search_saved_draft);
        self.reset();
        Some(draft)
    }

    fn selected_search_text(&self) -> Option<&str> {
        let entry = *self.search_results.get(self.search_selected)?;
        self.entries.get(entry).map(String::as_str)
    }
}

pub(super) fn prompt_history_entries(items: &[AgentItem]) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            AgentItem::User { text, .. } if !text.trim().is_empty() => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn collapsed_caret(edit: &TextEdit) -> bool {
    edit.anchor == edit.focus && edit.focus <= edit.text.len()
}

impl App {
    fn combined_ai_prompt_history_entries(&self) -> Vec<String> {
        let mut entries = self.prompt_history_store.entries().to_vec();
        for prompt in prompt_history_entries(&self.agent_items).into_iter().rev() {
            if !entries.iter().any(|entry| entry == &prompt) {
                entries.push(prompt);
            }
        }
        PromptHistoryStore::from_entries(entries).entries
    }

    pub(super) fn reset_ai_prompt_history(&mut self) {
        self.ai_prompt_history.reset();
        self.ai_prompt_history_search.replace_text("");
    }

    pub(super) fn record_ai_prompt_history(&mut self, prompt: &str) {
        if !self.prompt_history_store.record(prompt) {
            return;
        }
        self.persist_ai_prompt_history();
    }

    pub(super) fn remove_ai_prompt_history_entry(&mut self, prompt: &str) {
        if self.prompt_history_store.remove(prompt) {
            self.persist_ai_prompt_history();
        }
    }

    fn persist_ai_prompt_history(&mut self) {
        let Some(path) = self.prompt_history_path.clone() else {
            return;
        };
        if let Err(error) = save_prompt_history(&path, &self.prompt_history_store) {
            self.notice = Some(format!("无法保存提示词历史：{error}"));
        }
    }

    pub(super) fn reconcile_ai_prompt_history(&mut self) -> bool {
        self.ai_prompt_history
            .reconcile_text(&self.agent_prompt.text)
    }

    fn open_ai_prompt_history_search(&mut self, tx: &mut Tx) -> bool {
        if self.ai_context_menu_open
            || self.ai_permission_popover_open
            || self.ai_workspace_switcher_open
            || self.ai_model_variant_popover_open
            || self.ai_commands.is_open()
            || self.ai_command_menu.is_open()
            || self.ai_mentions.is_open()
            || !self.agent_prompt.text.is_empty()
        {
            return false;
        }
        let entries = self.combined_ai_prompt_history_entries();
        if !self
            .ai_prompt_history
            .open_search(&entries, self.agent_prompt.text.clone())
        {
            return false;
        }
        self.ai_prompt_history_search.replace_text("");
        if let Some(preview) = self.ai_prompt_history.refresh_search("") {
            self.agent_prompt.replace_text(preview);
        }
        tx.focus("ai-prompt-history-search", true);
        tx.animated();
        true
    }

    pub(super) fn refresh_ai_prompt_history_search(&mut self) {
        let query = self.ai_prompt_history_search.text.clone();
        if let Some(preview) = self.ai_prompt_history.refresh_search(&query) {
            self.agent_prompt.replace_text(preview);
        }
    }

    fn move_ai_prompt_history_search(&mut self, delta: isize, tx: &mut Tx) {
        if let Some(preview) = self.ai_prompt_history.move_search(delta) {
            self.agent_prompt.replace_text(preview);
            let selected = self.ai_prompt_history.search_selected();
            tx.scroll_into_view_in(
                "ai-prompt-history-scroll",
                format!("ai-prompt-history-row-{selected}"),
            );
            tx.animated();
        }
    }

    pub(super) fn apply_ai_prompt_history_search(
        &mut self,
        position: Option<usize>,
        tx: &mut Tx,
    ) -> bool {
        if let Some(position) = position
            && self.ai_prompt_history.select_search(position).is_none()
        {
            return false;
        }
        let Some(prompt) = self.ai_prompt_history.take_search_selection() else {
            return false;
        };
        let count = prompt.chars().count();
        self.agent_prompt.replace_text(prompt);
        self.ai_prompt_history_search.replace_text("");
        self.notice = Some(format!("已填入历史提示词（{count} 字）"));
        tx.focus("ai-prompt", true);
        tx.animated();
        true
    }

    pub(super) fn cancel_ai_prompt_history_search(&mut self, tx: &mut Tx) -> bool {
        let Some(draft) = self.ai_prompt_history.cancel_search() else {
            return false;
        };
        self.agent_prompt.replace_text(draft);
        self.ai_prompt_history_search.replace_text("");
        tx.focus("ai-prompt", true);
        tx.animated();
        true
    }

    pub(super) fn dismiss_ai_prompt_history_search(&mut self) -> bool {
        let Some(draft) = self.ai_prompt_history.cancel_search() else {
            return false;
        };
        self.agent_prompt.replace_text(draft);
        self.ai_prompt_history_search.replace_text("");
        true
    }

    pub(super) fn handle_ai_prompt_history_search_key(
        &mut self,
        event: &KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        if !self.ai_prompt_history.is_search_open() {
            return false;
        }
        let plain = !event.mods.cmd && !event.mods.ctrl && !event.mods.alt && !event.mods.shift;
        match event.key {
            Key::Escape => self.cancel_ai_prompt_history_search(tx),
            Key::Up if plain && self.ai_prompt_history.search_result_count() > 0 => {
                self.move_ai_prompt_history_search(-1, tx);
                true
            }
            Key::Down if plain && self.ai_prompt_history.search_result_count() > 0 => {
                self.move_ai_prompt_history_search(1, tx);
                true
            }
            Key::Enter | Key::Tab if plain => self.apply_ai_prompt_history_search(None, tx),
            Key::Backspace if plain && self.ai_prompt_history_search.text.is_empty() => {
                self.cancel_ai_prompt_history_search(tx)
            }
            _ => false,
        }
    }

    pub(super) fn handle_ai_prompt_history_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        self.reconcile_ai_prompt_history();
        if event.mods.shift
            && !event.mods.cmd
            && !event.mods.ctrl
            && !event.mods.alt
            && matches!(event.key, Key::Up)
        {
            return self.open_ai_prompt_history_search(tx);
        }
        if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift {
            return false;
        }
        let empty_caret = collapsed_caret(&self.agent_prompt)
            && self.agent_prompt.focus == 0
            && self.agent_prompt.text.is_empty();
        match event.key {
            Key::Escape if self.ai_prompt_history.is_browsing() => {
                if let Some(draft) = self.ai_prompt_history.cancel() {
                    self.agent_prompt.replace_text(draft);
                }
                self.ai_commands.close();
                self.ai_mentions.close();
                true
            }
            Key::Up if empty_caret || self.ai_prompt_history.is_browsing() => {
                if !self.ai_prompt_history.is_browsing() {
                    let entries = self.combined_ai_prompt_history_entries();
                    let draft = self.agent_prompt.text.clone();
                    let Some(prompt) = self.ai_prompt_history.begin(entries, draft) else {
                        return false;
                    };
                    self.agent_prompt.replace_text(prompt);
                } else if let Some(prompt) = self.ai_prompt_history.older() {
                    self.agent_prompt.replace_text(prompt);
                }
                self.ai_commands.close();
                self.ai_mentions.close();
                true
            }
            Key::Down if self.ai_prompt_history.is_browsing() => {
                if let Some(prompt) = self.ai_prompt_history.newer() {
                    self.agent_prompt.replace_text(prompt);
                }
                self.ai_commands.close();
                self.ai_mentions.close();
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_path(name: &str) -> PathBuf {
        env::temp_dir().join(format!(
            "deveco-prompt-history-{name}-{}-{}.json",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        ))
    }

    fn user(text: &str) -> AgentItem {
        AgentItem::User {
            text: text.to_owned(),
            context: Vec::new(),
            message_id: None,
            images: Vec::new(),
        }
    }

    #[test]
    fn extracts_sent_prompts_and_ignores_other_items() {
        let items = vec![
            user("第一问"),
            AgentItem::Assistant {
                text: "回答".to_owned(),
                streaming: false,
            },
            user("   "),
            user("第二问\n补充上下文"),
        ];
        assert_eq!(
            prompt_history_entries(&items),
            vec!["第一问".to_owned(), "第二问\n补充上下文".to_owned()]
        );
    }

    #[test]
    fn browsing_walks_newest_to_oldest_prompts_then_restores_the_draft() {
        let mut history = AiPromptHistoryState::default();
        assert_eq!(
            history.begin(vec!["二".to_owned(), "一".to_owned()], "草稿".to_owned()),
            Some("二".to_owned())
        );
        assert_eq!(history.position("二"), Some((1, 2)));
        assert_eq!(history.older(), Some("一".to_owned()));
        assert_eq!(history.position("一"), Some((2, 2)));
        assert_eq!(history.older(), None);
        assert_eq!(history.newer(), Some("二".to_owned()));
        assert_eq!(history.newer(), Some("草稿".to_owned()));
        assert!(!history.is_browsing());
        assert_eq!(history.position("草稿"), None);
    }

    #[test]
    fn cancel_leaves_history_and_returns_the_saved_draft() {
        let mut history = AiPromptHistoryState::default();
        history.begin(vec!["旧提示".to_owned()], "未发送草稿".to_owned());
        assert_eq!(history.cancel(), Some("未发送草稿".to_owned()));
        assert!(!history.is_browsing());
        assert_eq!(history.older(), None);
    }

    #[test]
    fn keeps_only_the_latest_bounded_history_entries() {
        let entries = (0..MAX_AI_PROMPT_HISTORY + 5)
            .rev()
            .map(|index| format!("prompt-{index}"))
            .collect::<Vec<_>>();
        let mut history = AiPromptHistoryState::default();
        assert_eq!(
            history.begin(entries, String::new()),
            Some(format!("prompt-{}", MAX_AI_PROMPT_HISTORY + 4))
        );
        let mut oldest = None;
        while let Some(prompt) = history.older() {
            oldest = Some(prompt);
        }
        assert_eq!(oldest, Some("prompt-5".to_owned()));
        assert_eq!(
            history.position("prompt-5"),
            Some((MAX_AI_PROMPT_HISTORY, MAX_AI_PROMPT_HISTORY))
        );
    }

    #[test]
    fn empty_history_is_not_browsable() {
        let mut history = AiPromptHistoryState::default();
        assert_eq!(history.begin(Vec::new(), "draft".to_owned()), None);
        assert!(!history.is_browsing());
        assert_eq!(history.cancel(), None);
    }

    #[test]
    fn remembers_the_original_draft_even_when_navigation_starts_from_it() {
        let mut history = AiPromptHistoryState::default();
        history.begin(vec!["最新".to_owned()], "当前草稿".to_owned());
        assert_eq!(history.position("最新"), Some((1, 1)));
        assert_eq!(history.newer(), Some("当前草稿".to_owned()));
        assert_eq!(history.newer(), None);
    }

    #[test]
    fn cursor_movement_keeps_history_but_changed_text_resets_it() {
        let mut history = AiPromptHistoryState::default();
        history.begin(vec!["多行\n历史".to_owned()], String::new());
        assert!(!history.reconcile_text("多行\n历史"));
        assert_eq!(history.position("多行\n历史"), Some((1, 1)));

        assert!(history.reconcile_text("多行\n历史，已编辑"));
        assert!(!history.is_browsing());
        assert_eq!(history.position("多行\n历史，已编辑"), None);
    }

    #[test]
    fn search_filters_without_wrapping_and_restores_or_applies_the_preview() {
        let entries = vec![
            "修复 Rust 编译错误".to_owned(),
            "解释 TypeScript 代码".to_owned(),
            "补充 RUST 测试".to_owned(),
        ];
        let mut history = AiPromptHistoryState::default();
        assert!(history.open_search(&entries, "草稿".to_owned()));
        assert_eq!(
            history.refresh_search("rust"),
            Some("修复 Rust 编译错误".to_owned())
        );
        assert_eq!(history.search_result_count(), 2);
        assert_eq!(history.move_search(1), Some("补充 RUST 测试".to_owned()));
        assert_eq!(history.move_search(1), Some("补充 RUST 测试".to_owned()));
        assert_eq!(
            history.move_search(-1),
            Some("修复 Rust 编译错误".to_owned())
        );
        assert_eq!(history.cancel_search(), Some("草稿".to_owned()));
        assert!(!history.is_search_open());

        history.open_search(&entries, String::new());
        history.refresh_search("Rust");
        history.move_search(1);
        assert_eq!(
            history.take_search_selection(),
            Some("补充 RUST 测试".to_owned())
        );
        assert!(!history.is_search_open());
    }

    #[test]
    fn store_deduplicates_only_the_newest_head_and_caps_entries_by_bytes() {
        let mut store = PromptHistoryStore::default();
        assert!(store.record("一"));
        assert!(store.record("二"));
        assert!(store.record("一"));
        assert!(!store.record("一"));
        assert_eq!(store.entries(), &["一", "二", "一"]);
        assert!(store.remove("一"));
        assert_eq!(store.entries(), &["二"]);

        let oversized = "界".repeat(MAX_AI_PROMPT_HISTORY_ENTRY_BYTES);
        assert!(store.record(&oversized));
        assert_eq!(
            store.entries()[0].len(),
            MAX_AI_PROMPT_HISTORY_ENTRY_BYTES - 1
        );
        assert!(store.entries()[0].is_char_boundary(store.entries()[0].len()));

        let mut bounded = PromptHistoryStore::default();
        for index in 0..MAX_AI_PROMPT_HISTORY + 4 {
            bounded.record(&format!("prompt-{index}"));
        }
        assert_eq!(bounded.entries().len(), MAX_AI_PROMPT_HISTORY);
        assert_eq!(
            bounded.entries().first().map(String::as_str),
            Some(format!("prompt-{}", MAX_AI_PROMPT_HISTORY + 3).as_str())
        );
    }

    #[test]
    fn history_round_trips_and_rejects_corrupt_or_unknown_versions() {
        let path = temporary_path("roundtrip");
        let mut store = PromptHistoryStore::default();
        store.record("第一问");
        store.record("第二问\n补充上下文");
        save_prompt_history(&path, &store).unwrap();
        assert_eq!(load_prompt_history(&path).unwrap(), Some(store));

        fs::write(&path, "{not valid json").unwrap();
        assert!(load_prompt_history(&path).is_err());
        fs::write(
            &path,
            format!(
                "{{\"version\": {}, \"entries\": [\"ignored\"]}}",
                PROMPT_HISTORY_VERSION + 1
            ),
        )
        .unwrap();
        assert_eq!(load_prompt_history(&path).unwrap(), None);
        let _ = fs::remove_file(path);
    }
}
