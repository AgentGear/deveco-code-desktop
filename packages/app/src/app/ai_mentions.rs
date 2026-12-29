use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use deveco_agent::{AgentPromptMention, AgentSessionSummary, AgentSubagent};
use deveco_core::EntryKind;
use rune::{Key, KeyEvent, TextEdit, Tx};

use super::ai_context::ContextAdd;
use super::{App, WorkspaceMode, file_match_score};

const MAX_AI_MENTIONS: usize = 12;
const MAX_MENTION_AGENTS: usize = 4;
const MAX_MENTION_SESSIONS: usize = 3;
const MAX_MENTION_FILES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AiMentionKind {
    Agent,
    Session,
    File,
}

impl AiMentionKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Agent => "Agent",
            Self::Session => "会话",
            Self::File => "文件",
        }
    }

    fn priority(self) -> u8 {
        match self {
            Self::Agent => 0,
            Self::Session => 1,
            Self::File => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AiMentionCandidate {
    pub(super) kind: AiMentionKind,
    pub(super) label: String,
    pub(super) description: String,
    pub(super) insert: String,
    pub(super) path: Option<PathBuf>,
}

#[derive(Clone, Debug)]
struct RankedAiMention {
    score: i32,
    order: usize,
    sort_key: String,
    candidate: AiMentionCandidate,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ResolvedAiPrompt {
    pub(super) wire_text: String,
    pub(super) files: Vec<PathBuf>,
    pub(super) agent_mentions: Vec<AgentPromptMention>,
    pub(super) subagents: Vec<String>,
    pub(super) sessions: Vec<AgentSessionSummary>,
}

impl ResolvedAiPrompt {
    pub(super) fn context_labels(&self) -> Vec<String> {
        let mut labels = Vec::new();
        for agent in &self.subagents {
            let label = format!("Agent {agent}");
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        for session in &self.sessions {
            let label = format!("会话 {}", session.title);
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        labels
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct AiMentionState {
    open: bool,
    query: String,
    start: usize,
    selected: usize,
    candidates: Vec<AiMentionCandidate>,
    workspace_root: Option<PathBuf>,
    active_path: Option<PathBuf>,
    entry_count: usize,
    catalog_signature: u64,
    dismissed: Option<u64>,
}

impl AiMentionState {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn candidates(&self) -> &[AiMentionCandidate] {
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
        self.selected = 0;
        self.candidates.clear();
        self.workspace_root = None;
        self.active_path = None;
        self.entry_count = 0;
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

impl App {
    pub(super) fn insert_ai_prompt_reference(&mut self, reference: String, tx: &mut Tx) {
        let reference = reference.trim();
        if reference.is_empty() {
            return;
        }
        insert_reference_at(&mut self.agent_prompt, reference);
        self.close_ai_prompt_reference_popovers();
        self.reset_ai_prompt_history();
        self.notice = Some(format!("已插入 {reference}"));
        tx.focus("ai-prompt", true);
        tx.animated();
    }

    pub(super) fn close_ai_prompt_reference_popovers(&mut self) {
        self.ai_context_menu_open = false;
        self.ai_permission_popover_open = false;
        self.ai_group_popover_open = false;
        self.close_ai_workspace_switcher();
        self.ai_model_variant_popover_open = false;
        self.ai_notifications_open = false;
        self.ai_notifications_settings_open = false;
        self.close_ai_memory_popover_state();
        self.close_ai_automation_popover_state();
        self.close_ai_skills_popover_state();
        self.close_ai_sidebar_view_popover_state();
        self.close_ai_project_rules_popover_state();
        self.ai_commands.close();
        self.ai_command_menu.close();
        self.ai_command_menu_query.replace_text("");
        self.ai_mentions.close();
    }

    pub(super) fn open_ai_mention_menu(&mut self, tx: &mut Tx) {
        self.close_ai_prompt_reference_popovers();
        self.reset_ai_prompt_history();
        let caret = self
            .agent_prompt
            .anchor
            .min(self.agent_prompt.focus)
            .min(self.agent_prompt.text.len());
        let trigger = mention_insertion(&self.agent_prompt.text, caret);
        self.agent_prompt.set_selection(caret, caret);
        self.agent_prompt.insert(trigger);
        self.sync_ai_mentions();
        self.ai_suggestions_focus_grace = true;
        tx.focus("ai-prompt", true);
        tx.animated();
    }

    pub(super) fn sync_ai_mentions(&mut self) -> bool {
        if self.workspace_mode != WorkspaceMode::Ai {
            return self.ai_mentions.close();
        }
        let Some((start, query)) =
            mention_trigger(&self.agent_prompt.text, self.agent_prompt.focus)
        else {
            return self.ai_mentions.close();
        };
        let signature = mention_signature(
            &self.agent_prompt.text,
            self.agent_prompt.focus,
            start,
            &query,
        );
        if self.ai_mentions.dismissed == Some(signature) {
            return self.ai_mentions.hide_open();
        }
        let workspace_root = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.root().to_path_buf());
        let active_path = self
            .active_document()
            .map(|document| document.relative_path.clone());
        let entry_count = self
            .workspace
            .as_ref()
            .map_or(0, |workspace| workspace.snapshot().entries.len());
        let catalog_signature =
            mention_catalog_signature(&self.agent_subagents, &self.agent_remote_sessions);
        let query_changed = !self.ai_mentions.open
            || self.ai_mentions.start != start
            || self.ai_mentions.query != query;
        let context_changed = self.ai_mentions.workspace_root != workspace_root
            || self.ai_mentions.active_path != active_path
            || self.ai_mentions.entry_count != entry_count
            || self.ai_mentions.catalog_signature != catalog_signature;
        if !query_changed && !context_changed {
            return false;
        }
        let was_open = self.ai_mentions.open;
        let candidates = ai_mention_candidates(self, &query);
        let selected = if query_changed {
            0
        } else {
            self.ai_mentions
                .selected
                .min(candidates.len().saturating_sub(1))
        };
        let changed = !self.ai_mentions.open
            || self.ai_mentions.query != query
            || self.ai_mentions.start != start
            || self.ai_mentions.selected != selected
            || self.ai_mentions.candidates != candidates
            || context_changed;
        self.ai_mentions.open = true;
        self.ai_mentions.query = query;
        self.ai_mentions.start = start;
        self.ai_mentions.selected = selected;
        self.ai_mentions.candidates = candidates;
        self.ai_mentions.workspace_root = workspace_root;
        self.ai_mentions.active_path = active_path;
        self.ai_mentions.entry_count = entry_count;
        self.ai_mentions.catalog_signature = catalog_signature;
        if !was_open {
            self.agent.refresh_mentions();
        }
        if self.ai_mentions.dismissed.take().is_some() {
            return true;
        }
        changed
    }

    pub(super) fn handle_ai_mention_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        self.sync_ai_mentions();
        if !self.ai_mentions.open {
            return false;
        }
        let plain = !event.mods.cmd && !event.mods.ctrl && !event.mods.alt && !event.mods.shift;
        match event.key {
            Key::Escape => {
                self.dismiss_current_mention();
                true
            }
            Key::Up if plain && !self.ai_mentions.candidates.is_empty() => {
                self.ai_mentions.move_selection(-1);
                self.reveal_selected_mention(tx);
                true
            }
            Key::Down if plain && !self.ai_mentions.candidates.is_empty() => {
                self.ai_mentions.move_selection(1);
                self.reveal_selected_mention(tx);
                true
            }
            Key::Enter | Key::Tab if plain => {
                if self.ai_mentions.candidates.is_empty() {
                    self.dismiss_current_mention();
                    false
                } else {
                    self.accept_ai_mention(self.ai_mentions.selected);
                    true
                }
            }
            _ => false,
        }
    }

    pub(super) fn accept_ai_mention(&mut self, index: usize) {
        self.sync_ai_mentions();
        if !self.ai_mentions.open {
            return;
        }
        let Some(candidate) = self.ai_mentions.candidates.get(index).cloned() else {
            return;
        };
        if let Some(path) = candidate.path.as_ref() {
            match self.add_workspace_file_to_ai_context(path) {
                Ok(_) => {
                    insert_mention_at(
                        &mut self.agent_prompt,
                        self.ai_mentions.start,
                        &candidate.insert,
                    );
                    self.ai_mentions.close();
                }
                Err(message) => {
                    self.dismiss_current_mention();
                    self.notice = Some(message);
                }
            }
        } else {
            insert_mention_at(
                &mut self.agent_prompt,
                self.ai_mentions.start,
                &candidate.insert,
            );
            self.ai_mentions.close();
        }
    }

    pub(super) fn dismiss_ai_mention_suggestions(&mut self) -> bool {
        if !self.ai_mentions.is_open() {
            return false;
        }
        self.dismiss_current_mention();
        true
    }

    fn reveal_selected_mention(&self, tx: &mut Tx) {
        if self.ai_mentions.candidates.is_empty() {
            return;
        }
        tx.scroll_into_view_in(
            "ai-mention-scroll",
            format!("ai-mention-{}", self.ai_mentions.selected),
        );
        tx.animated();
    }

    pub(super) fn resolve_prompt_mentions(&self, prompt: &str) -> ResolvedAiPrompt {
        let files = self
            .workspace
            .as_ref()
            .map(|workspace| {
                workspace
                    .snapshot()
                    .entries
                    .iter()
                    .filter(|entry| entry.kind == EntryKind::File)
                    .map(|entry| entry.relative_path.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let (wire_text, agent_mentions, subagents, sessions) =
            compile_prompt_mentions(prompt, &self.agent_subagents, &self.agent_remote_sessions);
        ResolvedAiPrompt {
            wire_text,
            files: explicit_mention_paths(prompt, &files),
            agent_mentions,
            subagents,
            sessions,
        }
    }

    pub(super) fn add_workspace_file_to_ai_context(
        &mut self,
        relative_path: &Path,
    ) -> Result<ContextAdd, String> {
        let text = self
            .documents
            .iter()
            .find(|document| document.relative_path == relative_path)
            .map(|document| document.edit.text.clone())
            .or_else(|| {
                self.workspace
                    .as_ref()
                    .and_then(|workspace| workspace.read_text(relative_path).ok())
            })
            .ok_or_else(|| {
                format!(
                    "无法读取 {}，请确认文件仍然存在且为 UTF-8 文本",
                    relative_path.display()
                )
            })?;
        self.ai_context
            .add_file(relative_path.to_path_buf(), &text)
            .map_err(|error| format!("无法附加 {}：{error}", relative_path.display()))
    }

    fn dismiss_current_mention(&mut self) {
        let Some((start, query)) =
            mention_trigger(&self.agent_prompt.text, self.agent_prompt.focus)
        else {
            self.ai_mentions.close();
            return;
        };
        let signature = mention_signature(
            &self.agent_prompt.text,
            self.agent_prompt.focus,
            start,
            &query,
        );
        self.ai_mentions.dismiss(signature);
    }
}

fn mention_insertion(text: &str, caret: usize) -> &'static str {
    let caret = floor_char_boundary(text, caret);
    if text[..caret]
        .chars()
        .next_back()
        .is_some_and(|character| !character.is_whitespace())
    {
        " @"
    } else {
        "@"
    }
}

fn mention_catalog_signature(subagents: &[AgentSubagent], sessions: &[AgentSessionSummary]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for agent in subagents {
        agent.name.hash(&mut hasher);
        agent.description.hash(&mut hasher);
    }
    for session in sessions {
        session.id.hash(&mut hasher);
        session.title.hash(&mut hasher);
        session.agent.hash(&mut hasher);
        session.updated_at.hash(&mut hasher);
    }
    hasher.finish()
}

fn mention_trigger(text: &str, focus: usize) -> Option<(usize, String)> {
    let focus = floor_char_boundary(text, focus.min(text.len()));
    let before = &text[..focus];
    if before.chars().next_back().is_some_and(is_mention_closing) {
        return None;
    }
    let token_start = before
        .char_indices()
        .rev()
        .take_while(|(_, ch)| !ch.is_whitespace())
        .last()
        .map_or(0, |(index, _)| index);
    let relative = before[token_start..].rfind('@')?;
    let start = token_start + relative;
    if before[..start]
        .chars()
        .next_back()
        .is_some_and(|ch| !is_mention_boundary(ch))
    {
        return None;
    }
    let query = &before[start + 1..];
    if query.chars().any(|ch| ch.is_whitespace()) {
        return None;
    }
    Some((start, query.to_owned()))
}

fn is_mention_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            ',' | '.'
                | ';'
                | ':'
                | '!'
                | '?'
                | ')'
                | ']'
                | '}'
                | '，'
                | '。'
                | '；'
                | '：'
                | '！'
                | '？'
                | '）'
                | '】'
                | '》'
        )
}

fn is_mention_closing(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            ',' | ';'
                | '!'
                | '?'
                | ')'
                | ']'
                | '}'
                | '，'
                | '。'
                | '；'
                | '：'
                | '！'
                | '？'
                | '）'
                | '】'
                | '》'
        )
}

fn is_mention_boundary(ch: char) -> bool {
    ch.is_whitespace()
        || is_mention_closing(ch)
        || matches!(
            ch,
            '(' | '[' | '{' | '<' | '"' | '\'' | ':' | '：' | '、' | '（' | '【' | '《' | '“' | '‘'
        )
}

fn mention_signature(text: &str, focus: usize, start: usize, query: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    focus.hash(&mut hasher);
    start.hash(&mut hasher);
    query.hash(&mut hasher);
    hasher.finish()
}

fn ai_mention_candidates(app: &App, query: &str) -> Vec<AiMentionCandidate> {
    let query = query.trim().to_lowercase();
    let mut candidates = Vec::new();

    let mut agents = app
        .agent_subagents
        .iter()
        .enumerate()
        .filter_map(|(order, agent)| {
            let description =
                compact_mention_description(&agent.description, "委派给该子 Agent 执行");
            let score = catalog_match_score(&query, &agent.name, &description)?;
            Some((score, agent.name.to_lowercase(), order, agent, description))
        })
        .collect::<Vec<_>>();
    agents.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
    });
    candidates.extend(agents.into_iter().take(MAX_MENTION_AGENTS).map(
        |(score, sort_key, order, agent, description)| RankedAiMention {
            score,
            order,
            sort_key,
            candidate: AiMentionCandidate {
                kind: AiMentionKind::Agent,
                label: agent.name.clone(),
                description,
                insert: agent.name.clone(),
                path: None,
            },
        },
    ));

    let mut sessions = app
        .agent_remote_sessions
        .iter()
        .enumerate()
        .filter(|(_, session)| app.agent_session.as_deref() != Some(session.id.as_str()))
        .filter_map(|(order, session)| {
            let label = session.title.trim();
            if label.is_empty() {
                return None;
            }
            let description = if session.agent.trim().is_empty() {
                "历史会话".to_owned()
            } else {
                format!("历史会话 · {}", session.agent.trim())
            };
            let score = catalog_match_score(&query, label, &description)?;
            Some((score, order, session, label.to_owned(), description))
        })
        .collect::<Vec<_>>();
    sessions.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    candidates.extend(sessions.into_iter().take(MAX_MENTION_SESSIONS).map(
        |(score, order, _, label, description)| RankedAiMention {
            score,
            order,
            sort_key: label.to_lowercase(),
            candidate: AiMentionCandidate {
                kind: AiMentionKind::Session,
                label: label.clone(),
                description,
                insert: label,
                path: None,
            },
        },
    ));

    if let Some(workspace) = app.workspace.as_ref() {
        let files = workspace
            .snapshot()
            .entries
            .iter()
            .filter(|entry| entry.kind == EntryKind::File)
            .map(|entry| entry.relative_path.clone())
            .collect::<Vec<_>>();
        let active = app
            .active_document()
            .map(|document| document.relative_path.clone());
        for (score, sort_key, path) in
            rank_mentions_scored(&files, &app.recent_files, active.as_deref(), &query)
                .into_iter()
                .take(MAX_MENTION_FILES)
        {
            let display = slash_path(&path);
            let label = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| display.clone());
            let description = path
                .parent()
                .map(slash_path)
                .filter(|parent| !parent.is_empty())
                .unwrap_or_else(|| "工作区根目录".to_owned());
            candidates.push(RankedAiMention {
                score,
                order: candidates.len(),
                sort_key,
                candidate: AiMentionCandidate {
                    kind: AiMentionKind::File,
                    label,
                    description,
                    insert: display,
                    path: Some(path),
                },
            });
        }
    }

    finish_ranked_mentions(candidates, query.trim().is_empty())
}

fn mention_kind_section_order(kind: AiMentionKind) -> u8 {
    match kind {
        AiMentionKind::File => 0,
        AiMentionKind::Agent => 1,
        AiMentionKind::Session => 2,
    }
}

fn finish_ranked_mentions(
    mut candidates: Vec<RankedAiMention>,
    group_by_kind: bool,
) -> Vec<AiMentionCandidate> {
    candidates.sort_by(|left, right| {
        left.score
            .cmp(&right.score)
            .then_with(|| {
                left.candidate
                    .kind
                    .priority()
                    .cmp(&right.candidate.kind.priority())
            })
            .then_with(|| left.sort_key.cmp(&right.sort_key))
            .then_with(|| left.order.cmp(&right.order))
    });
    candidates.truncate(MAX_AI_MENTIONS);
    if group_by_kind {
        candidates.sort_by_key(|candidate| mention_kind_section_order(candidate.candidate.kind));
    }
    candidates
        .into_iter()
        .map(|candidate| candidate.candidate)
        .collect()
}

fn catalog_match_score(query: &str, label: &str, description: &str) -> Option<i32> {
    let label = label.to_lowercase();
    let haystack = format!("{label} {}", description.to_lowercase());
    file_match_score(query, &haystack, &label, None)
}

fn compact_mention_description(description: &str, fallback: &str) -> String {
    let compact = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.is_empty() {
        fallback.to_owned()
    } else {
        compact.chars().take(180).collect()
    }
}

fn rank_mentions_scored(
    files: &[PathBuf],
    recent: &[PathBuf],
    active: Option<&Path>,
    query: &str,
) -> Vec<(i32, String, PathBuf)> {
    let query = query.trim().to_lowercase();
    let mut ranked = files
        .iter()
        .filter_map(|path| {
            let display = slash_path(path);
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| display.clone());
            let recent_rank = recent.iter().position(|candidate| candidate == path);
            let mut score = file_match_score(&query, &display, &name, recent_rank)?;
            if active == Some(path.as_path()) {
                score -= 48;
            }
            score += display.matches('/').count() as i32;
            Some((score, display, path.clone()))
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    ranked
}

#[cfg(test)]
fn rank_mentions(
    files: &[PathBuf],
    recent: &[PathBuf],
    active: Option<&Path>,
    query: &str,
) -> Vec<PathBuf> {
    rank_mentions_scored(files, recent, active, query)
        .into_iter()
        .take(MAX_AI_MENTIONS)
        .map(|(_, _, path)| path)
        .collect()
}

fn compile_prompt_mentions(
    prompt: &str,
    subagents: &[AgentSubagent],
    sessions: &[AgentSessionSummary],
) -> (
    String,
    Vec<AgentPromptMention>,
    Vec<String>,
    Vec<AgentSessionSummary>,
) {
    let mut wire = String::with_capacity(prompt.len());
    let mut cursor = 0usize;
    let mut agent_mentions = Vec::new();
    let mut matched_subagents = Vec::new();
    let mut matched_sessions = Vec::new();

    while cursor < prompt.len() {
        let Some(relative) = prompt[cursor..].find('@') else {
            wire.push_str(&prompt[cursor..]);
            break;
        };
        let at = cursor + relative;
        wire.push_str(&prompt[cursor..at]);
        if prompt[..at]
            .chars()
            .next_back()
            .is_none_or(is_mention_boundary)
        {
            let rest = &prompt[at + 1..];
            if let Some((session, length)) = longest_catalog_match(
                rest,
                sessions
                    .iter()
                    .filter(|session| !session.id.trim().is_empty())
                    .map(|session| (session.title.as_str(), session)),
            ) {
                wire.push_str("@session:");
                wire.push_str(session.id.trim());
                if !matched_sessions
                    .iter()
                    .any(|existing: &AgentSessionSummary| existing.id == session.id)
                {
                    matched_sessions.push(session.clone());
                }
                cursor = at + 1 + length;
                continue;
            }
            if let Some((agent, length)) = longest_catalog_match(
                rest,
                subagents
                    .iter()
                    .filter(|agent| !agent.name.trim().is_empty())
                    .map(|agent| (agent.name.as_str(), agent)),
            ) {
                let start = wire.len();
                wire.push_str(&prompt[at..at + 1 + length]);
                let end = wire.len();
                agent_mentions.push(AgentPromptMention {
                    name: agent.name.clone(),
                    value: format!("@{}", agent.name),
                    start,
                    end,
                });
                if !matched_subagents.contains(&agent.name) {
                    matched_subagents.push(agent.name.clone());
                }
                cursor = at + 1 + length;
                continue;
            }
        }
        wire.push('@');
        cursor = at + 1;
    }

    (wire, agent_mentions, matched_subagents, matched_sessions)
}

fn longest_catalog_match<'a, T>(
    rest: &str,
    entries: impl Iterator<Item = (&'a str, &'a T)>,
) -> Option<(&'a T, usize)>
where
    T: ?Sized,
{
    entries
        .filter_map(|(value, item)| mention_prefix_len(rest, value).map(|length| (item, length)))
        .max_by_key(|(_, length)| *length)
}

fn explicit_mention_paths(prompt: &str, files: &[PathBuf]) -> Vec<PathBuf> {
    let entries = files
        .iter()
        .map(|path| {
            let full = slash_path(path);
            let basename = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned());
            let basename_is_unique = basename.as_ref().is_some_and(|name| {
                files
                    .iter()
                    .filter(|candidate| {
                        candidate
                            .file_name()
                            .is_some_and(|candidate_name| candidate_name.to_string_lossy() == *name)
                    })
                    .count()
                    == 1
            });
            (full, basename.filter(|_| basename_is_unique), path.clone())
        })
        .collect::<Vec<_>>();
    let mut matches = Vec::new();
    for (index, ch) in prompt.char_indices() {
        if ch != '@'
            || prompt[..index]
                .chars()
                .next_back()
                .is_some_and(|previous| !is_mention_boundary(previous))
        {
            continue;
        }
        let rest = &prompt[index + 1..];
        let matched = entries
            .iter()
            .filter_map(|(full, basename, path)| {
                let full_len = mention_prefix_len(rest, full);
                let basename_len = basename
                    .as_deref()
                    .and_then(|basename| mention_prefix_len(rest, basename));
                full_len
                    .into_iter()
                    .chain(basename_len)
                    .max()
                    .map(|length| (length, path))
            })
            .max_by_key(|(length, _)| *length);
        if let Some((_, path)) = matched
            && !matches.contains(path)
        {
            matches.push(path.clone());
        }
    }
    matches
}

fn mention_prefix_len(rest: &str, value: &str) -> Option<usize> {
    if value.is_empty() || !rest.starts_with(value) {
        return None;
    }
    rest[value.len()..]
        .chars()
        .next()
        .is_none_or(is_mention_delimiter)
        .then_some(value.len())
}

fn insert_mention_at(edit: &mut TextEdit, start: usize, value: &str) {
    let focus = edit.focus.min(edit.text.len());
    if start >= focus || !edit.text.is_char_boundary(start) || !edit.text.is_char_boundary(focus) {
        return;
    }
    let following = edit.text[focus..].chars().next();
    let needs_space = following.is_none_or(|ch| !ch.is_whitespace() && !is_mention_delimiter(ch));
    let replacement = format!("@{}{}", value, if needs_space { " " } else { "" });
    edit.set_selection(start, focus);
    edit.insert(&replacement);
}

fn insert_reference_at(edit: &mut TextEdit, reference: &str) {
    let length = edit.text.len();
    let anchor = floor_char_boundary(&edit.text, edit.anchor.min(length));
    let focus = floor_char_boundary(&edit.text, edit.focus.min(length));
    let start = anchor.min(focus);
    let end = anchor.max(focus);
    let needs_leading = edit.text[..start]
        .chars()
        .next_back()
        .is_some_and(|ch| !is_mention_boundary(ch));
    let needs_trailing = edit.text[end..]
        .chars()
        .next()
        .is_none_or(|ch| !is_mention_closing(ch));
    let mut replacement = String::new();
    if needs_leading {
        replacement.push(' ');
    }
    replacement.push_str(reference);
    if needs_trailing {
        replacement.push(' ');
    }
    edit.set_selection(start, end);
    edit.insert(&replacement);
}

fn slash_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn floor_char_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_trigger_obeys_word_boundaries_and_caret_position() {
        let prompt = "检查 @src/main";
        assert_eq!(
            mention_trigger(prompt, prompt.len()),
            Some(("检查 ".len(), "src/main".to_owned()))
        );
        assert_eq!(mention_trigger("@main", 5), Some((0, "main".to_owned())));
        assert_eq!(mention_trigger("mail@example.com", 16), None);
        assert_eq!(mention_trigger("@src/main ", 10), None);
        assert_eq!(mention_trigger("@main.", 6), Some((0, "main.".to_owned())));
        let partial = "检查 @src/";
        assert_eq!(
            mention_trigger(partial, partial.len()),
            Some(("检查 ".len(), "src/".to_owned()))
        );
        let complete = "检查 @src/main，";
        assert_eq!(mention_trigger(complete, complete.len()), None);
        let punctuated = "检查。@src/main";
        assert_eq!(
            mention_trigger(punctuated, punctuated.len()),
            Some(("检查。".len(), "src/main".to_owned()))
        );
    }

    #[test]
    fn plus_context_inserts_a_boundary_before_existing_text() {
        assert_eq!(mention_insertion("", 0), "@");
        assert_eq!(mention_insertion("请检查\n", "请检查\n".len()), "@");
        assert_eq!(mention_insertion("请检查", "请检查".len()), " @");
        assert_eq!(mention_insertion("请检查代码", "请".len()), " @");
    }

    #[test]
    fn ranking_prefers_the_active_file_then_recent_matches() {
        let files = vec![
            PathBuf::from("src/main.ts"),
            PathBuf::from("src/app.ts"),
            PathBuf::from("src/main.rs"),
        ];
        let recent = vec![PathBuf::from("src/app.ts")];
        let ranked = rank_mentions(&files, &recent, Some(Path::new("src/main.ts")), "");
        assert_eq!(ranked[0], PathBuf::from("src/main.ts"));
        assert_eq!(ranked[1], PathBuf::from("src/app.ts"));

        let ranked = rank_mentions(&files, &recent, None, "main.rs");
        assert_eq!(ranked, vec![PathBuf::from("src/main.rs")]);
    }

    #[test]
    fn exact_agent_match_ranks_before_fuzzy_file_description() {
        let file_score = catalog_match_score(
            "explore",
            "explorer.md",
            "Explore how the codebase is organized.",
        )
        .unwrap();
        let agent_score = catalog_match_score("explore", "explore", "Fast codebase agent").unwrap();
        assert!(file_score > agent_score);

        let candidates = finish_ranked_mentions(
            vec![
                RankedAiMention {
                    score: file_score,
                    order: 0,
                    sort_key: "explorer.md".to_owned(),
                    candidate: AiMentionCandidate {
                        kind: AiMentionKind::File,
                        label: "explorer.md".to_owned(),
                        description: "docs".to_owned(),
                        insert: "docs/explorer.md".to_owned(),
                        path: None,
                    },
                },
                RankedAiMention {
                    score: agent_score,
                    order: 0,
                    sort_key: "explore".to_owned(),
                    candidate: AiMentionCandidate {
                        kind: AiMentionKind::Agent,
                        label: "explore".to_owned(),
                        description: "Fast codebase agent".to_owned(),
                        insert: "explore".to_owned(),
                        path: None,
                    },
                },
            ],
            false,
        );

        assert_eq!(candidates[0].label, "explore");
        assert_eq!(candidates[0].kind, AiMentionKind::Agent);
        assert_eq!(candidates[1].label, "explorer.md");
    }

    #[test]
    fn browsing_mentions_groups_by_kind_while_search_keeps_relevance_order() {
        let ranked = |score: i32, kind: AiMentionKind, label: &str, order: usize| RankedAiMention {
            score,
            order,
            sort_key: label.to_owned(),
            candidate: AiMentionCandidate {
                kind,
                label: label.to_owned(),
                description: String::new(),
                insert: label.to_owned(),
                path: None,
            },
        };
        let browsing = finish_ranked_mentions(
            vec![
                ranked(-18, AiMentionKind::File, "src/main.rs", 1),
                ranked(-4, AiMentionKind::File, "README.md", 2),
                ranked(0, AiMentionKind::Agent, "explore", 3),
                ranked(0, AiMentionKind::Session, "fork probe", 4),
            ],
            true,
        );
        assert_eq!(
            browsing
                .iter()
                .map(|candidate| (candidate.kind, candidate.label.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (AiMentionKind::File, "src/main.rs"),
                (AiMentionKind::File, "README.md"),
                (AiMentionKind::Agent, "explore"),
                (AiMentionKind::Session, "fork probe"),
            ]
        );

        let searched = finish_ranked_mentions(
            vec![
                ranked(0, AiMentionKind::Agent, "explore", 0),
                ranked(4, AiMentionKind::File, "explore.md", 1),
            ],
            false,
        );
        assert_eq!(searched[0].label, "explore");
        assert_eq!(searched[1].label, "explore.md");
    }

    #[test]
    fn explicit_mentions_resolve_exact_and_unique_basename_paths() {
        let files = vec![
            PathBuf::from("src/main.ts"),
            PathBuf::from("tests/main.ts"),
            PathBuf::from("src/other.ts"),
            PathBuf::from("src/unique.rs"),
            PathBuf::from("docs/设计 文档.md"),
        ];
        assert_eq!(
            explicit_mention_paths("@src/main.ts, @unique.rs.", &files),
            vec![PathBuf::from("src/main.ts"), PathBuf::from("src/unique.rs")]
        );
        assert_eq!(
            explicit_mention_paths("检查。@src/main.ts，继续", &files),
            vec![PathBuf::from("src/main.ts")]
        );
        assert!(explicit_mention_paths("@main.ts", &files).is_empty());
        assert_eq!(
            explicit_mention_paths("@docs/设计 文档.md 总结", &files),
            vec![PathBuf::from("docs/设计 文档.md")]
        );
    }

    #[test]
    fn inserting_a_mention_replaces_the_query_and_keeps_a_separator() {
        let mut edit = TextEdit::new("检查 @ma继续");
        let start = edit.text.find('@').unwrap();
        edit.set_selection(start, start + "@ma".len());
        insert_mention_at(&mut edit, start, "src/main.ts");
        assert_eq!(edit.text, "检查 @src/main.ts 继续");
        assert_eq!(edit.focus, "检查 @src/main.ts ".len());

        let mut edit = TextEdit::new("看 @ma，然后");
        let start = edit.text.find('@').unwrap();
        edit.set_selection(start, start + "@ma".len());
        insert_mention_at(&mut edit, start, "src/main.ts");
        assert_eq!(edit.text, "看 @src/main.ts，然后");
    }

    #[test]
    fn compiles_agent_and_session_mentions_into_wire_parts() {
        let agent = AgentSubagent {
            name: "explore".to_owned(),
            description: "Explore code".to_owned(),
        };
        let session = AgentSessionSummary {
            id: "ses_123".to_owned(),
            title: "修复 布局".to_owned(),
            agent: "build".to_owned(),
            updated_at: 42,
            goal: None,
        };
        let prompt = "请让 @explore 检查 @修复 布局，并总结";
        let (wire, mentions, agents, sessions) =
            compile_prompt_mentions(prompt, &[agent], std::slice::from_ref(&session));

        assert_eq!(wire, "请让 @explore 检查 @session:ses_123，并总结");
        assert_eq!(agents, vec!["explore".to_owned()]);
        assert_eq!(sessions, vec![session]);
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].name, "explore");
        assert_eq!(&wire[mentions[0].start..mentions[0].end], mentions[0].value);
    }

    #[test]
    fn ignores_email_addresses_and_partial_tokens_when_compiling_mentions() {
        let agent = AgentSubagent {
            name: "explore".to_owned(),
            description: String::new(),
        };
        let session = AgentSessionSummary {
            id: "ses_1".to_owned(),
            title: "修复".to_owned(),
            agent: String::new(),
            updated_at: 1,
            goal: None,
        };
        let (wire, mentions, agents, sessions) = compile_prompt_mentions(
            "mail@explore.dev，@explorer 和 @修复中",
            &[agent],
            &[session],
        );
        assert_eq!(wire, "mail@explore.dev，@explorer 和 @修复中");
        assert!(mentions.is_empty());
        assert!(agents.is_empty());
        assert!(sessions.is_empty());
    }

    #[test]
    fn dismissal_survives_state_refreshes_until_the_program_clears_it() {
        let mut state = AiMentionState {
            open: true,
            query: "main".to_owned(),
            selected: 2,
            ..AiMentionState::default()
        };
        assert!(state.dismiss(77));
        assert!(!state.is_open());
        assert_eq!(state.dismissed, Some(77));

        assert!(!state.hide_open());
        assert_eq!(state.dismissed, Some(77));
        assert!(state.close());
        assert_eq!(state.dismissed, None);
    }

    #[test]
    fn inserting_a_reference_adds_spaces_only_where_needed() {
        let mut edit = TextEdit::new("");
        insert_reference_at(&mut edit, "@explore");
        assert_eq!(edit.text, "@explore ");
        assert_eq!(edit.focus, edit.text.len());

        let mut edit = TextEdit::new("检查src");
        edit.set_caret("检查".len());
        insert_reference_at(&mut edit, "@explore");
        assert_eq!(edit.text, "检查 @explore src");

        let mut edit = TextEdit::new("（待定）");
        edit.set_caret("（".len());
        insert_reference_at(&mut edit, "@explore");
        assert_eq!(edit.text, "（@explore 待定）");

        let mut edit = TextEdit::new("旧内容");
        edit.set_selection(0, "旧内容".len());
        insert_reference_at(&mut edit, "@explore");
        assert_eq!(edit.text, "@explore ");
    }
}
