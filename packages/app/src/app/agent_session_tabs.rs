use std::collections::HashSet;

use rune::{PointerPress, PopupItem, PopupMenu, Tx};
use serde::{Deserialize, Serialize};

use super::{App, WorkspaceMode};

const MAX_OPEN_SESSION_TABS: usize = 12;
pub(super) const AGENT_SESSION_TAB_PREVIEW_DELAY_SECONDS: f64 = 0.75;
pub(super) const AGENT_SESSION_TAB_PREVIEW_REHOVER_SECONDS: f64 = 0.5;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct AgentSessionTabHover {
    pub(super) id: String,
    pub(super) due_at: f64,
    pub(super) shown: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionTabOpenMode {
    Preview,
    Permanent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SessionTabRestore {
    pub(super) index: usize,
    pub(super) preview: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionTabState {
    pub initialized: bool,
    pub tabs: Vec<String>,
    pub active: Option<String>,
    pub preview: Option<String>,
    pub tabbar_open: bool,
}

impl SessionTabState {
    pub fn normalize(&mut self, valid_ids: &HashSet<String>) {
        let mut seen = HashSet::new();
        let mut tabs = Vec::new();
        for id in self.tabs.drain(..) {
            if valid_ids.contains(&id) && seen.insert(id.clone()) {
                tabs.push(id);
            }
        }
        while tabs.len() > MAX_OPEN_SESSION_TABS {
            let protected_active = self.active.as_deref();
            let protected_preview = self.preview.as_deref();
            let Some(index) = tabs.iter().position(|id| {
                Some(id.as_str()) != protected_active && Some(id.as_str()) != protected_preview
            }) else {
                break;
            };
            tabs.remove(index);
        }
        self.tabs = tabs;
        self.active = self
            .active
            .take()
            .filter(|id| self.tabs.iter().any(|tab| tab == id));
        self.preview = self
            .preview
            .take()
            .filter(|id| self.tabs.iter().any(|tab| tab == id));
        if self.tabs.is_empty() {
            self.tabbar_open = false;
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.tabs.iter().any(|tab| tab == id)
    }

    pub fn is_preview(&self, id: &str) -> bool {
        self.preview.as_deref() == Some(id)
    }

    pub fn shows_tabbar(&self) -> bool {
        !self.tabs.is_empty() && (self.tabs.len() > 1 || self.tabbar_open)
    }

    pub fn new_conversation_mode(&self) -> SessionTabOpenMode {
        if self.shows_tabbar() {
            SessionTabOpenMode::Permanent
        } else {
            SessionTabOpenMode::Preview
        }
    }

    pub fn restore_snapshot(&self, id: &str) -> Option<SessionTabRestore> {
        let index = self.tabs.iter().position(|tab| tab == id)?;
        Some(SessionTabRestore {
            index,
            preview: self.preview.as_deref() == Some(id),
        })
    }

    pub fn open(&mut self, id: &str, mode: SessionTabOpenMode) -> bool {
        if id.trim().is_empty() {
            return false;
        }
        let before = self.clone();
        self.initialized = true;
        let existing = self.tabs.iter().position(|tab| tab == id);
        let preview = self
            .preview
            .clone()
            .filter(|preview| self.tabs.iter().any(|tab| tab == preview));
        let preview_index = preview
            .as_ref()
            .and_then(|preview| self.tabs.iter().position(|tab| tab == preview));

        match mode {
            SessionTabOpenMode::Preview => {
                if !self.tabbar_open && self.tabs.len() == 1 {
                    self.tabs[0] = id.to_owned();
                    self.preview = Some(id.to_owned());
                    self.active = Some(id.to_owned());
                    self.trim_to_capacity();
                    return *self != before;
                }
                if existing.is_some() {
                    if preview.as_deref().is_some_and(|preview| preview != id) {
                        if let Some(preview_index) = preview_index {
                            self.tabs.remove(preview_index);
                        }
                        self.preview = None;
                    } else if preview.as_deref() == Some(id) {
                        self.preview = Some(id.to_owned());
                    } else {
                        self.preview = None;
                    }
                } else if let Some(preview_index) = preview_index {
                    self.tabs[preview_index] = id.to_owned();
                    self.preview = Some(id.to_owned());
                } else {
                    self.tabs.push(id.to_owned());
                    self.preview = Some(id.to_owned());
                }
            }
            SessionTabOpenMode::Permanent => {
                self.tabbar_open = true;
                if existing.is_none() {
                    if let Some(preview_index) = preview_index {
                        self.tabs[preview_index] = id.to_owned();
                    } else {
                        self.tabs.push(id.to_owned());
                    }
                } else if let Some(preview_index) = preview_index
                    && preview.as_deref() != Some(id)
                {
                    self.tabs.remove(preview_index);
                }
                self.preview = None;
            }
        }
        self.active = Some(id.to_owned());
        self.trim_to_capacity();
        *self != before
    }

    pub fn select_existing(&mut self, id: &str) -> bool {
        if !self.contains(id) {
            return false;
        }
        let changed = self.active.as_deref() != Some(id);
        self.active = Some(id.to_owned());
        changed
    }

    pub fn neighbor(&self, id: &str) -> Option<String> {
        let index = self.tabs.iter().position(|tab| tab == id)?;
        index
            .checked_sub(1)
            .and_then(|index| self.tabs.get(index))
            .or_else(|| self.tabs.get(index + 1))
            .cloned()
    }

    pub fn close(&mut self, id: &str) -> Option<String> {
        let index = self.tabs.iter().position(|tab| tab == id)?;
        let next = self.neighbor(id);
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.tabbar_open = false;
        }
        if self.preview.as_deref() == Some(id) {
            self.preview = None;
        }
        if self.active.as_deref() != Some(id) {
            return None;
        }
        self.active = next.clone();
        next
    }

    pub fn close_others(&mut self, keep: &str) -> bool {
        if !self.contains(keep) {
            return false;
        }
        let changed = self.tabs.len() > 1;
        self.tabs.retain(|tab| tab == keep);
        if self.preview.as_deref() != Some(keep) {
            self.preview = None;
        }
        self.active = Some(keep.to_owned());
        changed
    }

    pub fn close_right(&mut self, id: &str) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| tab == id) else {
            return false;
        };
        if index + 1 >= self.tabs.len() {
            return false;
        }
        let removed = self.tabs.split_off(index + 1);
        if self
            .preview
            .as_ref()
            .is_some_and(|preview| removed.contains(preview))
        {
            self.preview = None;
        }
        if self
            .active
            .as_ref()
            .is_some_and(|active| removed.contains(active))
        {
            self.active = Some(id.to_owned());
        }
        true
    }

    pub fn restore_slot(&mut self, id: &str, restore: SessionTabRestore) -> bool {
        if id.trim().is_empty() || self.contains(id) {
            return false;
        }
        self.initialized = true;
        let index = restore.index.min(self.tabs.len());
        self.tabs.insert(index, id.to_owned());
        if restore.preview {
            self.preview = Some(id.to_owned());
        }
        while self.tabs.len() > MAX_OPEN_SESSION_TABS {
            let Some(index) = self.tabs.iter().position(|tab| {
                tab.as_str() != id
                    && self.active.as_deref() != Some(tab.as_str())
                    && self.preview.as_deref() != Some(tab.as_str())
            }) else {
                break;
            };
            self.tabs.remove(index);
        }
        true
    }

    pub fn clear_active(&mut self) -> bool {
        let changed = self.active.is_some();
        self.active = None;
        changed
    }

    pub fn reorder(&mut self, id: &str, from: usize, to: usize) -> bool {
        if from >= self.tabs.len()
            || to >= self.tabs.len()
            || from == to
            || self.tabs.get(from).map(String::as_str) != Some(id)
        {
            return false;
        }
        let id = self.tabs.remove(from);
        self.tabs.insert(to.min(self.tabs.len()), id);
        true
    }

    fn trim_to_capacity(&mut self) {
        while self.tabs.len() > MAX_OPEN_SESSION_TABS {
            let Some(index) = self.tabs.iter().position(|id| {
                self.active.as_deref() != Some(id.as_str())
                    && self.preview.as_deref() != Some(id.as_str())
            }) else {
                break;
            };
            self.tabs.remove(index);
        }
    }
}

impl App {
    pub(super) fn open_agent_session_in_tab(&mut self, id: String, tx: &mut Tx) {
        self.select_conversation_with_tab_mode(id, Some(SessionTabOpenMode::Permanent), tx);
    }

    pub(super) fn activate_agent_session_tab(&mut self, id: String, tx: &mut Tx) {
        self.dismiss_agent_session_tab_preview();
        if !self.agent_sessions.session_tabs.contains(&id) {
            return;
        }
        self.agent_sessions.session_tabs.select_existing(&id);
        self.select_conversation_with_tab_mode(id, None, tx);
    }

    pub(super) fn pin_agent_session_tab(&mut self, id: String, tx: &mut Tx) {
        self.dismiss_agent_session_tab_preview();
        if !self.agent_sessions.session_tabs.contains(&id) {
            return;
        }
        self.agent_sessions
            .session_tabs
            .open(&id, SessionTabOpenMode::Permanent);
        self.persist_agent_sessions();
        self.notice = Some("已固定会话标签".to_owned());
        self.select_conversation_with_tab_mode(id, None, tx);
    }

    fn session_tab_switch_needs_save_guard(&self, id: &str) -> bool {
        self.has_dirty_documents()
            && self.agent_sessions.find(id).is_some_and(|conversation| {
                conversation.workspace_root != self.workspace_root_string()
            })
    }

    pub(super) fn close_other_agent_session_tabs(&mut self, keep: String, tx: &mut Tx) -> bool {
        self.dismiss_agent_session_tab_preview();
        if !self.agent_sessions.session_tabs.contains(&keep) {
            return false;
        }
        if !self
            .agent_sessions
            .session_tabs
            .tabs
            .iter()
            .any(|tab| tab != &keep)
        {
            return false;
        }
        let activates_keep = self.active_conversation.as_deref() != Some(keep.as_str());
        if activates_keep && self.session_tab_switch_needs_save_guard(&keep) {
            self.notice =
                Some("请先保存或关闭所有未保存文件，再切换到该会话所在的工作区".to_owned());
            return false;
        }
        self.agent_sessions.session_tabs.close_others(&keep);
        if activates_keep {
            self.select_conversation_with_tab_mode(keep, None, tx);
        } else {
            self.persist_agent_sessions();
        }
        true
    }

    pub(super) fn close_agent_session_tabs_to_right(&mut self, id: String, tx: &mut Tx) -> bool {
        self.dismiss_agent_session_tab_preview();
        let tabs = &self.agent_sessions.session_tabs.tabs;
        let Some(index) = tabs.iter().position(|tab| tab == &id) else {
            return false;
        };
        let removed = &tabs[index + 1..];
        if removed.is_empty() {
            return false;
        }
        let active_removed = self
            .active_conversation
            .as_deref()
            .is_some_and(|active| removed.iter().any(|tab| tab == active));
        if active_removed && self.session_tab_switch_needs_save_guard(&id) {
            self.notice =
                Some("请先保存或关闭所有未保存文件，再切换到该会话所在的工作区".to_owned());
            return false;
        }
        if !self.agent_sessions.session_tabs.close_right(&id) {
            return false;
        }
        if active_removed {
            self.select_conversation_with_tab_mode(id, None, tx);
        } else {
            self.persist_agent_sessions();
        }
        true
    }

    pub(super) fn close_agent_session_tab(&mut self, id: String, tx: &mut Tx) -> bool {
        self.dismiss_agent_session_tab_preview();
        let active = self.active_conversation.as_deref() == Some(id.as_str());
        if active && self.has_dirty_documents() {
            let current_root = self.workspace_root_string();
            let switches_workspace = self
                .agent_sessions
                .session_tabs
                .neighbor(&id)
                .and_then(|neighbor| self.agent_sessions.find(&neighbor))
                .is_some_and(|neighbor| neighbor.workspace_root != current_root);
            if switches_workspace {
                self.notice =
                    Some("请先保存或关闭所有未保存文件，再关闭标签并切换到其他工作区".to_owned());
                return false;
            }
        }
        let Some(next) = self.agent_sessions.session_tabs.close(&id) else {
            if self.agent_sessions.session_tabs.contains(&id) {
                return false;
            }
            if active {
                self.reset_after_closing_last_session_tab(tx);
            } else {
                self.persist_agent_sessions();
            }
            return true;
        };
        if !active {
            self.persist_agent_sessions();
            return true;
        }
        self.select_conversation_with_tab_mode(next, None, tx);
        true
    }

    pub(super) fn close_active_agent_session_tab(&mut self, tx: &mut Tx) -> bool {
        let Some(id) = self.active_conversation.clone() else {
            return false;
        };
        if !self.agent_sessions.session_tabs.contains(&id) {
            return false;
        }
        self.close_agent_session_tab(id, tx)
    }

    pub(super) fn cycle_agent_session_tab(&mut self, forward: bool, tx: &mut Tx) -> bool {
        let tabs = &self.agent_sessions.session_tabs;
        let count = tabs.tabs.len();
        if count <= 1 {
            self.notice = Some(if count == 0 {
                "没有打开的会话标签".to_owned()
            } else {
                "当前只有一个会话标签".to_owned()
            });
            return true;
        }
        let current = self
            .active_conversation
            .as_deref()
            .and_then(|active| tabs.tabs.iter().position(|tab| tab == active));
        let next_index = match current {
            Some(index) if forward => (index + 1) % count,
            Some(index) => (index + count - 1) % count,
            None if forward => 0,
            None => count - 1,
        };
        let next = tabs.tabs[next_index].clone();
        self.agent_sessions.session_tabs.select_existing(&next);
        self.select_conversation_with_tab_mode(next, None, tx);
        true
    }

    pub(super) fn reorder_agent_session_tabs(&mut self, id: &str, from: usize, to: usize) -> bool {
        self.dismiss_agent_session_tab_preview();
        let changed = self.agent_sessions.session_tabs.reorder(id, from, to);
        if changed {
            self.persist_agent_sessions();
        }
        changed
    }

    pub(super) fn open_agent_session_tab_context_menu(
        &mut self,
        id: &str,
        press: PointerPress,
        tx: &mut Tx,
    ) {
        self.dismiss_agent_session_tab_preview();
        if !self.agent_sessions.session_tabs.contains(id) {
            return;
        }
        let preview = self.agent_sessions.session_tabs.is_preview(id);
        let index = self
            .agent_sessions
            .session_tabs
            .tabs
            .iter()
            .position(|tab| tab == id);
        let count = self.agent_sessions.session_tabs.tabs.len();
        let has_right = index.is_some_and(|index| index + 1 < count);
        let menu = PopupMenu::new()
            .item(
                PopupItem::new("session-tab-rename", "重命名会话…")
                    .key_equivalent(super::menu_shortcut("ctrl+r")),
            )
            .item(PopupItem::new("session-tab-pin", "固定到标签栏").enabled(preview))
            .separator()
            .item(
                PopupItem::new("session-tab-close", "关闭标签页")
                    .key_equivalent(super::menu_shortcut("mod+w")),
            )
            .item(PopupItem::new("session-tab-close-others", "关闭其他标签页").enabled(count > 1))
            .item(PopupItem::new("session-tab-close-right", "关闭右侧标签页").enabled(has_right))
            .separator()
            .item(PopupItem::new("session-tab-delete", "删除会话…"));
        let id = id.to_owned();
        tx.popup_menu(menu, press, move |s: &mut App, picked, tx| match picked {
            Some("session-tab-rename") => {
                s.open_agent_session_prompt(id.clone(), super::AgentSessionPromptKind::Rename, tx);
            }
            Some("session-tab-pin") => s.pin_agent_session_tab(id.clone(), tx),
            Some("session-tab-close") => {
                s.close_agent_session_tab(id.clone(), tx);
            }
            Some("session-tab-close-others") => {
                s.close_other_agent_session_tabs(id.clone(), tx);
            }
            Some("session-tab-close-right") => {
                s.close_agent_session_tabs_to_right(id.clone(), tx);
            }
            Some("session-tab-delete") => {
                s.open_agent_session_prompt(id.clone(), super::AgentSessionPromptKind::Delete, tx);
            }
            _ => {}
        });
    }

    pub(super) fn enter_agent_session_tab_hover(&mut self, id: &str, tx: &mut Tx) {
        if !self.agent_sessions.session_tabs.contains(id) {
            return;
        }
        let now = tx.clock();
        if self
            .session_tab_hover
            .as_ref()
            .is_some_and(|hover| hover.id == id && hover.shown)
        {
            return;
        }
        let immediate = self
            .session_tab_preview_hidden_at
            .is_some_and(|hidden_at| now - hidden_at <= AGENT_SESSION_TAB_PREVIEW_REHOVER_SECONDS);
        self.session_tab_preview_hidden_at = None;
        if immediate {
            self.session_tab_hover = Some(AgentSessionTabHover {
                id: id.to_owned(),
                due_at: now,
                shown: true,
            });
            tx.animated();
        } else {
            let due_at = now + AGENT_SESSION_TAB_PREVIEW_DELAY_SECONDS;
            self.session_tab_hover = Some(AgentSessionTabHover {
                id: id.to_owned(),
                due_at,
                shown: false,
            });
            tx.wake_at(due_at);
            tx.live_only();
        }
    }

    pub(super) fn leave_agent_session_tab_hover(&mut self, id: &str, tx: &mut Tx) {
        let Some(hover) = self.session_tab_hover.as_ref() else {
            return;
        };
        if hover.id != id {
            return;
        }
        let shown = hover.shown;
        self.session_tab_hover = None;
        if shown {
            self.session_tab_preview_hidden_at = Some(tx.clock());
            tx.animated();
        } else {
            tx.live_only();
        }
    }

    pub(super) fn dismiss_agent_session_tab_preview(&mut self) {
        self.session_tab_hover = None;
        self.session_tab_preview_hidden_at = None;
    }

    pub(super) fn poll_agent_session_tab_preview(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Some(hidden_at) = self.session_tab_preview_hidden_at
            && clock - hidden_at > AGENT_SESSION_TAB_PREVIEW_REHOVER_SECONDS
        {
            self.session_tab_preview_hidden_at = None;
        }
        let Some(hover) = self.session_tab_hover.as_ref() else {
            return changed;
        };
        if hover.shown {
            return changed;
        }
        if clock < hover.due_at {
            tx.wake_at(hover.due_at);
            return changed;
        }
        let id = hover.id.clone();
        let visible = self.workspace_mode == WorkspaceMode::Ai
            && self.agent_sessions.session_tabs.contains(&id)
            && self.agent_sessions.find(&id).is_some();
        if visible {
            if let Some(hover) = self.session_tab_hover.as_mut() {
                hover.shown = true;
            }
            changed = true;
            tx.animated();
        } else {
            self.session_tab_hover = None;
        }
        changed
    }

    pub(super) fn reset_after_closing_last_session_tab(&mut self, tx: &mut Tx) {
        self.sync_active_conversation(true);
        if self.agent_phase == super::AgentPhase::Busy {
            self.agent.abort();
            self.agent_phase = super::AgentPhase::Ready;
        }
        self.finalize_pending_agent_changes();
        self.agent_sessions.active = None;
        let workspace_root = self.workspace_root_string();
        self.agent_sessions
            .active_by_workspace
            .remove(&workspace_root);
        self.reset_active_agent_conversation();
        self.persist_agent_sessions();
        self.ensure_agent_started();
        self.workspace_mode = WorkspaceMode::Ai;
        tx.focus("ai-prompt", true);
        self.notice = Some("已关闭会话标签，会话仍保留在侧栏".to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_replaces_the_previous_preview_and_keeps_permanent_tabs() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Permanent);
        state.open("c", SessionTabOpenMode::Preview);
        state.open("d", SessionTabOpenMode::Preview);

        assert_eq!(state.tabs, ["a", "b", "d"]);
        assert_eq!(state.active.as_deref(), Some("d"));
        assert!(state.is_preview("d"));
    }

    #[test]
    fn a_single_preview_is_hidden_until_tabs_are_explicitly_opened() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Preview);
        assert!(!state.shows_tabbar());
        assert_eq!(state.new_conversation_mode(), SessionTabOpenMode::Preview);

        state.open("b", SessionTabOpenMode::Preview);
        assert!(!state.shows_tabbar());
        assert_eq!(state.tabs, ["b"]);

        state.open("b", SessionTabOpenMode::Permanent);
        assert!(state.shows_tabbar());
        assert_eq!(state.new_conversation_mode(), SessionTabOpenMode::Permanent);
    }

    #[test]
    fn closing_the_last_tab_closes_tabbar_mode() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Preview);
        assert!(state.shows_tabbar());

        state.close("a");
        assert!(state.shows_tabbar());
        assert_eq!(state.tabs, ["b"]);
        state.close("b");
        assert!(!state.shows_tabbar());
        assert!(!state.tabbar_open);
    }

    #[test]
    fn legacy_single_permanent_tab_does_not_force_the_tabbar_visible() {
        let mut state = SessionTabState {
            initialized: true,
            tabs: vec!["a".into()],
            active: Some("a".into()),
            preview: None,
            tabbar_open: false,
        };
        assert!(!state.shows_tabbar());
        assert_eq!(state.new_conversation_mode(), SessionTabOpenMode::Preview);

        let decoded: SessionTabState = serde_json::from_str(
            r#"{"initialized":true,"tabs":["a"],"active":"a","preview":null}"#,
        )
        .expect("legacy tab state should remain readable");
        assert!(!decoded.tabbar_open);
        assert!(!decoded.shows_tabbar());

        state.open("b", SessionTabOpenMode::Preview);
        assert_eq!(state.tabs, ["b"]);
        assert!(state.is_preview("b"));
        assert!(!state.shows_tabbar());

        state.open("b", SessionTabOpenMode::Permanent);
        assert!(state.shows_tabbar());
        assert_eq!(state.new_conversation_mode(), SessionTabOpenMode::Permanent);
    }

    #[test]
    fn pinning_a_preview_keeps_it_from_being_replaced_later() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Preview);
        state.open("b", SessionTabOpenMode::Permanent);
        state.open("c", SessionTabOpenMode::Preview);

        assert_eq!(state.tabs, ["a", "b", "c"]);
        assert!(!state.is_preview("b"));
        assert!(state.is_preview("c"));
    }

    #[test]
    fn selecting_an_existing_permanent_tab_replaces_the_current_preview() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Preview);
        state.open("a", SessionTabOpenMode::Preview);

        assert_eq!(state.tabs, ["a"]);
        assert_eq!(state.active.as_deref(), Some("a"));
        assert_eq!(state.preview, None);
    }

    #[test]
    fn cycling_to_an_existing_tab_keeps_the_preview_slot_unchanged() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Permanent);
        state.open("c", SessionTabOpenMode::Preview);

        assert!(state.select_existing("b"));

        assert_eq!(state.tabs, ["a", "b", "c"]);
        assert_eq!(state.active.as_deref(), Some("b"));
        assert_eq!(state.preview.as_deref(), Some("c"));
    }

    #[test]
    fn closing_the_active_tab_selects_its_left_neighbor() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Permanent);
        state.open("c", SessionTabOpenMode::Permanent);
        state.select_existing("b");

        assert_eq!(state.close("b").as_deref(), Some("a"));
        assert_eq!(state.active.as_deref(), Some("a"));
        assert_eq!(state.close("a").as_deref(), Some("c"));
        assert_eq!(state.close("c"), None);
        assert!(state.tabs.is_empty());
    }

    #[test]
    fn reorder_validates_the_source_tab_and_position() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Permanent);
        state.open("c", SessionTabOpenMode::Permanent);

        assert!(state.reorder("b", 1, 2));
        assert_eq!(state.tabs, ["a", "c", "b"]);
        assert!(!state.reorder("a", 1, 0));
        assert_eq!(state.tabs, ["a", "c", "b"]);
    }

    #[test]
    fn normalize_drops_missing_duplicate_and_excess_tabs() {
        let mut state = SessionTabState {
            initialized: true,
            tabs: vec!["a".into(), "missing".into(), "a".into(), "b".into()],
            active: Some("missing".into()),
            preview: Some("b".into()),
            tabbar_open: false,
        };
        let valid = ["a", "b"]
            .into_iter()
            .map(ToOwned::to_owned)
            .collect::<HashSet<_>>();

        state.normalize(&valid);

        assert_eq!(state.tabs, ["a", "b"]);
        assert_eq!(state.active, None);
        assert_eq!(state.preview.as_deref(), Some("b"));
    }

    #[test]
    fn normalization_preserves_the_active_and_preview_tabs_at_capacity() {
        let ids = (0..14).map(|index| format!("s{index}")).collect::<Vec<_>>();
        let mut state = SessionTabState {
            initialized: true,
            tabs: ids.clone(),
            active: Some("s13".into()),
            preview: Some("s12".into()),
            tabbar_open: false,
        };
        let valid = ids.into_iter().collect::<HashSet<_>>();

        state.normalize(&valid);

        assert_eq!(state.tabs.len(), MAX_OPEN_SESSION_TABS);
        assert!(state.contains("s13"));
        assert!(state.contains("s12"));
        assert!(!state.contains("s0"));
    }

    #[test]
    fn restoring_a_closed_tab_keeps_its_index_and_preview_role() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Permanent);
        state.open("c", SessionTabOpenMode::Preview);
        let restore = state.restore_snapshot("c").expect("c has a tab slot");
        state.close("c");
        state.open("d", SessionTabOpenMode::Preview);

        assert!(state.restore_slot("c", restore));

        assert_eq!(state.tabs, ["a", "b", "c", "d"]);
        assert_eq!(state.preview.as_deref(), Some("c"));
        assert!(!state.is_preview("d"));
        assert!(!state.restore_slot("c", restore));
    }

    #[test]
    fn tab_state_round_trips_through_json() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Preview);

        let encoded = serde_json::to_string(&state).unwrap();
        let decoded = serde_json::from_str::<SessionTabState>(&encoded).unwrap();

        assert_eq!(decoded, state);
    }

    #[test]
    fn closing_other_tabs_keeps_the_target_and_activates_it() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Preview);
        state.open("c", SessionTabOpenMode::Permanent);

        assert!(state.close_others("a"));
        assert_eq!(state.tabs, ["a"]);
        assert_eq!(state.active.as_deref(), Some("a"));
        assert_eq!(state.preview, None);
        assert!(!state.close_others("a"));
        assert!(!state.close_others("missing"));
    }

    #[test]
    fn closing_tabs_to_right_keeps_left_tabs_and_clears_removed_roles() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("c", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Preview);
        state.select_existing("c");

        assert!(state.close_right("a"));

        assert_eq!(state.tabs, ["a"]);
        assert_eq!(state.active.as_deref(), Some("a"));
        assert_eq!(state.preview, None);
        assert!(!state.close_right("a"));
        assert!(!state.close_right("missing"));
    }

    #[test]
    fn closing_tabs_to_right_leaves_an_unrelated_active_tab_untouched() {
        let mut state = SessionTabState::default();
        state.open("a", SessionTabOpenMode::Permanent);
        state.open("b", SessionTabOpenMode::Permanent);
        state.open("c", SessionTabOpenMode::Permanent);
        state.select_existing("a");

        assert!(state.close_right("b"));

        assert_eq!(state.tabs, ["a", "b"]);
        assert_eq!(state.active.as_deref(), Some("a"));
        assert!(!state.close_right("c"));
    }
}
