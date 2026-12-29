use std::collections::{BTreeMap, HashSet};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use deveco_agent::{AgentGoal, AgentTokenUsage, DEFAULT_AGENT_MODE, normalize_agent_mode};

use super::agent_session_tabs::{SessionTabRestore, SessionTabState};
use super::ai_context::AgentConversationDraft;
use super::ai_sidebar_view::AiSidebarView;
use super::conversation_flow::{BusySendBehavior, ToolDisplayMode};
use super::permission_policy::PermissionPolicy;
use super::{AgentItem, AgentSessionSummary, AgentTodo, AiPromptImage};

const AGENT_SESSIONS_VERSION: u32 = 1;
pub const MAX_AGENT_CONVERSATIONS: usize = 60;
pub const MAX_AGENT_ITEMS_PER_CONVERSATION: usize = 200;
pub const MAX_AGENT_CONVERSATION_GROUPS: usize = 24;
pub(super) const MAX_AGENT_SESSION_PACK_BYTES: usize = 32 * 1024 * 1024;
const AGENT_SESSION_PACK_FORMAT: &str = "deveco-rune-agent-sessions";
const AGENT_SESSION_PACK_VERSION: u32 = 1;
const MAX_FAVORITE_AGENT_MODELS: usize = 24;
const MAX_RECENT_AGENT_MODELS: usize = 8;
const MAX_TITLE_CHARS: usize = 36;
const MAX_GROUP_NAME_CHARS: usize = 24;
const MAX_SEARCH_PREVIEW_CHARS: usize = 72;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConversationGroup {
    pub id: String,
    pub name: String,
    pub created_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovedAgentSessionGroup {
    pub group: AgentConversationGroup,
    pub index: usize,
    pub collapsed: bool,
    pub members: Vec<(String, Option<u32>)>,
}

impl AgentConversationGroup {
    fn normalized(mut self) -> Option<Self> {
        self.id = self.id.trim().to_owned();
        self.name = normalize_group_name(&self.name)?;
        if self.id.is_empty() {
            return None;
        }
        Some(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConversation {
    pub id: String,
    pub remote_session_id: Option<String>,
    pub workspace_root: String,
    pub title: String,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<SelectedAgentModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_policy: Option<PermissionPolicy>,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default)]
    pub archived_at: Option<u64>,
    #[serde(default)]
    pub pinned_at: Option<u64>,
    #[serde(default)]
    pub unread: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_order: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    #[serde(default)]
    pub cleared_at: Option<u64>,
    #[serde(default)]
    pub branch: Option<AgentConversationBranch>,
    #[serde(default)]
    pub revert_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<AgentGoal>,
    pub items: Vec<AgentItem>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub message_feedback: BTreeMap<usize, AgentMessageFeedback>,
    #[serde(default)]
    pub todos: Vec<AgentTodo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<AgentTokenUsage>,
    #[serde(default)]
    pub draft: AgentConversationDraft,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentConversationBranch {
    pub parent_id: String,
    pub parent_remote_session_id: String,
    pub parent_title: String,
    pub message_id: String,
    pub inherited_items: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentBranchVariant {
    pub conversation_id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentBranchNavigator {
    pub parent_id: String,
    pub message_id: String,
    pub variants: Vec<AgentBranchVariant>,
    pub current_index: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentFeedbackRating {
    #[default]
    Helpful,
    NeedsWork,
}

impl AgentFeedbackRating {
    pub fn key(self) -> &'static str {
        match self {
            Self::Helpful => "up",
            Self::NeedsWork => "down",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentFeedbackReason {
    Inaccurate,
    Incomplete,
    CodeIssue,
    TooVerbose,
    Other,
}

impl AgentFeedbackReason {
    pub const ALL: [Self; 5] = [
        Self::Inaccurate,
        Self::Incomplete,
        Self::CodeIssue,
        Self::TooVerbose,
        Self::Other,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Inaccurate => "inaccurate",
            Self::Incomplete => "incomplete",
            Self::CodeIssue => "code_issue",
            Self::TooVerbose => "too_verbose",
            Self::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Inaccurate => "内容不准确",
            Self::Incomplete => "步骤不完整",
            Self::CodeIssue => "代码无法运行",
            Self::TooVerbose => "回答太啰嗦",
            Self::Other => "其他问题",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentMessageFeedback {
    pub rating: AgentFeedbackRating,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<AgentFeedbackReason>,
    pub updated_at: u64,
}

impl Default for AgentMessageFeedback {
    fn default() -> Self {
        Self {
            rating: AgentFeedbackRating::Helpful,
            reason: None,
            updated_at: 0,
        }
    }
}

impl AgentMessageFeedback {
    pub fn new(rating: AgentFeedbackRating, updated_at: u64) -> Self {
        Self {
            rating,
            reason: None,
            updated_at,
        }
    }

    pub fn normalized(mut self) -> Self {
        if self.rating == AgentFeedbackRating::Helpful {
            self.reason = None;
        }
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct AgentConversationTransfer {
    title: String,
    mode: String,
    created_at: u64,
    updated_at: u64,
    archived_at: Option<u64>,
    pinned_at: Option<u64>,
    unread: bool,
    muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group_name: Option<String>,
    items: Vec<AgentItem>,
    message_feedback: BTreeMap<usize, AgentMessageFeedback>,
    todos: Vec<AgentTodo>,
    usage: Option<AgentTokenUsage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct AgentSessionPack {
    format: String,
    version: u32,
    exported_at: u64,
    sessions: Vec<AgentConversationTransfer>,
}

impl Default for AgentSessionPack {
    fn default() -> Self {
        Self {
            format: AGENT_SESSION_PACK_FORMAT.to_owned(),
            version: AGENT_SESSION_PACK_VERSION,
            exported_at: 0,
            sessions: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AgentSessionExport {
    pub encoded: String,
    pub count: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct AgentSessionImportSummary {
    pub imported: usize,
    pub renamed: usize,
    pub skipped: usize,
}

impl Default for AgentConversation {
    fn default() -> Self {
        Self {
            id: String::new(),
            remote_session_id: None,
            workspace_root: String::new(),
            title: "新对话".to_owned(),
            mode: DEFAULT_AGENT_MODE.to_owned(),
            model: None,
            permission_policy: None,
            created_at: 0,
            updated_at: 0,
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
            items: Vec::new(),
            message_feedback: BTreeMap::new(),
            todos: Vec::new(),
            usage: None,
            draft: AgentConversationDraft::default(),
        }
    }
}

impl AgentConversation {
    pub fn create(workspace_root: &str) -> Self {
        let now = unix_now();
        Self {
            id: next_conversation_id(),
            remote_session_id: None,
            workspace_root: workspace_root.to_owned(),
            title: "新对话".to_owned(),
            mode: DEFAULT_AGENT_MODE.to_owned(),
            model: None,
            permission_policy: None,
            created_at: now,
            updated_at: now,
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
            items: Vec::new(),
            message_feedback: BTreeMap::new(),
            todos: Vec::new(),
            usage: None,
            draft: AgentConversationDraft::default(),
        }
    }

    pub fn normalized(mut self) -> Self {
        self.id = self.id.trim().to_owned();
        self.title = normalize_title(&self.title);
        self.mode = normalize_agent_mode(&self.mode);
        self.model = self
            .model
            .take()
            .map(SelectedAgentModel::normalized)
            .filter(SelectedAgentModel::is_valid);
        self.draft = self.draft.normalized();
        self.remote_session_id = self
            .remote_session_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        self.archived_at = self.archived_at.filter(|timestamp| *timestamp > 0);
        self.pinned_at = self.pinned_at.filter(|timestamp| *timestamp > 0);
        self.group_id = self
            .group_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        self.revert_message_id = self
            .revert_message_id
            .map(|message_id| message_id.trim().to_owned())
            .filter(|message_id| message_id.starts_with("msg"));
        self.goal = self.goal.and_then(AgentGoal::normalized);
        for item in &mut self.items {
            match item {
                AgentItem::User { images, .. } => {
                    let mut seen = HashSet::new();
                    *images = std::mem::take(images)
                        .into_iter()
                        .filter_map(AiPromptImage::normalized)
                        .filter(|image| seen.insert(image.path.clone()))
                        .take(8)
                        .collect();
                }
                AgentItem::Assistant { streaming, .. } | AgentItem::Reasoning { streaming, .. } => {
                    *streaming = false
                }
                _ => {}
            }
        }
        if !self.items.is_empty() {
            self.cleared_at = None;
        }
        let mut shifted_feedback = None;
        if self.items.len() > MAX_AGENT_ITEMS_PER_CONVERSATION {
            let excess = self.items.len() - MAX_AGENT_ITEMS_PER_CONVERSATION;
            self.items.drain(..excess);
            shifted_feedback = Some(excess);
            if let Some(branch) = &mut self.branch {
                branch.inherited_items = branch.inherited_items.saturating_sub(excess);
            }
        }
        let shift = shifted_feedback.unwrap_or(0);
        self.message_feedback = std::mem::take(&mut self.message_feedback)
            .into_iter()
            .filter_map(|(index, feedback)| {
                let index = index.checked_sub(shift)?;
                matches!(
                    self.items.get(index),
                    Some(AgentItem::Assistant {
                        streaming: false,
                        ..
                    })
                )
                .then(|| (index, feedback.normalized()))
            })
            .collect();
        if let Some(branch) = &mut self.branch {
            branch.inherited_items = branch.inherited_items.min(self.items.len());
        }
        self
    }

    pub fn apply_prompt_title(&mut self, prompt: &str) {
        if self.title == "新对话" || self.title.is_empty() {
            self.title = title_from_prompt(prompt);
        }
    }

    pub fn effective_permission_policy(&self, default: PermissionPolicy) -> PermissionPolicy {
        self.permission_policy.unwrap_or(default)
    }

    pub fn has_retained_content(&self) -> bool {
        !self.items.is_empty()
            || !self.draft.is_empty()
            || !normalize_agent_mode(&self.mode).eq_ignore_ascii_case(DEFAULT_AGENT_MODE)
            || self.cleared_at.is_some()
            || self.branch.is_some()
            || self.revert_message_id.is_some()
    }

    pub fn is_pristine_new_conversation(&self) -> bool {
        self.remote_session_id.is_none()
            && self.title == "新对话"
            && self.items.is_empty()
            && self.draft.is_empty()
            && self.todos.is_empty()
            && self.goal.is_none()
            && self.cleared_at.is_none()
            && self.branch.is_none()
            && self.revert_message_id.is_none()
            && self.pinned_at.is_none()
            && self.archived_at.is_none()
            && self.group_id.is_none()
    }
}

pub(super) fn revert_boundary_index(items: &[AgentItem], boundary: Option<&str>) -> usize {
    let Some(boundary) = boundary.map(str::trim).filter(|id| !id.is_empty()) else {
        return items.len();
    };
    items
        .iter()
        .position(|item| {
            matches!(
                item,
                AgentItem::User {
                    message_id: Some(message_id),
                    ..
                } if message_id == boundary
            )
        })
        .or_else(|| {
            items.iter().position(|item| {
                matches!(
                    item,
                    AgentItem::User {
                        message_id: Some(message_id),
                        ..
                    } if message_id.as_str() >= boundary
                )
            })
        })
        .unwrap_or(items.len())
}

fn search_terms(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentConversationSearchLocation {
    Title,
    Draft,
    Item(usize),
    Plan(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AgentSearchSnippet {
    pub field: &'static str,
    pub preview: String,
    pub highlights: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AgentConversationSearchMatch {
    pub location: AgentConversationSearchLocation,
    pub snippet: AgentSearchSnippet,
}

fn record_matching_fields<'a>(
    matched: &mut [bool],
    terms: &[String],
    fields: impl IntoIterator<Item = &'a str>,
) -> bool {
    for field in fields {
        if matched.iter().all(|matched| *matched) {
            return true;
        }
        if field.is_empty() {
            continue;
        }
        let field = field.to_lowercase();
        for (matched, term) in matched.iter_mut().zip(terms) {
            if !*matched && field.contains(term) {
                *matched = true;
            }
        }
    }
    matched.iter().all(|matched| *matched)
}

fn conversation_matches_search(conversation: &AgentConversation, terms: &[String]) -> bool {
    let mut matched = vec![false; terms.len()];
    if record_matching_fields(
        &mut matched,
        terms,
        [
            conversation.title.as_str(),
            conversation.draft.prompt.as_str(),
        ],
    ) {
        return true;
    }
    for attachment in &conversation.draft.contexts {
        let label = attachment.search_label();
        if record_matching_fields(&mut matched, terms, std::iter::once(label.as_str())) {
            return true;
        }
    }
    for comment in &conversation.draft.comments {
        if record_matching_fields(
            &mut matched,
            terms,
            [
                comment.comment.as_str(),
                comment.preview.as_str(),
                comment.relative_path.to_string_lossy().as_ref(),
            ],
        ) {
            return true;
        }
    }
    for quote in &conversation.draft.quotes {
        if record_matching_fields(
            &mut matched,
            terms,
            [quote.text.as_str(), quote.note.as_str()],
        ) {
            return true;
        }
    }
    let visible_items = &conversation.items[..revert_boundary_index(
        &conversation.items,
        conversation.revert_message_id.as_deref(),
    )];
    for item in visible_items {
        let found = match item {
            AgentItem::User { text, context, .. } => record_matching_fields(
                &mut matched,
                terms,
                std::iter::once(text.as_str()).chain(context.iter().map(String::as_str)),
            ),
            AgentItem::Assistant { text, .. } => {
                record_matching_fields(&mut matched, terms, std::iter::once(text.as_str()))
            }
            AgentItem::Compaction {
                status,
                summary,
                error,
                ..
            } => record_matching_fields(
                &mut matched,
                terms,
                [
                    status.as_str(),
                    summary.as_str(),
                    error.as_deref().unwrap_or_default(),
                ],
            ),
            AgentItem::Reasoning { text, .. } => {
                record_matching_fields(&mut matched, terms, std::iter::once(text.as_str()))
            }
            AgentItem::Tool {
                name,
                status,
                title,
                detail,
                command,
                subtask,
                ..
            } => record_matching_fields(
                &mut matched,
                terms,
                std::iter::once(name.as_str())
                    .chain(std::iter::once(status.as_str()))
                    .chain(std::iter::once(title.as_str()))
                    .chain(std::iter::once(detail.as_deref().unwrap_or_default()))
                    .chain(std::iter::once(command.as_deref().unwrap_or_default()))
                    .chain(std::iter::once(
                        subtask
                            .as_ref()
                            .and_then(|subtask| subtask.agent.as_deref())
                            .unwrap_or_default(),
                    ))
                    .chain(std::iter::once(
                        subtask
                            .as_ref()
                            .and_then(|subtask| subtask.description.as_deref())
                            .unwrap_or_default(),
                    ))
                    .chain(std::iter::once(
                        subtask
                            .as_ref()
                            .and_then(|subtask| subtask.prompt.as_deref())
                            .unwrap_or_default(),
                    )),
            ),
            AgentItem::Error {
                message,
                model,
                provider_id,
            } => record_matching_fields(
                &mut matched,
                terms,
                [
                    message.as_str(),
                    model.as_deref().unwrap_or_default(),
                    provider_id.as_deref().unwrap_or_default(),
                ],
            ),
            AgentItem::Aborted => false,
        };
        if found {
            return true;
        }
    }
    conversation.todos.iter().any(|todo| {
        record_matching_fields(&mut matched, terms, std::iter::once(todo.content.as_str()))
    })
}

fn collapsed_search_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn search_highlights(text: &str, terms: &[String]) -> Vec<Range<usize>> {
    let lowered = text.to_lowercase();
    if lowered.len() != text.len() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    for term in terms {
        if term.is_empty() {
            continue;
        }
        let mut from = 0usize;
        while from < lowered.len() {
            let Some(offset) = lowered[from..].find(term) else {
                break;
            };
            let start = from + offset;
            let end = start + term.len();
            ranges.push(start..end);
            from = end;
        }
    }
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(previous) = merged.last_mut()
            && range.start <= previous.end
        {
            previous.end = previous.end.max(range.end);
            continue;
        }
        merged.push(range);
    }
    merged
}

fn search_snippet(
    field: &'static str,
    text: &str,
    terms: &[String],
) -> Option<(usize, AgentSearchSnippet)> {
    let collapsed = collapsed_search_text(text);
    if collapsed.is_empty() {
        return None;
    }
    let lowered = collapsed.to_lowercase();
    let matched_count = terms
        .iter()
        .filter(|term| lowered.contains(term.as_str()))
        .count();
    if matched_count == 0 {
        return None;
    }
    let first_match_char = if lowered.len() == collapsed.len() {
        terms
            .iter()
            .filter_map(|term| lowered.find(term))
            .min()
            .map(|offset| lowered[..offset].chars().count())
            .unwrap_or(0)
    } else {
        0
    };
    let total_chars = collapsed.chars().count();
    let start_char = if total_chars <= MAX_SEARCH_PREVIEW_CHARS {
        0
    } else {
        first_match_char
            .saturating_sub(24)
            .min(total_chars - MAX_SEARCH_PREVIEW_CHARS)
    };
    let body = collapsed
        .chars()
        .skip(start_char)
        .take(MAX_SEARCH_PREVIEW_CHARS)
        .collect::<String>();
    let has_prefix = start_char > 0;
    let has_suffix = start_char + MAX_SEARCH_PREVIEW_CHARS < total_chars;
    let mut preview = String::new();
    if has_prefix {
        preview.push('…');
    }
    preview.push_str(&body);
    if has_suffix {
        preview.push('…');
    }
    let highlights = search_highlights(&preview, terms);
    Some((
        matched_count,
        AgentSearchSnippet {
            field,
            preview,
            highlights,
        },
    ))
}

pub(super) fn conversation_search_match(
    conversation: &AgentConversation,
    query: &str,
) -> Option<AgentConversationSearchMatch> {
    let terms = search_terms(query);
    if terms.is_empty() || !conversation_matches_search(conversation, &terms) {
        return None;
    }
    let mut best: Option<((usize, u8), AgentConversationSearchMatch)> = None;
    let mut consider = |location: AgentConversationSearchLocation,
                        field: &'static str,
                        text: &str,
                        priority: u8| {
        let Some((matched_count, snippet)) = search_snippet(field, text, &terms) else {
            return;
        };
        let score = (matched_count, priority);
        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, AgentConversationSearchMatch { location, snippet }));
        }
    };

    consider(
        AgentConversationSearchLocation::Title,
        "标题",
        &conversation.title,
        1,
    );
    consider(
        AgentConversationSearchLocation::Draft,
        "草稿",
        &conversation.draft.prompt,
        3,
    );
    for attachment in &conversation.draft.contexts {
        let label = attachment.search_label();
        consider(
            AgentConversationSearchLocation::Draft,
            "上下文",
            label.as_str(),
            2,
        );
    }
    for comment in &conversation.draft.comments {
        let path = comment.relative_path.to_string_lossy();
        consider(
            AgentConversationSearchLocation::Draft,
            "代码批注",
            &comment.comment,
            3,
        );
        consider(
            AgentConversationSearchLocation::Draft,
            "代码批注",
            path.as_ref(),
            2,
        );
    }
    for quote in &conversation.draft.quotes {
        consider(
            AgentConversationSearchLocation::Draft,
            "对话引用",
            &quote.text,
            3,
        );
        consider(
            AgentConversationSearchLocation::Draft,
            "引用说明",
            &quote.note,
            2,
        );
    }
    let visible_items = &conversation.items[..revert_boundary_index(
        &conversation.items,
        conversation.revert_message_id.as_deref(),
    )];
    for (index, item) in visible_items.iter().enumerate() {
        let location = AgentConversationSearchLocation::Item(index);
        match item {
            AgentItem::User { text, context, .. } => {
                consider(location, "提问", text, 2);
                for context in context {
                    consider(location, "上下文", context, 2);
                }
            }
            AgentItem::Assistant { text, .. } => consider(location, "回复", text, 2),
            AgentItem::Compaction {
                status,
                summary,
                error,
                ..
            } => {
                consider(location, "压缩摘要", summary, 2);
                if status == "running" {
                    consider(location, "上下文压缩", "正在压缩上下文", 1);
                }
                if let Some(error) = error.as_deref() {
                    consider(location, "压缩错误", error, 2);
                }
            }
            AgentItem::Reasoning { text, .. } => consider(location, "思考", text, 2),
            AgentItem::Tool {
                name,
                status,
                title,
                detail,
                command,
                subtask,
                ..
            } => {
                consider(location, "工具", title, 2);
                if let Some(detail) = detail.as_deref() {
                    consider(location, "输出", detail, 2);
                }
                if let Some(command) = command.as_deref() {
                    consider(location, "命令", command, 2);
                }
                consider(location, "工具", name, 1);
                consider(location, "状态", status, 1);
                if let Some(subtask) = subtask.as_ref() {
                    if let Some(agent) = subtask.agent.as_deref() {
                        consider(location, "子 Agent", agent, 2);
                    }
                    if let Some(description) = subtask.description.as_deref() {
                        consider(location, "子任务", description, 2);
                    }
                    if let Some(prompt) = subtask.prompt.as_deref() {
                        consider(location, "子任务提示词", prompt, 1);
                    }
                }
            }
            AgentItem::Error { message, model, .. } => {
                consider(location, "错误", message, 3);
                if let Some(model) = model.as_deref() {
                    consider(location, "模型", model, 1);
                }
            }
            AgentItem::Aborted => {}
        }
    }
    for (index, todo) in conversation.todos.iter().enumerate() {
        consider(
            AgentConversationSearchLocation::Plan(index),
            "计划",
            &todo.content,
            2,
        );
    }
    best.map(|(_, matched)| matched)
}

fn remote_session_matches_search(session: &AgentSessionSummary, terms: &[String]) -> bool {
    let mut matched = vec![false; terms.len()];
    record_matching_fields(
        &mut matched,
        terms,
        [session.title.as_str(), session.id.as_str()],
    )
}

pub(super) fn remote_session_search_snippet(
    session: &AgentSessionSummary,
    query: &str,
) -> Option<AgentSearchSnippet> {
    let terms = search_terms(query);
    if terms.is_empty() || !remote_session_matches_search(session, &terms) {
        return None;
    }
    let title = search_snippet("标题", &session.title, &terms);
    let id = search_snippet("ID", &session.id, &terms);
    match (title, id) {
        (Some((title_count, title)), Some((id_count, id))) => {
            if title_count >= id_count {
                Some(title)
            } else {
                Some(id)
            }
        }
        (Some((_, title)), None) => Some(title),
        (None, Some((_, id))) => Some(id),
        (None, None) => None,
    }
}

fn compare_conversations(
    left: &AgentConversation,
    right: &AgentConversation,
) -> std::cmp::Ordering {
    right
        .pinned_at
        .is_some()
        .cmp(&left.pinned_at.is_some())
        .then_with(|| match (left.manual_order, right.manual_order) {
            (Some(left), Some(right)) => left.cmp(&right),
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        })
        .then_with(|| {
            right
                .pinned_at
                .unwrap_or(0)
                .cmp(&left.pinned_at.unwrap_or(0))
        })
        .then_with(|| right.updated_at.cmp(&left.updated_at))
        .then_with(|| right.created_at.cmp(&left.created_at))
}

pub(super) fn filter_agent_conversations<'a>(
    conversations: &'a [AgentConversation],
    query: &str,
) -> Vec<&'a AgentConversation> {
    let terms = search_terms(query);
    conversations
        .iter()
        .filter(|conversation| conversation_matches_search(conversation, &terms))
        .collect()
}

pub(super) fn filter_remote_agent_sessions<'a>(
    sessions: &'a [AgentSessionSummary],
    query: &str,
) -> Vec<&'a AgentSessionSummary> {
    let terms = search_terms(query);
    sessions
        .iter()
        .filter(|session| remote_session_matches_search(session, &terms))
        .collect()
}

fn default_keep_awake() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentSessions {
    pub version: u32,
    pub active: Option<String>,
    pub selected_model: Option<SelectedAgentModel>,
    #[serde(default)]
    pub favorite_models: Vec<SelectedAgentModel>,
    #[serde(default)]
    pub recent_models: Vec<SelectedAgentModel>,
    pub permission_policy: PermissionPolicy,
    #[serde(default)]
    pub tool_display: ToolDisplayMode,
    #[serde(default)]
    pub busy_send: BusySendBehavior,
    #[serde(default = "default_keep_awake")]
    pub keep_awake: bool,
    pub conversations: Vec<AgentConversation>,
    #[serde(default)]
    pub groups: Vec<AgentConversationGroup>,
    #[serde(default)]
    pub collapsed_workspaces: Vec<String>,
    #[serde(default)]
    pub collapsed_session_groups: Vec<String>,
    #[serde(default)]
    pub active_by_workspace: BTreeMap<String, String>,
    #[serde(default)]
    pub session_tabs: SessionTabState,
    #[serde(default)]
    pub sidebar_view: AiSidebarView,
}

impl Default for AgentSessions {
    fn default() -> Self {
        Self {
            version: AGENT_SESSIONS_VERSION,
            active: None,
            selected_model: None,
            favorite_models: Vec::new(),
            recent_models: Vec::new(),
            permission_policy: PermissionPolicy::default(),
            tool_display: ToolDisplayMode::default(),
            busy_send: BusySendBehavior::default(),
            keep_awake: true,
            conversations: Vec::new(),
            groups: Vec::new(),
            collapsed_workspaces: Vec::new(),
            collapsed_session_groups: Vec::new(),
            active_by_workspace: BTreeMap::new(),
            session_tabs: SessionTabState::default(),
            sidebar_view: AiSidebarView::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SelectedAgentModel {
    pub provider_id: String,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

impl SelectedAgentModel {
    pub fn new(provider_id: impl Into<String>, model_id: impl Into<String>) -> Self {
        Self {
            provider_id: provider_id.into(),
            model_id: model_id.into(),
            variant: None,
        }
    }

    fn normalized(mut self) -> Self {
        self.provider_id = self.provider_id.trim().to_owned();
        self.model_id = self.model_id.trim().to_owned();
        self.variant = self.variant.and_then(|variant| {
            let variant = variant.trim();
            (!variant.is_empty() && variant != "default").then(|| variant.to_owned())
        });
        self
    }

    fn is_valid(&self) -> bool {
        !self.provider_id.is_empty() && !self.model_id.is_empty()
    }
}

fn normalize_selected_models(
    models: impl IntoIterator<Item = SelectedAgentModel>,
    limit: usize,
) -> Vec<SelectedAgentModel> {
    let mut normalized = Vec::new();
    for model in models {
        let mut model = model.normalized();
        model.variant = None;
        if !model.is_valid()
            || normalized.iter().any(|existing: &SelectedAgentModel| {
                existing.provider_id == model.provider_id && existing.model_id == model.model_id
            })
        {
            continue;
        }
        normalized.push(model);
        if normalized.len() == limit {
            break;
        }
    }
    normalized
}

impl AgentSessions {
    pub fn create_conversation(&self, workspace_root: &str) -> AgentConversation {
        let mut conversation = AgentConversation::create(workspace_root);
        conversation.permission_policy = Some(self.permission_policy);
        conversation
    }

    pub fn set_conversation_permission_policy(
        &mut self,
        conversation_id: &str,
        policy: PermissionPolicy,
    ) -> bool {
        let Some(conversation) = self.find_mut(conversation_id) else {
            return false;
        };
        conversation.permission_policy = Some(policy);
        true
    }

    pub fn is_favorite_model(&self, provider_id: &str, model_id: &str) -> bool {
        self.favorite_models.iter().any(|model| {
            model.provider_id == provider_id.trim() && model.model_id == model_id.trim()
        })
    }

    pub fn toggle_favorite_model(&mut self, provider_id: &str, model_id: &str) -> bool {
        let provider_id = provider_id.trim();
        let model_id = model_id.trim();
        if provider_id.is_empty() || model_id.is_empty() {
            return false;
        }
        if let Some(index) = self
            .favorite_models
            .iter()
            .position(|model| model.provider_id == provider_id && model.model_id == model_id)
        {
            self.favorite_models.remove(index);
            false
        } else {
            self.favorite_models.insert(
                0,
                SelectedAgentModel::new(provider_id.to_owned(), model_id.to_owned()),
            );
            self.favorite_models.truncate(MAX_FAVORITE_AGENT_MODELS);
            true
        }
    }

    pub fn record_recent_model(&mut self, provider_id: &str, model_id: &str) {
        let provider_id = provider_id.trim();
        let model_id = model_id.trim();
        if provider_id.is_empty() || model_id.is_empty() {
            return;
        }
        if let Some(index) = self
            .recent_models
            .iter()
            .position(|model| model.provider_id == provider_id && model.model_id == model_id)
        {
            self.recent_models.remove(index);
        }
        self.recent_models.insert(
            0,
            SelectedAgentModel::new(provider_id.to_owned(), model_id.to_owned()),
        );
        self.recent_models.truncate(MAX_RECENT_AGENT_MODELS);
    }

    pub fn normalized(mut self) -> Self {
        self.version = AGENT_SESSIONS_VERSION;
        self.selected_model = self
            .selected_model
            .map(SelectedAgentModel::normalized)
            .filter(SelectedAgentModel::is_valid);
        self.favorite_models =
            normalize_selected_models(self.favorite_models, MAX_FAVORITE_AGENT_MODELS);
        self.recent_models = normalize_selected_models(self.recent_models, MAX_RECENT_AGENT_MODELS);
        let mut group_ids = HashSet::new();
        let mut groups = Vec::new();
        for group in self.groups.drain(..) {
            let Some(group) = group.normalized() else {
                continue;
            };
            if !group_ids.insert(group.id.clone()) {
                continue;
            }
            groups.push(group);
            if groups.len() >= MAX_AGENT_CONVERSATION_GROUPS {
                break;
            }
        }
        self.groups = groups;
        let mut seen = std::collections::HashSet::new();
        let mut conversations = Vec::new();
        for conversation in self.conversations.drain(..) {
            let mut conversation = conversation.normalized();
            if conversation
                .group_id
                .as_ref()
                .is_some_and(|group_id| !group_ids.contains(group_id))
            {
                conversation.group_id = None;
            }
            if conversation.id.is_empty()
                || !conversation.has_retained_content()
                || !seen.insert(conversation.id.clone())
            {
                continue;
            }
            conversations.push(conversation);
        }
        conversations.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.created_at.cmp(&left.created_at))
        });
        conversations.truncate(MAX_AGENT_CONVERSATIONS);
        self.conversations = conversations;
        let workspace_roots = self
            .conversations
            .iter()
            .map(|conversation| conversation.workspace_root.as_str())
            .filter(|root| !root.is_empty())
            .collect::<HashSet<_>>();
        let mut collapsed = Vec::new();
        for root in self.collapsed_workspaces.drain(..) {
            let root = root.trim().to_owned();
            if root.is_empty()
                || collapsed.iter().any(|entry| entry == &root)
                || !workspace_roots.contains(root.as_str())
            {
                continue;
            }
            collapsed.push(root);
        }
        collapsed.sort();
        self.collapsed_workspaces = collapsed;
        let mut collapsed_groups = Vec::new();
        for group_id in self.collapsed_session_groups.drain(..) {
            let group_id = group_id.trim().to_owned();
            if group_id.is_empty()
                || !group_ids.contains(&group_id)
                || collapsed_groups.iter().any(|entry| entry == &group_id)
            {
                continue;
            }
            collapsed_groups.push(group_id);
        }
        collapsed_groups.sort();
        self.collapsed_session_groups = collapsed_groups;
        let conversations_by_id = self
            .conversations
            .iter()
            .map(|conversation| {
                (
                    conversation.id.as_str(),
                    conversation.workspace_root.as_str(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        self.active_by_workspace.retain(|root, id| {
            conversations_by_id
                .get(id.as_str())
                .is_some_and(|workspace_root| *workspace_root == root.as_str())
        });
        let valid_session_ids = self
            .conversations
            .iter()
            .map(|conversation| conversation.id.clone())
            .collect::<HashSet<_>>();
        self.session_tabs.normalize(&valid_session_ids);
        self.sidebar_view = self.sidebar_view.normalized();
        if self
            .active
            .as_ref()
            .is_some_and(|active| !self.conversations.iter().any(|entry| &entry.id == active))
        {
            self.active = None;
        }
        if self.active.is_none() {
            self.active = self.conversations.first().map(|entry| entry.id.clone());
        }
        self
    }

    pub fn find(&self, id: &str) -> Option<&AgentConversation> {
        self.conversations
            .iter()
            .find(|conversation| conversation.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut AgentConversation> {
        self.conversations
            .iter_mut()
            .find(|conversation| conversation.id == id)
    }

    pub fn find_group(&self, id: &str) -> Option<&AgentConversationGroup> {
        self.groups.iter().find(|group| group.id == id)
    }

    pub fn find_group_mut(&mut self, id: &str) -> Option<&mut AgentConversationGroup> {
        self.groups.iter_mut().find(|group| group.id == id)
    }

    pub fn create_group(
        &mut self,
        name: &str,
        created_at: u64,
    ) -> Result<AgentConversationGroup, String> {
        let name = normalize_group_name(name).ok_or_else(|| "请输入分组名称".to_owned())?;
        if let Some(existing) = self
            .groups
            .iter()
            .find(|group| group.name.eq_ignore_ascii_case(&name))
        {
            return Err(format!("分组「{}」已存在", existing.name));
        }
        if self.groups.len() >= MAX_AGENT_CONVERSATION_GROUPS {
            return Err(format!(
                "最多创建 {MAX_AGENT_CONVERSATION_GROUPS} 个会话分组，请先删除不用的分组"
            ));
        }
        let group = AgentConversationGroup {
            id: next_group_id(),
            name,
            created_at: created_at.max(1),
        };
        self.groups.push(group.clone());
        Ok(group)
    }

    pub fn rename_group(&mut self, id: &str, name: &str) -> Result<String, String> {
        let name = normalize_group_name(name).ok_or_else(|| "请输入分组名称".to_owned())?;
        if let Some(existing) = self
            .groups
            .iter()
            .find(|group| group.id != id && group.name.eq_ignore_ascii_case(&name))
        {
            return Err(format!("分组「{}」已存在", existing.name));
        }
        let group = self
            .find_group_mut(id)
            .ok_or_else(|| "该分组已不存在".to_owned())?;
        group.name = name.clone();
        Ok(name)
    }

    pub fn delete_group_for_undo(&mut self, id: &str) -> Option<RemovedAgentSessionGroup> {
        let index = self.groups.iter().position(|group| group.id == id)?;
        let collapsed = self.session_group_collapsed(id);
        let group = self.groups.remove(index);
        self.collapsed_session_groups
            .retain(|group_id| group_id != id);
        let mut members = Vec::new();
        for conversation in &mut self.conversations {
            if conversation.group_id.as_deref() == Some(id) {
                conversation.group_id = None;
                members.push((conversation.id.clone(), conversation.manual_order.take()));
            }
        }
        Some(RemovedAgentSessionGroup {
            group,
            index,
            collapsed,
            members,
        })
    }

    pub fn restore_removed_group(&mut self, removed: RemovedAgentSessionGroup) -> bool {
        if self.groups.iter().any(|group| group.id == removed.group.id) {
            return false;
        }
        if self.groups.len() >= MAX_AGENT_CONVERSATION_GROUPS {
            return false;
        }
        if self
            .groups
            .iter()
            .any(|group| group.name.eq_ignore_ascii_case(&removed.group.name))
        {
            return false;
        }
        let group_id = removed.group.id.clone();
        let index = removed.index.min(self.groups.len());
        self.groups.insert(index, removed.group);
        if removed.collapsed {
            self.set_session_group_collapsed(&group_id, true);
        }
        for (conversation_id, order) in removed.members {
            if let Some(conversation) = self.find_mut(&conversation_id)
                && conversation.group_id.is_none()
            {
                conversation.group_id = Some(group_id.clone());
                conversation.manual_order = order;
            }
        }
        true
    }

    pub fn set_conversation_group(
        &mut self,
        conversation_id: &str,
        group_id: Option<&str>,
    ) -> bool {
        let group_id = group_id
            .map(str::trim)
            .filter(|group_id| !group_id.is_empty());
        if group_id.is_some_and(|group_id| self.find_group(group_id).is_none()) {
            return false;
        }
        let Some(conversation) = self.find_mut(conversation_id) else {
            return false;
        };
        if conversation.group_id.as_deref() == group_id {
            return false;
        }
        conversation.group_id = group_id.map(str::to_owned);
        conversation.manual_order = None;
        true
    }

    pub fn session_group_collapsed(&self, group_id: &str) -> bool {
        self.collapsed_session_groups
            .iter()
            .any(|entry| entry == group_id)
    }

    pub fn set_session_group_collapsed(&mut self, group_id: &str, collapsed: bool) {
        if self.find_group(group_id).is_none() {
            return;
        }
        let present = self.session_group_collapsed(group_id);
        if collapsed && !present {
            self.collapsed_session_groups.push(group_id.to_owned());
            self.collapsed_session_groups.sort();
        } else if !collapsed && present {
            self.collapsed_session_groups
                .retain(|entry| entry != group_id);
        }
    }

    pub fn rename(&mut self, id: &str, title: &str) -> Option<String> {
        if title.trim().is_empty() {
            return None;
        }
        let normalized = normalize_title(title);
        let conversation = self.find_mut(id)?;
        conversation.title = normalized.clone();
        Some(normalized)
    }

    pub fn set_archived(&mut self, id: &str, archived_at: Option<u64>) -> bool {
        let Some(conversation) = self.find_mut(id) else {
            return false;
        };
        conversation.archived_at = archived_at.filter(|timestamp| *timestamp > 0);
        true
    }

    pub fn set_pinned(&mut self, id: &str, pinned_at: Option<u64>) -> bool {
        let Some(conversation) = self.find_mut(id) else {
            return false;
        };
        let next = pinned_at.filter(|timestamp| *timestamp > 0);
        if conversation.pinned_at.is_some() != next.is_some() {
            conversation.manual_order = None;
        }
        conversation.pinned_at = next;
        true
    }

    pub fn set_unread(&mut self, id: &str, unread: bool) -> bool {
        let Some(conversation) = self.find_mut(id) else {
            return false;
        };
        conversation.unread = unread;
        true
    }

    pub fn set_muted(&mut self, id: &str, muted: bool) -> bool {
        let Some(conversation) = self.find_mut(id) else {
            return false;
        };
        conversation.muted = muted;
        true
    }

    /// 记录一次非查看状态下到达的通知：静音或正在查看时返回 false，否则把会话标为未读。
    pub fn mark_notified(&mut self, id: &str, viewing: bool) -> bool {
        let Some(conversation) = self.find_mut(id) else {
            return false;
        };
        if viewing || conversation.muted || conversation.unread {
            return false;
        }
        conversation.unread = true;
        true
    }

    fn conversation_group_ids(&self, conversation: &AgentConversation) -> Vec<String> {
        self.conversations_for(&conversation.workspace_root)
            .into_iter()
            .filter(|entry| {
                entry.archived_at.is_some() == conversation.archived_at.is_some()
                    && entry.pinned_at.is_some() == conversation.pinned_at.is_some()
                    && entry.group_id == conversation.group_id
            })
            .map(|entry| entry.id)
            .collect()
    }

    fn move_plan(&self, id: &str, delta: i32) -> Option<(Vec<String>, usize, usize)> {
        if delta == 0 {
            return None;
        }
        let conversation = self.find(id)?;
        let group = self.conversation_group_ids(conversation);
        let index = group.iter().position(|entry| entry == id)?;
        let target = index as i64 + i64::from(delta);
        if target < 0 || target >= group.len() as i64 {
            return None;
        }
        Some((group, index, target as usize))
    }

    pub fn can_move(&self, id: &str, delta: i32) -> bool {
        self.move_plan(id, delta).is_some()
    }

    pub fn move_conversation(&mut self, id: &str, delta: i32) -> bool {
        let Some((mut group, index, target)) = self.move_plan(id, delta) else {
            return false;
        };
        group.swap(index, target);
        for (order, conversation_id) in group.into_iter().enumerate() {
            if let Some(conversation) = self.find_mut(&conversation_id) {
                conversation.manual_order = Some(order as u32);
            }
        }
        true
    }

    pub fn set_revert(&mut self, id: &str, revert_message_id: Option<String>) -> bool {
        let Some(conversation) = self.find_mut(id) else {
            return false;
        };
        conversation.revert_message_id = revert_message_id
            .map(|message_id| message_id.trim().to_owned())
            .filter(|message_id| message_id.starts_with("msg"));
        true
    }

    pub fn set_goal(&mut self, id: &str, goal: Option<AgentGoal>) -> bool {
        let Some(conversation) = self.find_mut(id) else {
            return false;
        };
        conversation.goal = goal.and_then(AgentGoal::normalized);
        true
    }

    pub fn remove(&mut self, id: &str) -> Option<AgentConversation> {
        let index = self
            .conversations
            .iter()
            .position(|conversation| conversation.id == id)?;
        let removed = self.conversations.remove(index);
        self.active_by_workspace.retain(|_, active| active != id);
        self.session_tabs.close(id);
        if self.active.as_deref() == Some(id) {
            self.active = self.conversations.first().map(|entry| entry.id.clone());
        }
        Some(removed)
    }

    pub fn restore_removed(
        &mut self,
        conversation: AgentConversation,
        tab: Option<SessionTabRestore>,
        was_active: bool,
    ) {
        let id = conversation.id.clone();
        let workspace_root = conversation.workspace_root.clone();
        if let Some(existing) = self.find_mut(&id) {
            *existing = conversation;
        } else {
            self.conversations.push(conversation);
        }
        self.conversations.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.created_at.cmp(&left.created_at))
        });
        while self.conversations.len() > MAX_AGENT_CONVERSATIONS {
            let Some(index) = self.conversations.iter().rposition(|entry| entry.id != id) else {
                break;
            };
            self.conversations.remove(index);
        }
        if let Some(tab) = tab {
            self.session_tabs.restore_slot(&id, tab);
        }
        if was_active && !id.is_empty() {
            self.active = Some(id.clone());
            self.active_by_workspace.insert(workspace_root, id);
        }
    }

    pub fn clear_messages(&mut self, id: &str) -> bool {
        let now = unix_now();
        let Some(conversation) = self.find_mut(id) else {
            return false;
        };
        conversation.remote_session_id = None;
        conversation.items.clear();
        conversation.message_feedback.clear();
        conversation.todos.clear();
        conversation.draft = AgentConversationDraft::default();
        conversation.branch = None;
        conversation.revert_message_id = None;
        conversation.goal = None;
        conversation.unread = false;
        conversation.cleared_at = Some(now);
        conversation.updated_at = now;
        true
    }

    pub fn upsert(&mut self, mut conversation: AgentConversation) {
        conversation = conversation.normalized();
        if conversation.id.is_empty() || !conversation.has_retained_content() {
            return;
        }
        if let Some(existing) = self.find_mut(&conversation.id) {
            *existing = conversation;
        } else {
            self.conversations.push(conversation);
        }
        self.conversations.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.created_at.cmp(&left.created_at))
        });
        self.conversations.truncate(MAX_AGENT_CONVERSATIONS);
    }

    pub fn exportable_count_for(&self, workspace_root: &str) -> usize {
        let root = workspace_root.trim();
        if root.is_empty() {
            return 0;
        }
        self.conversations
            .iter()
            .filter(|conversation| {
                conversation.workspace_root == root
                    && (!conversation.items.is_empty() || !conversation.todos.is_empty())
            })
            .count()
    }

    pub fn export_pack(
        &self,
        workspace_root: &str,
        exported_at: u64,
    ) -> Result<AgentSessionExport, String> {
        let root = workspace_root.trim();
        if root.is_empty() {
            return Err("当前没有打开工作区，无法导出 AI 会话".to_owned());
        }
        let sessions = self
            .conversations_for(root)
            .into_iter()
            .filter(|conversation| !conversation.items.is_empty() || !conversation.todos.is_empty())
            .map(|conversation| {
                let group_name = conversation
                    .group_id
                    .as_deref()
                    .and_then(|group_id| self.find_group(group_id))
                    .map(|group| group.name.clone());
                AgentConversationTransfer {
                    title: conversation.title,
                    mode: conversation.mode,
                    created_at: conversation.created_at,
                    updated_at: conversation.updated_at,
                    archived_at: conversation.archived_at,
                    pinned_at: conversation.pinned_at,
                    unread: conversation.unread,
                    muted: conversation.muted,
                    group_name,
                    items: conversation
                        .items
                        .into_iter()
                        .map(portable_agent_item)
                        .collect(),
                    message_feedback: conversation.message_feedback,
                    todos: conversation.todos,
                    usage: conversation.usage,
                }
            })
            .collect::<Vec<_>>();
        if sessions.is_empty() {
            return Err("当前工作区没有可导出的 AI 会话".to_owned());
        }
        let count = sessions.len();
        let pack = AgentSessionPack {
            format: AGENT_SESSION_PACK_FORMAT.to_owned(),
            version: AGENT_SESSION_PACK_VERSION,
            exported_at,
            sessions,
        };
        let mut encoded = serde_json::to_string_pretty(&pack)
            .map_err(|error| format!("无法序列化 AI 会话包：{error}"))?;
        encoded.push('\n');
        validate_agent_session_pack_size(encoded.len())?;
        Ok(AgentSessionExport { encoded, count })
    }

    pub fn import_pack(
        &mut self,
        workspace_root: &str,
        encoded: &str,
    ) -> Result<AgentSessionImportSummary, String> {
        let root = workspace_root.trim();
        if root.is_empty() {
            return Err("当前没有打开工作区，无法导入 AI 会话".to_owned());
        }
        validate_agent_session_pack_size(encoded.len())?;
        let pack = serde_json::from_str::<AgentSessionPack>(encoded)
            .map_err(|error| format!("会话包不是有效的 JSON 或字段格式不正确：{error}"))?;
        if pack.format != AGENT_SESSION_PACK_FORMAT {
            return Err("不是 DevEco Code 会话包".to_owned());
        }
        if pack.version != AGENT_SESSION_PACK_VERSION {
            return Err(format!(
                "不支持的会话包版本 {}，当前仅支持版本 {}",
                pack.version, AGENT_SESSION_PACK_VERSION
            ));
        }
        if pack.sessions.is_empty() {
            return Err("会话包中没有任何会话".to_owned());
        }
        if pack.sessions.len() > MAX_AGENT_CONVERSATIONS {
            return Err(format!(
                "会话包最多包含 {MAX_AGENT_CONVERSATIONS} 个会话，当前有 {} 个",
                pack.sessions.len()
            ));
        }

        let now = unix_now();
        let total = pack.sessions.len();
        let capacity = MAX_AGENT_CONVERSATIONS.saturating_sub(self.conversations.len());
        let mut summary = AgentSessionImportSummary::default();
        if capacity == 0 {
            summary.skipped = total;
            return Ok(summary);
        }
        let mut used_titles = self
            .conversations
            .iter()
            .filter(|conversation| conversation.workspace_root == root)
            .map(|conversation| normalize_title(&conversation.title).to_lowercase())
            .collect::<HashSet<_>>();
        let mut imported = Vec::with_capacity(capacity.min(total));
        for (index, transfer) in pack.sessions.into_iter().enumerate() {
            if transfer.items.is_empty() && transfer.todos.is_empty() {
                summary.skipped += 1;
                continue;
            }
            if imported.len() >= capacity {
                summary.skipped += total.saturating_sub(index);
                break;
            }
            let base_title = normalize_title(&transfer.title);
            let title = unique_imported_conversation_title(&base_title, &used_titles);
            let group_id = transfer
                .group_name
                .as_deref()
                .and_then(normalize_group_name)
                .and_then(|name| {
                    if let Some(existing) = self
                        .groups
                        .iter()
                        .find(|group| group.name.eq_ignore_ascii_case(&name))
                    {
                        return Some(existing.id.clone());
                    }
                    if self.groups.len() >= MAX_AGENT_CONVERSATION_GROUPS {
                        return None;
                    }
                    let group = AgentConversationGroup {
                        id: next_group_id(),
                        name,
                        created_at: now.max(1),
                    };
                    let group_id = group.id.clone();
                    self.groups.push(group);
                    Some(group_id)
                });
            let conversation = AgentConversation {
                id: next_conversation_id(),
                remote_session_id: None,
                workspace_root: root.to_owned(),
                title: title.clone(),
                mode: normalize_agent_mode(&transfer.mode),
                model: None,
                permission_policy: Some(self.permission_policy),
                created_at: if transfer.created_at == 0 {
                    now
                } else {
                    transfer.created_at.min(now.max(1))
                },
                updated_at: now,
                archived_at: transfer.archived_at.filter(|timestamp| *timestamp > 0),
                pinned_at: transfer.pinned_at.filter(|timestamp| *timestamp > 0),
                unread: transfer.unread,
                muted: transfer.muted,
                manual_order: None,
                group_id,
                cleared_at: None,
                branch: None,
                revert_message_id: None,
                goal: None,
                items: transfer.items,
                message_feedback: transfer.message_feedback,
                todos: transfer.todos,
                usage: transfer.usage,
                draft: AgentConversationDraft::default(),
            }
            .normalized();
            if conversation.items.is_empty() && conversation.todos.is_empty() {
                summary.skipped += 1;
                continue;
            }
            used_titles.insert(title.to_lowercase());
            if title != base_title {
                summary.renamed += 1;
            }
            summary.imported += 1;
            imported.push(conversation);
        }
        if imported.is_empty() {
            return Ok(summary);
        }
        self.conversations.extend(imported);
        *self = self.clone().normalized();
        Ok(summary)
    }

    pub fn conversations_for(&self, workspace_root: &str) -> Vec<AgentConversation> {
        let mut conversations = self
            .conversations
            .iter()
            .filter(|conversation| conversation.workspace_root == workspace_root)
            .cloned()
            .collect::<Vec<_>>();
        conversations.sort_by(compare_conversations);
        conversations
    }

    pub fn fork_at(
        &mut self,
        parent_id: &str,
        item_index: usize,
        message_id: &str,
        forked: &AgentSessionSummary,
    ) -> Option<(AgentConversation, String)> {
        let parent = self.find(parent_id)?.clone();
        let parent_remote_session_id = parent.remote_session_id.clone()?;
        let restored_prompt = match parent.items.get(item_index)? {
            AgentItem::User {
                text,
                message_id: Some(selected_id),
                ..
            } if selected_id == message_id => text.clone(),
            _ => return None,
        };
        let now = unix_now();
        let mut conversation = AgentConversation::create(&parent.workspace_root);
        conversation.mode = if forked.agent.trim().is_empty() {
            normalize_agent_mode(&parent.mode)
        } else {
            normalize_agent_mode(&forked.agent)
        };
        conversation.model = parent.model.clone();
        conversation.permission_policy = parent.permission_policy;
        conversation.group_id = parent.group_id.clone();
        conversation.title = if forked.title.trim().is_empty() {
            format!("{} · 分支", parent.title)
        } else {
            forked.title.clone()
        };
        conversation = conversation.normalized();
        conversation.remote_session_id = Some(forked.id.clone());
        conversation.created_at = now;
        conversation.updated_at = now;
        conversation.items = parent.items[..item_index].to_vec();
        conversation.message_feedback = parent
            .message_feedback
            .into_iter()
            .filter(|(index, _)| *index < item_index)
            .collect();
        for item in &mut conversation.items {
            match item {
                AgentItem::Assistant { streaming, .. } | AgentItem::Reasoning { streaming, .. } => {
                    *streaming = false
                }
                _ => {}
            }
        }
        conversation.branch = Some(AgentConversationBranch {
            parent_id: parent.id.clone(),
            parent_remote_session_id,
            parent_title: parent.title.clone(),
            message_id: message_id.to_owned(),
            inherited_items: conversation.items.len(),
        });
        conversation = conversation.normalized();
        let id = conversation.id.clone();
        self.conversations.push(conversation.clone());
        self.active = Some(id);
        self.conversations.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.created_at.cmp(&left.created_at))
        });
        self.conversations.truncate(MAX_AGENT_CONVERSATIONS);
        Some((conversation, restored_prompt))
    }

    pub fn branch_navigator_for_message(
        &self,
        parent_id: &str,
        message_id: &str,
    ) -> Option<AgentBranchNavigator> {
        self.branch_navigator_inner(parent_id, message_id, Some(parent_id))
    }

    pub fn branch_navigator(&self, conversation_id: &str) -> Option<AgentBranchNavigator> {
        let conversation = self.find(conversation_id)?;
        let branch = conversation.branch.as_ref()?;
        self.branch_navigator_inner(&branch.parent_id, &branch.message_id, Some(conversation_id))
    }

    pub fn branch_navigator_at(
        &self,
        parent_id: &str,
        message_id: &str,
        current_id: Option<&str>,
    ) -> Option<AgentBranchNavigator> {
        self.branch_navigator_inner(parent_id, message_id, current_id)
    }

    fn branch_navigator_inner(
        &self,
        parent_id: &str,
        message_id: &str,
        current_id: Option<&str>,
    ) -> Option<AgentBranchNavigator> {
        let mut variants = Vec::new();
        if let Some(parent) = self.find(parent_id)
            && parent.items.iter().any(|item| {
                matches!(
                    item,
                    AgentItem::User {
                        message_id: Some(id),
                        ..
                    } if id == message_id
                )
            })
        {
            variants.push(AgentBranchVariant {
                conversation_id: parent.id.clone(),
                title: parent.title.clone(),
            });
        }
        let mut children = self
            .conversations
            .iter()
            .filter(|conversation| {
                conversation.branch.as_ref().is_some_and(|branch| {
                    branch.parent_id == parent_id && branch.message_id == message_id
                })
            })
            .collect::<Vec<_>>();
        children.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        variants.extend(children.into_iter().map(|conversation| AgentBranchVariant {
            conversation_id: conversation.id.clone(),
            title: conversation.title.clone(),
        }));
        if variants.len() < 2 {
            return None;
        }
        let current_index = variants
            .iter()
            .position(|variant| Some(variant.conversation_id.as_str()) == current_id)?;
        Some(AgentBranchNavigator {
            parent_id: parent_id.to_owned(),
            message_id: message_id.to_owned(),
            variants,
            current_index,
        })
    }

    pub fn latest_for(&self, workspace_root: &str) -> Option<AgentConversation> {
        self.conversations
            .iter()
            .filter(|conversation| conversation.workspace_root == workspace_root)
            .max_by_key(|conversation| conversation.updated_at)
            .cloned()
    }

    pub fn resume_for(&self, workspace_root: &str) -> Option<AgentConversation> {
        let remembered = self
            .active_by_workspace
            .get(workspace_root)
            .and_then(|id| self.find(id))
            .filter(|conversation| conversation.workspace_root == workspace_root)
            .cloned();
        remembered
            .or_else(|| {
                self.active
                    .as_deref()
                    .and_then(|id| self.find(id))
                    .filter(|conversation| conversation.workspace_root == workspace_root)
                    .cloned()
            })
            .or_else(|| self.latest_for(workspace_root))
    }

    pub fn workspace_collapsed(&self, workspace_root: &str) -> bool {
        self.collapsed_workspaces
            .iter()
            .any(|root| root == workspace_root)
    }

    pub fn set_workspace_collapsed(&mut self, workspace_root: &str, collapsed: bool) {
        let root = workspace_root.trim();
        if root.is_empty() {
            return;
        }
        let present = self.workspace_collapsed(root);
        if collapsed && !present {
            self.collapsed_workspaces.push(root.to_owned());
            self.collapsed_workspaces.sort();
        } else if !collapsed && present {
            self.collapsed_workspaces.retain(|entry| entry != root);
        }
    }

    pub fn remember_active(&mut self, workspace_root: &str, conversation_id: &str) {
        if workspace_root.is_empty() || conversation_id.is_empty() {
            return;
        }
        self.active_by_workspace
            .insert(workspace_root.to_owned(), conversation_id.to_owned());
    }

    pub fn relocate_workspace(&mut self, conversation_id: &str, workspace_root: &str) -> bool {
        let workspace_root = workspace_root.trim();
        if workspace_root.is_empty() {
            return false;
        }
        let Some(conversation) = self.find_mut(conversation_id) else {
            return false;
        };
        if conversation.workspace_root == workspace_root {
            return false;
        }
        conversation.workspace_root = workspace_root.to_owned();
        conversation.manual_order = None;
        self.active_by_workspace
            .retain(|_, active| active != conversation_id);
        if self.active.as_deref() == Some(conversation_id) {
            self.active_by_workspace
                .insert(workspace_root.to_owned(), conversation_id.to_owned());
        }
        true
    }
}

pub fn default_agent_sessions_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_AGENT_SESSIONS_PATH") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_AGENT_SESSIONS_PATH 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    let session_path = deveco_core::user_session_path()?;
    Ok(session_path.with_file_name("agent-sessions.json"))
}

pub fn load_agent_sessions(path: &Path) -> Result<Option<AgentSessions>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let text = fs::read_to_string(path)
        .map_err(|error| format!("无法读取 AI 会话 {}: {error}", path.display()))?;
    let sessions = serde_json::from_str::<AgentSessions>(&text)
        .map_err(|error| format!("无法解析 AI 会话 {}: {error}", path.display()))?;
    if sessions.version != AGENT_SESSIONS_VERSION {
        return Ok(None);
    }
    Ok(Some(sessions.normalized()))
}

pub fn save_agent_sessions(path: &Path, sessions: &AgentSessions) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("AI 会话路径无效: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("无法创建 AI 会话目录 {}: {error}", parent.display()))?;
    let mut encoded = serde_json::to_string_pretty(&sessions.clone().normalized())
        .map_err(|error| format!("无法序列化 AI 会话: {error}"))?;
    encoded.push('\n');
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".agent-sessions-{}-{nonce}-{sequence}.tmp",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|error| format!("无法创建临时 AI 会话文件 {}: {error}", temporary.display()))?;
    if let Err(error) = file
        .write_all(encoded.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&temporary);
        return Err(format!(
            "无法写入临时 AI 会话文件 {}: {error}",
            temporary.display()
        ));
    }
    drop(file);
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("无法替换 AI 会话 {}: {error}", path.display()))?;
    }
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("无法安装 AI 会话 {}: {error}", path.display())
    })
}

fn validate_agent_session_pack_size(bytes: usize) -> Result<(), String> {
    if bytes > MAX_AGENT_SESSION_PACK_BYTES {
        return Err(format!(
            "会话包超过 {} MiB 上限，请减少会话数量或缩短工具输出",
            MAX_AGENT_SESSION_PACK_BYTES / (1024 * 1024)
        ));
    }
    Ok(())
}

fn portable_agent_item(item: AgentItem) -> AgentItem {
    match item {
        AgentItem::User { text, context, .. } => AgentItem::User {
            text,
            context,
            message_id: None,
            images: Vec::new(),
        },
        AgentItem::Assistant { text, .. } => AgentItem::Assistant {
            text,
            streaming: false,
        },
        AgentItem::Compaction {
            status,
            summary,
            error,
            manual,
            expanded,
            ..
        } => AgentItem::Compaction {
            id: None,
            status,
            summary,
            error,
            manual,
            expanded,
        },
        AgentItem::Reasoning { text, .. } => AgentItem::Reasoning {
            text,
            streaming: false,
        },
        AgentItem::Tool {
            name,
            status,
            title,
            detail,
            command,
            mut subtask,
            duration_ms,
        } => {
            if let Some(subtask) = &mut subtask {
                subtask.session_id = None;
            }
            AgentItem::Tool {
                name,
                status,
                title,
                detail,
                command,
                subtask,
                duration_ms,
            }
        }
        AgentItem::Error {
            message,
            model,
            provider_id,
        } => AgentItem::Error {
            message,
            model,
            provider_id,
        },
        AgentItem::Aborted => AgentItem::Aborted,
    }
}

pub(super) fn read_agent_session_pack(path: &Path) -> Result<String, String> {
    let metadata = fs::metadata(path)
        .map_err(|error| format!("无法读取会话包 {}：{error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("不是可导入的会话包文件：{}", path.display()));
    }
    if metadata.len() > MAX_AGENT_SESSION_PACK_BYTES as u64 {
        return Err(format!(
            "会话包超过 {} MiB 上限",
            MAX_AGENT_SESSION_PACK_BYTES / (1024 * 1024)
        ));
    }
    fs::read_to_string(path).map_err(|error| format!("无法读取会话包 {}：{error}", path.display()))
}

fn unique_imported_conversation_title(base: &str, used_titles: &HashSet<String>) -> String {
    if !used_titles.contains(&base.to_lowercase()) {
        return base.to_owned();
    }
    for sequence in 2usize..=usize::MAX {
        let suffix = format!("（{sequence}）");
        let base_limit = MAX_TITLE_CHARS.saturating_sub(suffix.chars().count());
        let mut candidate = base.chars().take(base_limit).collect::<String>();
        candidate.push_str(&suffix);
        if !used_titles.contains(&candidate.to_lowercase()) {
            return candidate;
        }
    }
    base.to_owned()
}

pub(super) fn agent_session_pack_file_name(workspace_name: &str) -> String {
    let mut slug = String::new();
    for character in workspace_name.trim().chars() {
        if character.is_alphanumeric() || matches!(character, '-' | '_') {
            slug.push(character);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').chars().take(40).collect::<String>();
    if slug.is_empty() {
        "workspace-sessions.json".to_owned()
    } else {
        format!("{slug}-sessions.json")
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

pub fn title_from_prompt(prompt: &str) -> String {
    let line = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("新对话");
    let mut title = line.chars().take(MAX_TITLE_CHARS).collect::<String>();
    if line.chars().count() > MAX_TITLE_CHARS {
        title.push('…');
    }
    normalize_title(&title)
}

fn normalize_title(title: &str) -> String {
    let collapsed = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "新对话".to_owned();
    }
    if collapsed.chars().count() <= MAX_TITLE_CHARS + 1 {
        collapsed
    } else {
        let mut truncated = collapsed.chars().take(MAX_TITLE_CHARS).collect::<String>();
        truncated.push('…');
        truncated
    }
}

fn normalize_group_name(name: &str) -> Option<String> {
    let collapsed = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if collapsed.chars().count() <= MAX_GROUP_NAME_CHARS {
        Some(collapsed)
    } else {
        let mut truncated = collapsed
            .chars()
            .take(MAX_GROUP_NAME_CHARS.saturating_sub(1))
            .collect::<String>();
        truncated.push('…');
        Some(truncated)
    }
}

fn next_conversation_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    format!(
        "chat-{nanos:x}-{:x}",
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

fn next_group_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    format!(
        "group-{nanos:x}-{:x}",
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::agent_session_tabs::SessionTabOpenMode;
    use crate::app::ai_comments::AiLineComment;
    use crate::app::ai_context::{AiContextAttachment, AiTerminalContext};
    use crate::app::ai_quotes::AiQuote;

    fn temporary_directory(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = env::temp_dir().join(format!(
            "deveco-agent-sessions-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn sample_conversation(index: u64) -> AgentConversation {
        AgentConversation {
            id: format!("chat-{index}"),
            remote_session_id: Some(format!("remote-{index}")),
            workspace_root: "/tmp/workspace".to_owned(),
            title: title_from_prompt("实现 AI 工作台布局与历史会话"),
            mode: "build".to_owned(),
            model: None,
            permission_policy: None,
            created_at: index,
            updated_at: index,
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
            items: vec![
                AgentItem::User {
                    text: "实现 AI 工作台布局与历史会话".to_owned(),
                    context: Vec::new(),
                    message_id: None,
                    images: Vec::new(),
                },
                AgentItem::Assistant {
                    text: "好的，我先检查当前布局。".to_owned(),
                    streaming: true,
                },
            ],
            message_feedback: BTreeMap::new(),
            todos: vec![
                AgentTodo {
                    content: "解析会话事件".to_owned(),
                    status: deveco_agent::AgentTodoStatus::Completed,
                },
                AgentTodo {
                    content: "渲染计划面板".to_owned(),
                    status: deveco_agent::AgentTodoStatus::InProgress,
                },
            ],
            usage: None,
            draft: AgentConversationDraft::default(),
        }
    }

    #[test]
    fn title_uses_first_non_empty_prompt_line() {
        assert_eq!(
            title_from_prompt("\n  修复编辑器布局\n第二行"),
            "修复编辑器布局"
        );
        let long = "一".repeat(MAX_TITLE_CHARS + 8);
        let title = title_from_prompt(&long);
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS + 1);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn normalization_caps_items_and_clears_streaming() {
        let mut conversation = sample_conversation(1);
        conversation.items = (0..MAX_AGENT_ITEMS_PER_CONVERSATION + 5)
            .map(|index| AgentItem::User {
                text: format!("message {index}"),
                context: Vec::new(),
                message_id: None,
                images: Vec::new(),
            })
            .collect();
        conversation.items.push(AgentItem::Assistant {
            text: "tail".to_owned(),
            streaming: true,
        });
        let normalized = conversation.normalized();
        assert_eq!(normalized.items.len(), MAX_AGENT_ITEMS_PER_CONVERSATION);
        assert!(matches!(
            normalized.items.last(),
            Some(AgentItem::Assistant {
                streaming: false,
                ..
            })
        ));
    }

    #[test]
    fn normalization_keeps_feedback_aligned_after_trimming_old_items() {
        let mut conversation = sample_conversation(1);
        conversation.items = (0..MAX_AGENT_ITEMS_PER_CONVERSATION + 2)
            .map(|index| AgentItem::User {
                text: format!("message {index}"),
                context: Vec::new(),
                message_id: None,
                images: Vec::new(),
            })
            .chain(std::iter::once(AgentItem::Assistant {
                text: "tail reply".to_owned(),
                streaming: false,
            }))
            .collect();
        let old_index = MAX_AGENT_ITEMS_PER_CONVERSATION + 2;
        conversation.message_feedback.insert(
            old_index,
            AgentMessageFeedback {
                rating: AgentFeedbackRating::NeedsWork,
                reason: Some(AgentFeedbackReason::CodeIssue),
                updated_at: 42,
            },
        );
        conversation.message_feedback.insert(
            1,
            AgentMessageFeedback::new(AgentFeedbackRating::Helpful, 7),
        );
        let normalized = conversation.normalized();
        assert_eq!(normalized.items.len(), MAX_AGENT_ITEMS_PER_CONVERSATION);
        assert_eq!(
            normalized
                .message_feedback
                .get(&(MAX_AGENT_ITEMS_PER_CONVERSATION - 1))
                .and_then(|feedback| feedback.reason),
            Some(AgentFeedbackReason::CodeIssue)
        );
        assert!(!normalized.message_feedback.contains_key(&1));
    }

    #[test]
    fn normalization_clears_reasoning_streaming_and_search_finds_it() {
        let mut conversation = sample_conversation(7);
        conversation.items = vec![AgentItem::Reasoning {
            text: "先验证事件乱序再处理边界".to_owned(),
            streaming: true,
        }];
        let normalized = conversation.normalized();
        assert_eq!(
            normalized.items,
            vec![AgentItem::Reasoning {
                text: "先验证事件乱序再处理边界".to_owned(),
                streaming: false,
            }]
        );
        let found = conversation_search_match(&normalized, "事件乱序").unwrap();
        assert_eq!(found.location, AgentConversationSearchLocation::Item(0));
        assert_eq!(found.snippet.field, "思考");
        assert!(found.snippet.preview.contains("事件乱序"));
    }

    #[test]
    fn normalization_keeps_newest_conversations_and_drops_empty_ones() {
        let mut sessions = AgentSessions::default();
        for index in 1..=(MAX_AGENT_CONVERSATIONS as u64 + 10) {
            sessions.conversations.push(sample_conversation(index));
        }
        sessions.conversations.push(AgentConversation {
            id: "empty".to_owned(),
            items: Vec::new(),
            ..sample_conversation(9999)
        });
        sessions.active = Some("empty".to_owned());
        let normalized = sessions.clone().normalized();
        assert_eq!(normalized.conversations.len(), MAX_AGENT_CONVERSATIONS);
        assert!(
            normalized
                .conversations
                .iter()
                .all(|conversation| conversation.id != "empty")
        );
        assert_eq!(
            normalized
                .conversations
                .first()
                .map(|entry| entry.id.clone()),
            Some(format!("chat-{}", MAX_AGENT_CONVERSATIONS as u64 + 10))
        );
        assert_eq!(
            normalized.active.as_deref(),
            normalized
                .conversations
                .first()
                .map(|entry| entry.id.as_str())
        );
    }

    #[test]
    fn round_trip_persists_conversations_and_active_session() {
        let directory = temporary_directory("round-trip");
        let path = directory.join("agent-sessions.json");
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        sessions.upsert(sample_conversation(2));
        assert_eq!(
            sessions.rename("chat-1", "持久化的会话名称"),
            Some("持久化的会话名称".to_owned())
        );
        sessions.active = Some("chat-1".to_owned());
        let mut selected_model = SelectedAgentModel::new("deveco", "GLM-5.3");
        selected_model.variant = Some("high".to_owned());
        sessions.selected_model = Some(selected_model);
        sessions.favorite_models = vec![
            SelectedAgentModel::new("deveco", "GLM-5.3"),
            SelectedAgentModel::new("alibaba-cn", "qwen3-coder-plus"),
        ];
        sessions.recent_models = vec![
            SelectedAgentModel::new("anthropic", "claude-sonnet-4-5"),
            SelectedAgentModel::new("deveco", "deepseek-v4-flash"),
        ];
        let mut first_model = SelectedAgentModel::new("deveco", "GLM-5.3");
        first_model.variant = Some("high".to_owned());
        sessions.find_mut("chat-1").unwrap().model = Some(first_model.clone());
        sessions
            .find_mut("chat-1")
            .unwrap()
            .message_feedback
            .insert(
                1,
                AgentMessageFeedback {
                    rating: AgentFeedbackRating::NeedsWork,
                    reason: Some(AgentFeedbackReason::Inaccurate),
                    updated_at: 77,
                },
            );
        let mut second_model = SelectedAgentModel::new("alibaba-cn", "qwen3-coder-plus");
        second_model.variant = Some("low".to_owned());
        sessions.find_mut("chat-2").unwrap().model = Some(second_model.clone());
        sessions.permission_policy = PermissionPolicy::FullAccess;
        save_agent_sessions(&path, &sessions).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.active.as_deref(), Some("chat-1"));
        let selected_model = loaded.selected_model.as_ref().unwrap();
        assert_eq!(selected_model.provider_id, "deveco");
        assert_eq!(selected_model.model_id, "GLM-5.3");
        assert_eq!(selected_model.variant.as_deref(), Some("high"));
        assert_eq!(
            loaded.favorite_models,
            vec![
                SelectedAgentModel::new("deveco", "GLM-5.3"),
                SelectedAgentModel::new("alibaba-cn", "qwen3-coder-plus"),
            ]
        );
        assert_eq!(
            loaded.recent_models,
            vec![
                SelectedAgentModel::new("anthropic", "claude-sonnet-4-5"),
                SelectedAgentModel::new("deveco", "deepseek-v4-flash"),
            ]
        );
        assert_eq!(loaded.permission_policy, PermissionPolicy::FullAccess);
        assert_eq!(loaded.conversations.len(), 2);
        let first = loaded.find("chat-1").unwrap();
        assert_eq!(first.title, "持久化的会话名称");
        assert_eq!(first.model.as_ref(), Some(&first_model));
        assert_eq!(first.remote_session_id.as_deref(), Some("remote-1"));
        assert_eq!(first.items.len(), 2);
        assert_eq!(
            first
                .message_feedback
                .get(&1)
                .and_then(|feedback| feedback.reason),
            Some(AgentFeedbackReason::Inaccurate)
        );
        assert_eq!(first.todos.len(), 2);
        let second = loaded.find("chat-2").unwrap();
        assert_eq!(second.model.as_ref(), Some(&second_model));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn permission_policy_defaults_for_legacy_files_and_unknown_values() {
        let directory = temporary_directory("permission-policy");
        let path = directory.join("agent-sessions.json");
        fs::write(&path, format!("{{\"version\":{AGENT_SESSIONS_VERSION}}}")).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.permission_policy, PermissionPolicy::RequestApproval);

        fs::write(
            &path,
            format!(
                "{{\"version\":{AGENT_SESSIONS_VERSION},\"permission_policy\":\"future_mode\"}}"
            ),
        )
        .unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.permission_policy, PermissionPolicy::RequestApproval);

        let sessions = AgentSessions {
            permission_policy: PermissionPolicy::SmartApproval,
            ..AgentSessions::default()
        };
        save_agent_sessions(&path, &sessions).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.permission_policy, PermissionPolicy::SmartApproval);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn conversation_permission_policy_round_trips_and_falls_back_to_default() {
        let directory = temporary_directory("conversation-permission");
        let path = directory.join("agent-sessions.json");
        let mut sessions = AgentSessions {
            permission_policy: PermissionPolicy::SmartApproval,
            ..AgentSessions::default()
        };
        let mut full = sample_conversation(1);
        full.id = "chat-full".to_owned();
        full.permission_policy = Some(PermissionPolicy::FullAccess);
        let mut strict = sample_conversation(2);
        strict.id = "chat-strict".to_owned();
        strict.permission_policy = Some(PermissionPolicy::RequestApproval);
        let mut legacy = sample_conversation(3);
        legacy.id = "chat-legacy".to_owned();
        legacy.permission_policy = None;
        sessions.conversations = vec![full, strict, legacy];
        save_agent_sessions(&path, &sessions).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(
            loaded.find("chat-full").unwrap().permission_policy,
            Some(PermissionPolicy::FullAccess)
        );
        assert_eq!(
            loaded.find("chat-strict").unwrap().permission_policy,
            Some(PermissionPolicy::RequestApproval)
        );
        let legacy = loaded.find("chat-legacy").unwrap();
        assert_eq!(legacy.permission_policy, None);
        assert_eq!(
            legacy.effective_permission_policy(loaded.permission_policy),
            PermissionPolicy::SmartApproval
        );

        fs::write(
            &path,
            format!(
                "{{\"version\":{AGENT_SESSIONS_VERSION},\"permission_policy\":\"full_access\",\"conversations\":[{{\"id\":\"chat-old\",\"workspace_root\":\"/tmp/workspace\",\"title\":\"旧会话\",\"items\":[{{\"kind\":\"assistant\",\"text\":\"ok\",\"streaming\":false}}]}}]}}"
            ),
        )
        .unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        let old = loaded.find("chat-old").unwrap();
        assert_eq!(old.permission_policy, None);
        assert_eq!(
            old.effective_permission_policy(loaded.permission_policy),
            PermissionPolicy::FullAccess
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn updating_conversation_permission_keeps_default_and_other_sessions_unchanged() {
        let mut sessions = AgentSessions {
            permission_policy: PermissionPolicy::SmartApproval,
            ..AgentSessions::default()
        };
        let mut full = sample_conversation(1);
        full.id = "chat-full".to_owned();
        full.permission_policy = Some(PermissionPolicy::FullAccess);
        let mut strict = sample_conversation(2);
        strict.id = "chat-strict".to_owned();
        let mut legacy = sample_conversation(3);
        legacy.id = "chat-legacy".to_owned();
        sessions.conversations = vec![full, strict, legacy];

        assert!(
            sessions.set_conversation_permission_policy(
                "chat-strict",
                PermissionPolicy::RequestApproval
            )
        );
        assert_eq!(sessions.permission_policy, PermissionPolicy::SmartApproval);
        assert_eq!(
            sessions.find("chat-full").unwrap().permission_policy,
            Some(PermissionPolicy::FullAccess)
        );
        assert_eq!(
            sessions.find("chat-strict").unwrap().permission_policy,
            Some(PermissionPolicy::RequestApproval)
        );
        let legacy = sessions.find("chat-legacy").unwrap();
        assert_eq!(legacy.permission_policy, None);
        assert_eq!(
            legacy.effective_permission_policy(sessions.permission_policy),
            PermissionPolicy::SmartApproval
        );
        assert!(
            !sessions.set_conversation_permission_policy("missing", PermissionPolicy::FullAccess)
        );
        assert_eq!(sessions.permission_policy, PermissionPolicy::SmartApproval);
    }

    #[test]
    fn created_conversations_snapshot_the_current_default_permission_policy() {
        let mut sessions = AgentSessions {
            permission_policy: PermissionPolicy::SmartApproval,
            ..AgentSessions::default()
        };
        let smart = sessions.create_conversation("/tmp/workspace");
        assert_eq!(
            smart.permission_policy,
            Some(PermissionPolicy::SmartApproval)
        );

        sessions.permission_policy = PermissionPolicy::FullAccess;
        assert_eq!(
            smart.effective_permission_policy(sessions.permission_policy),
            PermissionPolicy::SmartApproval
        );
        assert_eq!(
            sessions
                .create_conversation("/tmp/workspace")
                .permission_policy,
            Some(PermissionPolicy::FullAccess)
        );
    }

    #[test]
    fn conversation_flow_preferences_default_for_legacy_files_and_round_trip() {
        let directory = temporary_directory("conversation-flow");
        let path = directory.join("agent-sessions.json");
        fs::write(&path, format!("{{\"version\":{AGENT_SESSIONS_VERSION}}}")).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.tool_display, ToolDisplayMode::Detailed);
        assert_eq!(loaded.busy_send, BusySendBehavior::Queue);
        assert!(loaded.keep_awake);

        fs::write(
            &path,
            format!(
                "{{\"version\":{AGENT_SESSIONS_VERSION},\"tool_display\":\"future_mode\",\"busy_send\":\"future_mode\"}}"
            ),
        )
        .unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.tool_display, ToolDisplayMode::Detailed);
        assert_eq!(loaded.busy_send, BusySendBehavior::Queue);
        assert!(loaded.keep_awake);

        let sessions = AgentSessions {
            tool_display: ToolDisplayMode::Compact,
            busy_send: BusySendBehavior::Immediate,
            keep_awake: false,
            ..AgentSessions::default()
        };
        save_agent_sessions(&path, &sessions).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.tool_display, ToolDisplayMode::Compact);
        assert_eq!(loaded.busy_send, BusySendBehavior::Immediate);
        assert!(!loaded.keep_awake);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn draft_only_conversations_round_trip_prompt_and_context_metadata() {
        let directory = temporary_directory("draft-round-trip");
        let path = directory.join("agent-sessions.json");
        let mut sessions = AgentSessions::default();
        let mut conversation = sample_conversation(3);
        conversation.items.clear();
        conversation.todos.clear();
        conversation.cleared_at = None;
        conversation.draft = AgentConversationDraft {
            prompt: "解释这段选区，\n但先不要修改".to_owned(),
            contexts: vec![
                AiContextAttachment::file(PathBuf::from("src/lib.rs")),
                AiContextAttachment::selection(PathBuf::from("src/lib.rs"), 5..20),
            ],
            comments: vec![AiLineComment {
                id: 7,
                relative_path: PathBuf::from("src/lib.rs"),
                start_line: 8,
                end_line: 12,
                preview: "fn parse() {\n    input.len()\n}".to_owned(),
                comment: "空输入会走到哪里？".to_owned(),
            }],
            quotes: vec![AiQuote {
                source: crate::app::ai_quotes::AiQuoteSource::Conversation,
                text: "保留这段原始回复\n不要擅自改写".to_owned(),
                note: "只改第二行".to_owned(),
            }],
        };
        sessions.upsert(conversation);
        sessions.active = Some("chat-3".to_owned());

        save_agent_sessions(&path, &sessions).unwrap();
        let encoded = fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        let stored_draft = &value["conversations"][0]["draft"];
        assert_eq!(stored_draft["prompt"], "解释这段选区，\n但先不要修改");
        assert_eq!(stored_draft["contexts"].as_array().unwrap().len(), 2);
        assert!(stored_draft["contexts"][0].get("text").is_none());
        assert_eq!(stored_draft["comments"][0]["comment"], "空输入会走到哪里？");
        assert_eq!(stored_draft["comments"][0]["start_line"], 8);
        assert_eq!(
            stored_draft["quotes"][0]["text"],
            "保留这段原始回复\n不要擅自改写"
        );
        assert_eq!(stored_draft["quotes"][0]["note"], "只改第二行");

        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        let restored = loaded.find("chat-3").unwrap();
        assert!(restored.items.is_empty());
        assert_eq!(restored.draft.prompt, "解释这段选区，\n但先不要修改");
        assert_eq!(
            restored.draft.contexts,
            vec![
                AiContextAttachment::file(PathBuf::from("src/lib.rs")),
                AiContextAttachment::selection(PathBuf::from("src/lib.rs"), 5..20),
            ]
        );
        assert_eq!(
            restored.draft.comments[0].path_and_lines(),
            format!("{}:L8–L12", Path::new("src").join("lib.rs").display())
        );
        assert_eq!(restored.draft.comments[0].comment, "空输入会走到哪里？");
        assert_eq!(
            restored.draft.quotes[0].text,
            "保留这段原始回复\n不要擅自改写"
        );
        assert_eq!(restored.draft.quotes[0].note, "只改第二行");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn terminal_context_draft_round_trips_with_its_captured_output() {
        let directory = temporary_directory("terminal-draft-round-trip");
        let path = directory.join("agent-sessions.json");
        let mut sessions = AgentSessions::default();
        let mut conversation = sample_conversation(5);
        conversation.items.clear();
        conversation.todos.clear();
        conversation.cleared_at = None;
        let terminal = AiContextAttachment::terminal(AiTerminalContext {
            title: "构建日志".to_owned(),
            text: "cargo test\nerror: failed".to_owned(),
            selected: true,
            truncated: false,
        });
        conversation.draft = AgentConversationDraft {
            prompt: "分析构建失败".to_owned(),
            contexts: vec![terminal.clone()],
            comments: Vec::new(),
            quotes: Vec::new(),
        };
        sessions.upsert(conversation);
        sessions.active = Some("chat-5".to_owned());

        save_agent_sessions(&path, &sessions).unwrap();
        let encoded = fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        let stored = &value["conversations"][0]["draft"]["contexts"][0];
        assert_eq!(stored["kind"], "terminal");
        assert!(stored.get("relative_path").is_none());
        assert_eq!(stored["terminal"]["title"], "构建日志");
        assert_eq!(stored["terminal"]["text"], "cargo test\nerror: failed");
        assert_eq!(stored["terminal"]["selected"], true);

        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        let restored = loaded.find("chat-5").unwrap();
        assert_eq!(restored.draft.contexts, vec![terminal]);
        let matched = conversation_search_match(restored, "构建日志").unwrap();
        assert_eq!(matched.snippet.field, "上下文");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn legacy_conversations_without_draft_load_with_an_empty_draft() {
        let legacy = r#"{
            "id": "chat-legacy",
            "workspace_root": "/tmp/workspace",
            "title": "旧会话",
            "created_at": 1,
            "updated_at": 2,
            "items": [{"kind": "user", "text": "你好"}],
            "todos": []
        }"#;
        let conversation: AgentConversation = serde_json::from_str(legacy).unwrap();
        assert!(conversation.draft.is_empty());
        assert!(conversation.has_retained_content());
    }

    #[test]
    fn normalization_retains_draft_only_conversations_and_sanitizes_them() {
        let mut conversation = sample_conversation(4);
        conversation.items.clear();
        conversation.todos.clear();
        conversation.cleared_at = None;
        conversation.draft = AgentConversationDraft {
            prompt: "  继续检查缓存逻辑  ".to_owned(),
            contexts: vec![
                AiContextAttachment::file(PathBuf::from("../outside.rs")),
                AiContextAttachment::file(PathBuf::from("src/cache.rs")),
            ],
            comments: Vec::new(),
            quotes: Vec::new(),
        };

        let normalized = conversation.clone().normalized();
        assert!(normalized.has_retained_content());
        assert_eq!(normalized.draft.prompt, "  继续检查缓存逻辑  ");
        assert_eq!(
            normalized.draft.contexts,
            vec![AiContextAttachment::file(PathBuf::from("src/cache.rs"))]
        );

        let mut sessions = AgentSessions::default();
        sessions.upsert(conversation);
        assert!(sessions.find("chat-4").is_some());
    }

    #[test]
    fn non_default_mode_conversations_are_retained_without_draft_or_items() {
        let mut conversation = sample_conversation(7);
        conversation.items.clear();
        conversation.todos.clear();
        conversation.remote_session_id = None;
        conversation.draft = AgentConversationDraft::default();
        conversation.mode = DEFAULT_AGENT_MODE.to_owned();
        assert!(!conversation.has_retained_content());

        conversation.mode = "goal".to_owned();
        assert!(conversation.has_retained_content());

        let mut sessions = AgentSessions::default();
        sessions.upsert(conversation);
        assert!(sessions.find("chat-7").is_some());
    }

    #[test]
    fn searches_unsent_draft_prompts_and_context_paths() {
        let mut conversation = sample_conversation(6);
        conversation.title = "整理接口".to_owned();
        conversation.items.clear();
        conversation.todos.clear();
        conversation.draft = AgentConversationDraft {
            prompt: "检查缓存失效逻辑".to_owned(),
            contexts: vec![AiContextAttachment::file(PathBuf::from("src/cache.rs"))],
            comments: Vec::new(),
            quotes: Vec::new(),
        };

        let prompt_match = conversation_search_match(&conversation, "缓存失效").unwrap();
        assert_eq!(
            prompt_match.location,
            AgentConversationSearchLocation::Draft
        );
        assert_eq!(prompt_match.snippet.field, "草稿");

        let context_match = conversation_search_match(&conversation, "cache.rs").unwrap();
        assert_eq!(
            context_match.location,
            AgentConversationSearchLocation::Draft
        );
        assert_eq!(context_match.snippet.field, "上下文");
        assert_eq!(
            filter_agent_conversations(&[conversation], "缓存失效").len(),
            1
        );
    }

    #[test]
    fn filters_conversations_by_workspace() {
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        let mut other = sample_conversation(5);
        other.workspace_root = "/tmp/other".to_owned();
        sessions.upsert(other);
        assert_eq!(sessions.conversations_for("/tmp/workspace").len(), 1);
        assert_eq!(
            sessions
                .latest_for("/tmp/other")
                .map(|conversation| conversation.id),
            Some("chat-5".to_owned())
        );
    }

    #[test]
    fn resumes_the_active_conversation_for_the_requested_workspace() {
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        sessions.upsert(sample_conversation(2));
        sessions.active = Some("chat-1".to_owned());

        assert_eq!(
            sessions
                .resume_for("/tmp/workspace")
                .map(|conversation| conversation.id),
            Some("chat-1".to_owned())
        );
    }

    #[test]
    fn resume_falls_back_when_the_active_conversation_is_in_another_workspace() {
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        let mut other = sample_conversation(5);
        other.workspace_root = "/tmp/other".to_owned();
        sessions.upsert(other);
        sessions.active = Some("chat-5".to_owned());

        assert_eq!(
            sessions
                .resume_for("/tmp/workspace")
                .map(|conversation| conversation.id),
            Some("chat-1".to_owned())
        );
    }

    #[test]
    fn resume_falls_back_to_the_latest_conversation_without_an_active_entry() {
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        sessions.upsert(sample_conversation(2));
        sessions.active = None;

        assert_eq!(
            sessions
                .resume_for("/tmp/workspace")
                .map(|conversation| conversation.id),
            Some("chat-2".to_owned())
        );
    }

    #[test]
    fn searches_conversation_titles_and_messages() {
        let mut conversations = vec![sample_conversation(1), sample_conversation(2)];
        conversations[0].title = "修复编辑器焦点".to_owned();
        conversations[1].title = "实现会话搜索".to_owned();
        conversations[1].items = vec![
            AgentItem::User {
                text: "检查 billing service".to_owned(),
                context: vec!["src/billing.rs".to_owned()],
                message_id: None,
                images: Vec::new(),
            },
            AgentItem::Assistant {
                text: "已定位 TokenStream 解析问题".to_owned(),
                streaming: false,
            },
        ];

        let matching_ids = |query: &str| {
            filter_agent_conversations(&conversations, query)
                .into_iter()
                .map(|conversation| conversation.id.as_str())
                .collect::<Vec<_>>()
        };

        assert_eq!(matching_ids("编辑器焦点"), vec!["chat-1"]);
        assert_eq!(matching_ids("BILLING"), vec!["chat-2"]);
        assert_eq!(matching_ids("src/billing.rs"), vec!["chat-2"]);
        assert_eq!(matching_ids("tokenstream"), vec!["chat-2"]);
        assert_eq!(matching_ids("   "), vec!["chat-1", "chat-2"]);
        assert_eq!(matching_ids("会话 tokenstream"), vec!["chat-2"]);
        assert_eq!(matching_ids("会话 billing.rs"), vec!["chat-2"]);
        assert!(matching_ids("会话 不存在").is_empty());
    }

    #[test]
    fn searches_tool_output_errors_and_plans() {
        let mut conversations = vec![sample_conversation(1), sample_conversation(2)];
        conversations[0].items = vec![AgentItem::Tool {
            name: "bash".to_owned(),
            status: "failed".to_owned(),
            title: "运行构建".to_owned(),
            detail: Some("CMake configure failed".to_owned()),
            command: Some("cmake --preset debug".to_owned()),
            subtask: None,
            duration_ms: None,
        }];
        conversations[1].items = vec![AgentItem::Error {
            message: "Provider rejected credentials".to_owned(),
            model: Some("GLM-5.3".to_owned()),
            provider_id: None,
        }];
        conversations[1].todos = vec![AgentTodo {
            content: "验证离屏渲染".to_owned(),
            status: deveco_agent::AgentTodoStatus::Pending,
        }];

        let matching_ids = |query: &str| {
            filter_agent_conversations(&conversations, query)
                .into_iter()
                .map(|conversation| conversation.id.as_str())
                .collect::<Vec<_>>()
        };

        assert_eq!(matching_ids("cmake configure"), vec!["chat-1"]);
        assert_eq!(matching_ids("cmake --preset"), vec!["chat-1"]);
        assert_eq!(matching_ids("failed bash"), vec!["chat-1"]);
        assert_eq!(matching_ids("credentials glm-5.3"), vec!["chat-2"]);
        assert_eq!(matching_ids("离屏渲染"), vec!["chat-2"]);
    }

    #[test]
    fn search_matches_identify_the_matching_view_and_highlight_the_excerpt() {
        let mut conversation = sample_conversation(7);
        conversation.title = "修复编辑器焦点".to_owned();
        conversation.items = vec![
            AgentItem::Tool {
                name: "bash".to_owned(),
                status: "failed".to_owned(),
                title: "运行构建".to_owned(),
                detail: Some(format!("{}CMake configure failed", "log ".repeat(30))),
                command: Some("cmake --preset debug".to_owned()),
                subtask: None,
                duration_ms: None,
            },
            AgentItem::User {
                text: "检查会话语义".to_owned(),
                context: vec!["src/session.rs".to_owned()],
                message_id: None,
                images: Vec::new(),
            },
            AgentItem::Assistant {
                text: "已定位 TokenStream 解析问题".to_owned(),
                streaming: false,
            },
        ];
        conversation.todos = vec![AgentTodo {
            content: "验证离屏渲染".to_owned(),
            status: deveco_agent::AgentTodoStatus::Pending,
        }];

        let title = conversation_search_match(&conversation, "编辑器焦点").unwrap();
        assert_eq!(title.location, AgentConversationSearchLocation::Title);
        assert_eq!(title.snippet.field, "标题");

        let output = conversation_search_match(&conversation, "cmake configure").unwrap();
        assert_eq!(output.location, AgentConversationSearchLocation::Item(0));
        assert_eq!(output.snippet.field, "输出");
        assert!(output.snippet.preview.starts_with('…'));
        assert!(
            output
                .snippet
                .highlights
                .iter()
                .any(|range| output.snippet.preview[range.clone()].contains("CMake"))
        );

        let cross_field = conversation_search_match(&conversation, "会话 tokenstream").unwrap();
        assert_eq!(
            cross_field.location,
            AgentConversationSearchLocation::Item(1)
        );
        assert!(
            cross_field
                .snippet
                .highlights
                .iter()
                .any(|range| &cross_field.snippet.preview[range.clone()] == "会话")
        );
        let reply = conversation_search_match(&conversation, "tokenstream").unwrap();
        assert_eq!(reply.location, AgentConversationSearchLocation::Item(2));
        assert!(
            reply
                .snippet
                .highlights
                .iter()
                .any(|range| &reply.snippet.preview[range.clone()] == "TokenStream")
        );

        let plan = conversation_search_match(&conversation, "离屏渲染").unwrap();
        assert_eq!(plan.location, AgentConversationSearchLocation::Plan(0));
        assert_eq!(plan.snippet.field, "计划");
        assert!(conversation_search_match(&conversation, "不存在").is_none());
        assert!(conversation_search_match(&conversation, "   ").is_none());
    }

    #[test]
    fn remote_search_excerpts_explain_title_and_identifier_matches() {
        let session = AgentSessionSummary {
            id: "ses_alpha".to_owned(),
            title: "优化工作台".to_owned(),
            agent: "build".to_owned(),
            updated_at: 1,
            goal: None,
        };
        let title = remote_session_search_snippet(&session, "工作台").unwrap();
        assert_eq!(title.field, "标题");
        assert_eq!(title.preview, "优化工作台");
        assert_eq!(&title.preview[title.highlights[0].clone()], "工作台");

        let id = remote_session_search_snippet(&session, "SES_ALPHA").unwrap();
        assert_eq!(id.field, "ID");
        assert_eq!(&id.preview[id.highlights[0].clone()], "ses_alpha");
        assert!(remote_session_search_snippet(&session, "不存在").is_none());
    }

    #[test]
    fn filters_remote_sessions_by_title_or_id() {
        let sessions = vec![
            AgentSessionSummary {
                id: "ses_alpha".to_owned(),
                title: "优化工作台".to_owned(),
                agent: "build".to_owned(),
                updated_at: 1,
                goal: None,
            },
            AgentSessionSummary {
                id: "ses_beta".to_owned(),
                title: "排查构建缓存".to_owned(),
                agent: "build".to_owned(),
                updated_at: 2,
                goal: None,
            },
        ];

        assert_eq!(
            filter_remote_agent_sessions(&sessions, "工作台")
                .into_iter()
                .map(|session| session.id.as_str())
                .collect::<Vec<_>>(),
            vec!["ses_alpha"]
        );
        assert_eq!(
            filter_remote_agent_sessions(&sessions, "SES_BETA")
                .into_iter()
                .map(|session| session.id.as_str())
                .collect::<Vec<_>>(),
            vec!["ses_beta"]
        );
        assert_eq!(filter_remote_agent_sessions(&sessions, "").len(), 2);
        assert!(filter_remote_agent_sessions(&sessions, "不存在").is_empty());
    }

    #[test]
    fn normalization_drops_incomplete_model_preference() {
        let sessions = AgentSessions {
            selected_model: Some(SelectedAgentModel::new("deveco", "  ")),
            ..AgentSessions::default()
        };
        assert_eq!(sessions.normalized().selected_model, None);
    }

    #[test]
    fn normalization_clears_default_variant_marker() {
        let mut selected_model = SelectedAgentModel::new("deveco", "GLM-5.3");
        selected_model.variant = Some(" default ".to_owned());
        let sessions = AgentSessions {
            selected_model: Some(selected_model),
            ..AgentSessions::default()
        };
        assert_eq!(
            sessions
                .normalized()
                .selected_model
                .and_then(|model| model.variant),
            None
        );
    }

    #[test]
    fn conversation_model_preferences_normalize_and_accept_legacy_records() {
        let mut conversation = sample_conversation(1);
        conversation.model = Some(SelectedAgentModel::new(" deveco ", " GLM-5.3 "));
        conversation.model.as_mut().unwrap().variant = Some(" default ".to_owned());
        let normalized = conversation.normalized();
        let model = normalized.model.as_ref().unwrap();
        assert_eq!(model.provider_id, "deveco");
        assert_eq!(model.model_id, "GLM-5.3");
        assert_eq!(model.variant, None);

        let mut invalid = sample_conversation(2);
        invalid.model = Some(SelectedAgentModel::new("deveco", "  "));
        assert_eq!(invalid.normalized().model, None);

        let mut current = sample_conversation(3);
        current.model = Some(SelectedAgentModel::new("deveco", "GLM-5.3"));
        let mut encoded = serde_json::to_value(current).unwrap();
        assert!(encoded.as_object_mut().unwrap().remove("model").is_some());
        let legacy = serde_json::from_value::<AgentConversation>(encoded).unwrap();
        assert_eq!(legacy.model, None);
    }

    #[test]
    fn favorite_models_toggle_deduplicate_normalize_and_cap() {
        let mut sessions = AgentSessions::default();
        assert!(sessions.toggle_favorite_model("deveco", "GLM-5.3"));
        assert!(sessions.toggle_favorite_model("alibaba-cn", "qwen3-coder-plus"));
        assert!(sessions.is_favorite_model(" deveco ", " GLM-5.3 "));
        assert!(!sessions.toggle_favorite_model("deveco", "GLM-5.3"));
        assert!(!sessions.is_favorite_model("deveco", "GLM-5.3"));
        assert!(sessions.toggle_favorite_model("deveco", "GLM-5.3"));
        assert_eq!(
            sessions.favorite_models,
            vec![
                SelectedAgentModel::new("deveco", "GLM-5.3"),
                SelectedAgentModel::new("alibaba-cn", "qwen3-coder-plus"),
            ]
        );

        let mut with_variant = SelectedAgentModel::new(" deveco ", " GLM-5.3 ");
        with_variant.variant = Some(" high ".to_owned());
        let crowded = [
            with_variant,
            SelectedAgentModel::new("deveco", "  "),
            SelectedAgentModel::new(" deveco ", " GLM-5.3 "),
        ]
        .into_iter()
        .chain(
            (0..MAX_FAVORITE_AGENT_MODELS + 8)
                .map(|index| SelectedAgentModel::new("provider", format!("model-{index}"))),
        )
        .collect::<Vec<_>>();
        let normalized = AgentSessions {
            favorite_models: crowded,
            ..AgentSessions::default()
        }
        .normalized();
        assert_eq!(normalized.favorite_models.len(), MAX_FAVORITE_AGENT_MODELS);
        assert_eq!(
            normalized.favorite_models[0],
            SelectedAgentModel::new("deveco", "GLM-5.3")
        );
        assert_eq!(normalized.favorite_models[1].model_id, "model-0");
        assert!(
            normalized
                .favorite_models
                .iter()
                .all(|model| model.variant.is_none())
        );
    }

    #[test]
    fn recent_models_record_newest_first_deduplicate_normalize_and_cap() {
        let mut sessions = AgentSessions::default();
        sessions.record_recent_model("deveco", "glm-5.3");
        sessions.record_recent_model("deveco", "deepseek-v4-flash");
        sessions.record_recent_model(" deveco ", " glm-5.3 ");
        assert_eq!(
            sessions.recent_models,
            vec![
                SelectedAgentModel::new("deveco", "glm-5.3"),
                SelectedAgentModel::new("deveco", "deepseek-v4-flash"),
            ]
        );

        for index in 0..MAX_RECENT_AGENT_MODELS + 4 {
            sessions.record_recent_model("provider", &format!("model-{index}"));
        }
        assert_eq!(sessions.recent_models.len(), MAX_RECENT_AGENT_MODELS);
        assert_eq!(
            sessions.recent_models[0],
            SelectedAgentModel::new("provider", format!("model-{}", MAX_RECENT_AGENT_MODELS + 3))
        );

        let mut with_variant = SelectedAgentModel::new(" deveco ", " glm-5.3 ");
        with_variant.variant = Some(" high ".to_owned());
        let normalized = AgentSessions {
            recent_models: vec![
                with_variant,
                SelectedAgentModel::new("", "missing-provider"),
                SelectedAgentModel::new("deveco", " glm-5.3 "),
            ],
            ..AgentSessions::default()
        }
        .normalized();
        assert_eq!(
            normalized.recent_models,
            vec![SelectedAgentModel::new("deveco", "glm-5.3")]
        );
    }

    #[test]
    fn rename_normalizes_title_without_reordering_conversations() {
        let mut sessions = AgentSessions::default();
        let first = sample_conversation(1);
        let second = sample_conversation(2);
        sessions.upsert(first);
        sessions.upsert(second);
        let order = sessions
            .conversations
            .iter()
            .map(|conversation| conversation.id.clone())
            .collect::<Vec<_>>();
        let updated_at = sessions.find("chat-1").unwrap().updated_at;

        assert_eq!(
            sessions.rename("chat-1", "  重构   会话管理  "),
            Some("重构 会话管理".to_owned())
        );
        assert_eq!(sessions.find("chat-1").unwrap().title, "重构 会话管理");
        assert_eq!(sessions.find("chat-1").unwrap().updated_at, updated_at);
        assert_eq!(
            sessions
                .conversations
                .iter()
                .map(|conversation| conversation.id.clone())
                .collect::<Vec<_>>(),
            order
        );
        assert_eq!(sessions.rename("chat-1", "   "), None);
        assert_eq!(sessions.rename("missing", "新标题"), None);
        assert_eq!(sessions.find("chat-1").unwrap().title, "重构 会话管理");
    }

    #[test]
    fn rename_caps_manual_titles_to_the_stored_limit() {
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        let title = sessions
            .rename("chat-1", &"长".repeat(MAX_TITLE_CHARS + 20))
            .unwrap();
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS + 1);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn archive_state_round_trips_without_reordering_or_touching_content() {
        let directory = temporary_directory("archive-state");
        let path = directory.join("agent-sessions.json");
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        sessions.upsert(sample_conversation(2));
        sessions.active = Some("chat-2".to_owned());
        let updated_at = sessions.find("chat-2").unwrap().updated_at;

        assert!(sessions.set_archived("chat-2", Some(123)));
        assert!(!sessions.set_archived("missing", Some(123)));
        assert_eq!(sessions.active.as_deref(), Some("chat-2"));
        let conversation = sessions.find("chat-2").unwrap();
        assert_eq!(conversation.archived_at, Some(123));
        assert_eq!(conversation.updated_at, updated_at);
        assert_eq!(conversation.items.len(), 2);

        save_agent_sessions(&path, &sessions).unwrap();
        let mut loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.find("chat-2").unwrap().archived_at, Some(123));
        assert!(loaded.set_archived("chat-2", Some(0)));
        assert_eq!(loaded.find("chat-2").unwrap().archived_at, None);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn remove_updates_active_conversation_and_handles_the_last_session() {
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        sessions.upsert(sample_conversation(2));
        sessions.active = Some("chat-2".to_owned());

        let removed = sessions.remove("chat-2").unwrap();
        assert_eq!(removed.id, "chat-2");
        assert!(sessions.find("chat-2").is_none());
        assert_eq!(sessions.active.as_deref(), Some("chat-1"));

        assert!(sessions.remove("missing").is_none());
        assert_eq!(sessions.remove("chat-1").unwrap().id, "chat-1");
        assert_eq!(sessions.active, None);
        assert!(sessions.conversations.is_empty());
    }

    #[test]
    fn remove_keeps_an_unrelated_active_conversation_selected() {
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        sessions.upsert(sample_conversation(2));
        sessions.active = Some("chat-1".to_owned());

        sessions.remove("chat-2");

        assert_eq!(sessions.active.as_deref(), Some("chat-1"));
    }

    #[test]
    fn clear_messages_keeps_a_named_empty_conversation_persisted_and_selected() {
        let directory = temporary_directory("clear-messages");
        let path = directory.join("agent-sessions.json");
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        sessions.find_mut("chat-1").unwrap().draft = AgentConversationDraft {
            prompt: "尚未发送的草稿".to_owned(),
            contexts: vec![AiContextAttachment::file(PathBuf::from("src/main.rs"))],
            comments: Vec::new(),
            quotes: Vec::new(),
        };
        sessions.active = Some("chat-1".to_owned());

        assert!(sessions.clear_messages("chat-1"));
        assert!(!sessions.clear_messages("missing"));
        let conversation = sessions.find("chat-1").unwrap();
        assert!(conversation.items.is_empty());
        assert!(conversation.todos.is_empty());
        assert!(conversation.draft.is_empty());
        assert_eq!(conversation.remote_session_id, None);
        assert!(conversation.cleared_at.is_some());

        save_agent_sessions(&path, &sessions).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.active.as_deref(), Some("chat-1"));
        let loaded = loaded.find("chat-1").unwrap();
        assert!(loaded.items.is_empty());
        assert!(loaded.draft.is_empty());
        assert!(loaded.cleared_at.is_some());
        assert_eq!(loaded.title, conversation.title);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn new_messages_turn_a_cleared_conversation_back_into_a_normal_session() {
        let mut conversation = sample_conversation(1);
        conversation.items.clear();
        conversation.cleared_at = Some(unix_now());
        let normalized = conversation.clone().normalized();
        assert!(normalized.items.is_empty());
        assert!(normalized.cleared_at.is_some());

        conversation.items.push(AgentItem::User {
            text: "继续".to_owned(),
            context: Vec::new(),
            message_id: None,
            images: Vec::new(),
        });
        assert_eq!(conversation.normalized().cleared_at, None);
    }

    #[test]
    fn fork_copies_only_messages_before_the_selected_prompt() {
        let mut sessions = AgentSessions::default();
        let mut parent = sample_conversation(1);
        parent.remote_session_id = Some("ses_parent".to_owned());
        parent.mode = "plan".to_owned();
        parent.model = Some(SelectedAgentModel {
            provider_id: "deveco".to_owned(),
            model_id: "GLM-5.3".to_owned(),
            variant: Some("high".to_owned()),
        });
        parent.permission_policy = Some(PermissionPolicy::FullAccess);
        parent.items = vec![
            AgentItem::User {
                text: "第一问".to_owned(),
                context: Vec::new(),
                message_id: Some("msg_first".to_owned()),
                images: Vec::new(),
            },
            AgentItem::Assistant {
                text: "第一答".to_owned(),
                streaming: true,
            },
            AgentItem::User {
                text: "第二问，需要改写".to_owned(),
                context: vec!["src/lib.rs".to_owned()],
                message_id: Some("msg_second".to_owned()),
                images: Vec::new(),
            },
            AgentItem::Assistant {
                text: "第二答".to_owned(),
                streaming: false,
            },
        ];
        sessions.upsert(parent.clone());
        let forked = AgentSessionSummary {
            id: "ses_child".to_owned(),
            title: "实现 AI 工作台布局与历史会话 (fork #1)".to_owned(),
            agent: "goal".to_owned(),
            updated_at: 99,
            goal: None,
        };
        let (child, prompt) = sessions
            .fork_at("chat-1", 2, "msg_second", &forked)
            .unwrap();
        assert_eq!(prompt, "第二问，需要改写");
        assert_eq!(child.remote_session_id.as_deref(), Some("ses_child"));
        assert_eq!(child.mode, "goal");
        assert_eq!(child.model, parent.model);
        assert_eq!(child.permission_policy, parent.permission_policy);
        assert_eq!(child.items.len(), 2);
        assert!(matches!(
            &child.items[1],
            AgentItem::Assistant {
                streaming: false,
                ..
            }
        ));
        let branch = child.branch.unwrap();
        assert_eq!(branch.parent_id, "chat-1");
        assert_eq!(branch.parent_remote_session_id, "ses_parent");
        assert_eq!(branch.parent_title, parent.title);
        assert_eq!(branch.message_id, "msg_second");
        assert_eq!(branch.inherited_items, 2);
        assert_eq!(sessions.active.as_deref(), Some(child.id.as_str()));
        assert_eq!(sessions.find("chat-1").unwrap().items.len(), 4);
        assert!(
            sessions
                .fork_at("chat-1", 3, "msg_second", &forked)
                .is_none()
        );
        assert!(
            sessions
                .fork_at("chat-1", 2, "msg_wrong", &forked)
                .is_none()
        );
    }

    fn branch_test_user(message_id: &str) -> AgentItem {
        AgentItem::User {
            text: format!("提问 {message_id}"),
            context: Vec::new(),
            message_id: Some(message_id.to_owned()),
            images: Vec::new(),
        }
    }

    fn branch_test_child(
        parent: &AgentConversation,
        id: &str,
        message_id: &str,
        created_at: u64,
    ) -> AgentConversation {
        let mut child = sample_conversation(created_at);
        child.id = id.to_owned();
        child.title = format!("{id} 分支");
        child.created_at = created_at;
        child.updated_at = created_at;
        child.items = vec![branch_test_user(message_id)];
        child.branch = Some(AgentConversationBranch {
            parent_id: parent.id.clone(),
            parent_remote_session_id: parent.remote_session_id.clone().unwrap_or_default(),
            parent_title: parent.title.clone(),
            message_id: message_id.to_owned(),
            inherited_items: 0,
        });
        child
    }

    #[test]
    fn branch_navigator_groups_original_and_forks_at_the_same_message() {
        let mut sessions = AgentSessions::default();
        let mut parent = sample_conversation(1);
        parent.id = "parent".to_owned();
        parent.title = "原会话".to_owned();
        parent.created_at = 10;
        parent.updated_at = 10;
        parent.items = vec![
            branch_test_user("msg_one"),
            AgentItem::Assistant {
                text: "原会话回复".to_owned(),
                streaming: false,
            },
            branch_test_user("msg_two"),
        ];
        sessions.upsert(parent.clone());
        let first = branch_test_child(&parent, "child-a", "msg_one", 20);
        let second = branch_test_child(&parent, "child-b", "msg_one", 30);
        let other = branch_test_child(&parent, "child-c", "msg_two", 40);
        sessions.upsert(first);
        sessions.upsert(second);
        sessions.upsert(other);

        let parent_nav = sessions
            .branch_navigator_for_message("parent", "msg_one")
            .expect("parent message with two forks should have a navigator");
        assert_eq!(parent_nav.parent_id, "parent");
        assert_eq!(parent_nav.message_id, "msg_one");
        assert_eq!(parent_nav.current_index, 0);
        assert_eq!(
            parent_nav
                .variants
                .iter()
                .map(|variant| variant.conversation_id.as_str())
                .collect::<Vec<_>>(),
            vec!["parent", "child-a", "child-b"]
        );

        let child_nav = sessions
            .branch_navigator("child-b")
            .expect("forked child should keep its sibling navigator");
        assert_eq!(child_nav.variants, parent_nav.variants);
        assert_eq!(child_nav.current_index, 2);

        let other_nav = sessions.branch_navigator("child-c").unwrap();
        assert_eq!(
            other_nav
                .variants
                .iter()
                .map(|variant| variant.conversation_id.as_str())
                .collect::<Vec<_>>(),
            vec!["parent", "child-c"]
        );
        assert_eq!(other_nav.current_index, 1);
        assert!(sessions.branch_navigator("parent").is_none());
        assert!(
            sessions
                .branch_navigator_for_message("parent", "msg_missing")
                .is_none()
        );
    }

    #[test]
    fn branch_navigator_keeps_siblings_working_when_parent_disappears() {
        let mut sessions = AgentSessions::default();
        let mut parent = sample_conversation(1);
        parent.id = "parent".to_owned();
        parent.items = vec![branch_test_user("msg_one")];
        sessions.upsert(parent.clone());
        sessions.upsert(branch_test_child(&parent, "child-a", "msg_one", 20));
        sessions.upsert(branch_test_child(&parent, "child-b", "msg_one", 30));
        sessions.upsert(branch_test_child(&parent, "child-solo", "msg_other", 40));

        assert!(sessions.clear_messages("parent"));
        let cleared_parent_nav = sessions
            .branch_navigator("child-a")
            .expect("siblings should still navigate without the cleared parent");
        assert_eq!(
            cleared_parent_nav
                .variants
                .iter()
                .map(|variant| variant.conversation_id.as_str())
                .collect::<Vec<_>>(),
            vec!["child-a", "child-b"]
        );
        assert_eq!(cleared_parent_nav.current_index, 0);
        assert!(sessions.branch_navigator("child-solo").is_none());

        sessions
            .conversations
            .retain(|conversation| conversation.id != "parent");
        let sibling_nav = sessions.branch_navigator("child-b").unwrap();
        assert_eq!(sibling_nav.current_index, 1);
    }

    #[test]
    fn empty_branch_at_the_first_prompt_survives_normalization_and_round_trip() {
        let directory = temporary_directory("empty-branch");
        let path = directory.join("agent-sessions.json");
        let mut sessions = AgentSessions::default();
        let mut parent = sample_conversation(7);
        parent.remote_session_id = Some("ses_parent".to_owned());
        parent.mode = "plan".to_owned();
        parent.items[0] = AgentItem::User {
            text: "第一问".to_owned(),
            context: Vec::new(),
            message_id: Some("msg_first".to_owned()),
            images: Vec::new(),
        };
        sessions.upsert(parent);
        let forked = AgentSessionSummary {
            id: "ses_empty_child".to_owned(),
            title: "第一问 (fork #1)".to_owned(),
            agent: String::new(),
            updated_at: 10,
            goal: None,
        };
        let (child, prompt) = sessions.fork_at("chat-7", 0, "msg_first", &forked).unwrap();
        assert_eq!(prompt, "第一问");
        assert!(child.items.is_empty());
        assert_eq!(child.mode, "plan");
        assert_eq!(child.branch.as_ref().unwrap().inherited_items, 0);
        sessions.upsert(child.clone());
        let normalized = sessions.clone().normalized();
        assert!(normalized.find(&child.id).is_some());
        save_agent_sessions(&path, &sessions).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        let restored = loaded.find(&child.id).unwrap();
        assert!(restored.items.is_empty());
        assert_eq!(restored.branch, child.branch);
        assert_eq!(
            restored.remote_session_id.as_deref(),
            Some("ses_empty_child")
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn branch_marker_follows_items_when_old_history_is_trimmed() {
        let mut conversation = sample_conversation(3);
        conversation.items = (0..MAX_AGENT_ITEMS_PER_CONVERSATION + 5)
            .map(|index| AgentItem::User {
                text: format!("message {index}"),
                context: Vec::new(),
                message_id: Some(format!("msg_{index}")),
                images: Vec::new(),
            })
            .collect();
        conversation.branch = Some(AgentConversationBranch {
            parent_id: "chat-parent".to_owned(),
            parent_remote_session_id: "ses_parent".to_owned(),
            parent_title: "原会话".to_owned(),
            message_id: "msg_205".to_owned(),
            inherited_items: 205,
        });
        let normalized = conversation.normalized();
        assert_eq!(normalized.items.len(), MAX_AGENT_ITEMS_PER_CONVERSATION);
        assert_eq!(
            normalized.branch.unwrap().inherited_items,
            MAX_AGENT_ITEMS_PER_CONVERSATION
        );
    }

    #[test]
    fn revert_boundary_is_persisted_and_follows_message_id_order() {
        let directory = temporary_directory("revert-boundary");
        let path = directory.join("agent-sessions.json");
        let mut conversation = sample_conversation(2);
        conversation.items = vec![
            AgentItem::User {
                text: "第一问".to_owned(),
                context: Vec::new(),
                message_id: Some("msg_1".to_owned()),
                images: Vec::new(),
            },
            AgentItem::Assistant {
                text: "第一答".to_owned(),
                streaming: false,
            },
            AgentItem::User {
                text: "第二问".to_owned(),
                context: Vec::new(),
                message_id: Some("msg_2".to_owned()),
                images: Vec::new(),
            },
            AgentItem::Assistant {
                text: "第二答".to_owned(),
                streaming: false,
            },
            AgentItem::User {
                text: "第三问".to_owned(),
                context: Vec::new(),
                message_id: Some("msg_3".to_owned()),
                images: Vec::new(),
            },
        ];
        conversation.revert_message_id = Some("msg_2".to_owned());
        assert_eq!(
            revert_boundary_index(
                &conversation.items,
                conversation.revert_message_id.as_deref()
            ),
            2
        );
        assert_eq!(
            revert_boundary_index(&conversation.items, Some("msg_15")),
            2
        );
        assert_eq!(revert_boundary_index(&conversation.items, Some("msg_0")), 0);
        assert_eq!(
            revert_boundary_index(&conversation.items, Some("msg_9")),
            conversation.items.len()
        );
        assert!(conversation_search_match(&conversation, "第一问").is_some());
        assert!(conversation_search_match(&conversation, "第二问").is_none());
        assert!(conversation_search_match(&conversation, "第三问").is_none());

        let mut sessions = AgentSessions::default();
        sessions.upsert(conversation.clone());
        save_agent_sessions(&path, &sessions).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(
            loaded
                .find(&conversation.id)
                .unwrap()
                .revert_message_id
                .as_deref(),
            Some("msg_2")
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_conversation_with_only_a_revert_boundary_survives_normalization() {
        let mut conversation = sample_conversation(3);
        conversation.items.clear();
        conversation.todos.clear();
        conversation.revert_message_id = Some("msg_1".to_owned());
        let mut sessions = AgentSessions::default();
        sessions.conversations.push(conversation.clone());
        sessions.active = Some(conversation.id.clone());
        let normalized = sessions.clone().normalized();
        assert!(normalized.find(&conversation.id).is_some());
        assert_eq!(
            normalized
                .find(&conversation.id)
                .unwrap()
                .revert_message_id
                .as_deref(),
            Some("msg_1")
        );
    }

    #[test]
    fn conversation_mode_round_trips_and_legacy_sessions_default_to_build() {
        let directory = temporary_directory("conversation-mode");
        let path = directory.join("agent-sessions.json");
        let mut conversation = sample_conversation(11);
        conversation.mode = "  goal  ".to_owned();
        let mut sessions = AgentSessions::default();
        sessions.upsert(conversation.clone());
        let normalized = sessions.clone().normalized();
        assert_eq!(normalized.find(&conversation.id).unwrap().mode, "goal");
        save_agent_sessions(&path, &sessions).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.find(&conversation.id).unwrap().mode, "goal");

        let mut legacy_value = serde_json::to_value(&conversation).unwrap();
        legacy_value.as_object_mut().unwrap().remove("mode");
        let legacy: AgentConversation = serde_json::from_value(legacy_value).unwrap();
        assert_eq!(legacy.mode, DEFAULT_AGENT_MODE);

        conversation.mode.clear();
        assert_eq!(conversation.normalized().mode, DEFAULT_AGENT_MODE);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn conversation_usage_round_trips_and_legacy_sessions_omit_it() {
        let directory = temporary_directory("conversation-usage");
        let path = directory.join("agent-sessions.json");
        let mut conversation = sample_conversation(12);
        conversation.usage = Some(AgentTokenUsage {
            input: 1200,
            output: 300,
            reasoning: 50,
            cache_read: 800,
            cache_write: 100,
        });
        let mut sessions = AgentSessions::default();
        sessions.upsert(conversation.clone());
        save_agent_sessions(&path, &sessions).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(
            loaded.find(&conversation.id).unwrap().usage,
            conversation.usage
        );

        let mut legacy_value = serde_json::to_value(&conversation).unwrap();
        legacy_value.as_object_mut().unwrap().remove("usage");
        let legacy: AgentConversation = serde_json::from_value(legacy_value).unwrap();
        assert_eq!(legacy.usage, None);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn workspace_state_remembers_active_conversation_and_collapse() {
        let mut sessions = AgentSessions::default();
        let mut first = sample_conversation(21);
        first.workspace_root = "/tmp/project-a".to_owned();
        let mut second = sample_conversation(22);
        second.workspace_root = "/tmp/project-a".to_owned();
        second.updated_at = 99;
        let mut other = sample_conversation(23);
        other.workspace_root = "/tmp/project-b".to_owned();
        sessions.upsert(first.clone());
        sessions.upsert(second.clone());
        sessions.upsert(other.clone());

        sessions.remember_active("/tmp/project-a", &first.id);
        sessions.remember_active("/tmp/project-b", &other.id);
        assert_eq!(
            sessions.resume_for("/tmp/project-a").map(|c| c.id),
            Some(first.id.clone())
        );
        assert_eq!(
            sessions.resume_for("/tmp/project-b").map(|c| c.id),
            Some(other.id.clone())
        );

        sessions.set_workspace_collapsed("/tmp/project-a", true);
        assert!(sessions.workspace_collapsed("/tmp/project-a"));
        assert!(!sessions.workspace_collapsed("/tmp/project-b"));

        let normalized = sessions.clone().normalized();
        assert!(normalized.workspace_collapsed("/tmp/project-a"));
        assert_eq!(
            normalized.resume_for("/tmp/project-a").map(|c| c.id),
            Some(first.id.clone())
        );

        sessions.set_workspace_collapsed("/tmp/project-a", false);
        assert!(!sessions.workspace_collapsed("/tmp/project-a"));

        sessions.set_workspace_collapsed("/tmp/missing", true);
        assert!(sessions.normalized().collapsed_workspaces.is_empty());
    }

    #[test]
    fn relocating_conversation_moves_workspace_pointer_and_clears_manual_order() {
        let mut sessions = AgentSessions::default();
        let mut conversation = sample_conversation(24);
        conversation.workspace_root = "/tmp/project-a".to_owned();
        conversation.manual_order = Some(2);
        sessions.upsert(conversation.clone());
        sessions.remember_active("/tmp/project-a", &conversation.id);
        sessions.active = Some(conversation.id.clone());

        assert!(sessions.relocate_workspace(&conversation.id, "/tmp/project-b"));
        let moved = sessions.find(&conversation.id).unwrap();
        assert_eq!(moved.workspace_root, "/tmp/project-b");
        assert_eq!(moved.manual_order, None);
        assert_eq!(
            sessions.active_by_workspace.get("/tmp/project-b"),
            Some(&conversation.id)
        );
        assert!(!sessions.active_by_workspace.contains_key("/tmp/project-a"));
        assert!(sessions.conversations_for("/tmp/project-a").is_empty());
        assert_eq!(
            sessions.conversations_for("/tmp/project-b")[0].id,
            conversation.id
        );

        let normalized = sessions.clone().normalized();
        assert_eq!(
            normalized
                .resume_for("/tmp/project-b")
                .map(|entry| entry.id),
            Some(conversation.id.clone())
        );
        assert!(!sessions.relocate_workspace(&conversation.id, "/tmp/project-b"));
        assert!(!sessions.relocate_workspace(&conversation.id, " "));
        assert!(!sessions.relocate_workspace("missing", "/tmp/project-c"));

        let mut background = sample_conversation(25);
        background.workspace_root = "/tmp/project-a".to_owned();
        sessions.upsert(background.clone());
        sessions.remember_active("/tmp/project-a", &background.id);
        assert!(sessions.relocate_workspace(&background.id, "/tmp/project-c"));
        assert!(!sessions.active_by_workspace.contains_key("/tmp/project-c"));
        assert!(!sessions.active_by_workspace.contains_key("/tmp/project-a"));
    }

    #[test]
    fn removing_conversation_clears_workspace_pointer_and_legacy_defaults() {
        let mut sessions = AgentSessions::default();
        let mut conversation = sample_conversation(31);
        conversation.workspace_root = "/tmp/project-a".to_owned();
        sessions.upsert(conversation.clone());
        sessions.remember_active("/tmp/project-a", &conversation.id);
        sessions.remove(&conversation.id);
        assert!(!sessions.active_by_workspace.contains_key("/tmp/project-a"));

        let legacy: AgentSessions = serde_json::from_str(
            r#"{"version":1,"active":null,"selected_model":null,"conversations":[]}"#,
        )
        .unwrap();
        let normalized = legacy.normalized();
        assert!(normalized.collapsed_workspaces.is_empty());
        assert!(normalized.active_by_workspace.is_empty());
    }

    #[test]
    fn pinned_conversations_sort_first_within_a_workspace() {
        let mut sessions = AgentSessions::default();
        let mut older = sample_conversation(41);
        older.workspace_root = "/tmp/project-a".to_owned();
        older.updated_at = 10;
        let mut newer = sample_conversation(42);
        newer.workspace_root = "/tmp/project-a".to_owned();
        newer.updated_at = 20;
        sessions.upsert(older.clone());
        sessions.upsert(newer.clone());
        assert_eq!(sessions.conversations_for("/tmp/project-a")[0].id, newer.id);
        assert!(sessions.set_pinned(&older.id, Some(5)));
        assert_eq!(sessions.conversations_for("/tmp/project-a")[0].id, older.id);
        assert!(sessions.set_pinned(&older.id, None));
        assert_eq!(sessions.conversations_for("/tmp/project-a")[0].id, newer.id);
    }

    #[test]
    fn manual_order_unread_and_mute_round_trip() {
        let directory = temporary_directory("session-preferences");
        let path = directory.join("agent-sessions.json");
        let mut sessions = AgentSessions::default();
        let mut first = sample_conversation(51);
        first.updated_at = 30;
        first.workspace_root = "/tmp/project-a".to_owned();
        let mut second = sample_conversation(52);
        second.updated_at = 20;
        second.workspace_root = "/tmp/project-a".to_owned();
        let mut third = sample_conversation(53);
        third.updated_at = 10;
        third.workspace_root = "/tmp/project-a".to_owned();
        sessions.upsert(first.clone());
        sessions.upsert(second.clone());
        sessions.upsert(third.clone());

        assert!(sessions.set_unread(&third.id, true));
        assert!(sessions.set_muted(&first.id, true));
        assert!(sessions.can_move(&third.id, -1));
        assert!(!sessions.can_move(&first.id, -1));
        assert!(sessions.move_conversation(&third.id, -1));
        let order = |sessions: &AgentSessions| {
            sessions
                .conversations_for("/tmp/project-a")
                .into_iter()
                .map(|conversation| conversation.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            order(&sessions),
            vec![first.id.clone(), third.id.clone(), second.id.clone()]
        );

        save_agent_sessions(&path, &sessions).unwrap();
        let mut loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(
            order(&loaded),
            vec![first.id.clone(), third.id.clone(), second.id.clone()]
        );
        let loaded_first = loaded.find(&first.id).unwrap();
        assert!(loaded_first.muted);
        assert!(!loaded_first.unread);
        assert_eq!(loaded_first.manual_order, Some(0));
        let loaded_third = loaded.find(&third.id).unwrap();
        assert!(loaded_third.unread);
        assert!(!loaded_third.muted);
        assert_eq!(loaded_third.manual_order, Some(1));

        assert!(loaded.set_muted(&first.id, false));
        assert!(loaded.set_unread(&third.id, false));
        assert!(!loaded.set_unread("missing", true));
        assert!(!loaded.move_conversation("missing", 1));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn moving_conversations_stays_inside_same_pin_and_archive_group() {
        let mut sessions = AgentSessions::default();
        let mut first = sample_conversation(61);
        first.updated_at = 30;
        first.workspace_root = "/tmp/project-a".to_owned();
        let mut second = sample_conversation(62);
        second.updated_at = 20;
        second.workspace_root = "/tmp/project-a".to_owned();
        let mut pinned = sample_conversation(63);
        pinned.updated_at = 10;
        pinned.workspace_root = "/tmp/project-a".to_owned();
        pinned.pinned_at = Some(1);
        let mut archived = sample_conversation(64);
        archived.updated_at = 5;
        archived.workspace_root = "/tmp/project-a".to_owned();
        archived.archived_at = Some(1);
        sessions.upsert(first.clone());
        sessions.upsert(second.clone());
        sessions.upsert(pinned.clone());
        sessions.upsert(archived.clone());

        assert!(sessions.can_move(&second.id, -1));
        assert!(!sessions.can_move(&first.id, -1));
        assert!(!sessions.can_move(&pinned.id, -1));
        assert!(!sessions.can_move(&archived.id, 1));
        assert!(sessions.move_conversation(&second.id, -1));

        let active = sessions
            .conversations_for("/tmp/project-a")
            .into_iter()
            .filter(|conversation| conversation.archived_at.is_none())
            .map(|conversation| conversation.id)
            .collect::<Vec<_>>();
        assert_eq!(
            active,
            vec![pinned.id.clone(), second.id.clone(), first.id.clone()]
        );
        assert_eq!(sessions.find(&second.id).unwrap().manual_order, Some(0));
        assert_eq!(sessions.find(&first.id).unwrap().manual_order, Some(1));

        assert!(sessions.set_pinned(&pinned.id, None));
        assert_eq!(sessions.find(&pinned.id).unwrap().manual_order, None);
    }

    #[test]
    fn notifications_mark_sessions_unread_unless_viewed_or_muted() {
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(71));
        sessions.upsert(sample_conversation(72));

        assert!(!sessions.mark_notified("chat-71", true));
        assert!(!sessions.find("chat-71").unwrap().unread);
        assert!(sessions.mark_notified("chat-71", false));
        assert!(sessions.find("chat-71").unwrap().unread);
        assert!(!sessions.mark_notified("chat-71", false));
        assert!(sessions.set_muted("chat-72", true));
        assert!(!sessions.mark_notified("chat-72", false));
        assert!(!sessions.find("chat-72").unwrap().unread);
        assert!(!sessions.mark_notified("missing", false));
    }

    #[test]
    fn session_pack_exports_portable_content_without_local_identity() {
        let mut sessions = AgentSessions::default();
        let mut conversation = sample_conversation(81);
        conversation.workspace_root = "/tmp/source".to_owned();
        conversation.archived_at = Some(5);
        conversation.pinned_at = Some(6);
        conversation.unread = true;
        conversation.muted = true;
        conversation.manual_order = Some(2);
        conversation.revert_message_id = Some("msg-1".to_owned());
        conversation.branch = Some(AgentConversationBranch {
            parent_id: "chat-parent".to_owned(),
            parent_remote_session_id: "remote-parent".to_owned(),
            parent_title: "原会话".to_owned(),
            message_id: "msg-1".to_owned(),
            inherited_items: 2,
        });
        conversation.draft.prompt = "仅保存在本机的草稿".to_owned();
        sessions.upsert(conversation);
        let mut draft_only = sample_conversation(82);
        draft_only.workspace_root = "/tmp/source".to_owned();
        draft_only.items.clear();
        draft_only.todos.clear();
        draft_only.draft.prompt = "没有消息的草稿".to_owned();
        sessions.conversations.push(draft_only);

        assert_eq!(sessions.exportable_count_for(" /tmp/source "), 1);
        let export = sessions.export_pack("/tmp/source", 1_000).unwrap();
        assert_eq!(export.count, 1);
        let encoded = export.encoded.clone();
        let value = serde_json::from_str::<serde_json::Value>(&encoded).unwrap();
        assert_eq!(value["format"], AGENT_SESSION_PACK_FORMAT);
        assert_eq!(value["version"], AGENT_SESSION_PACK_VERSION);
        assert_eq!(value["exported_at"], 1_000);
        let session = &value["sessions"][0];
        for key in [
            "id",
            "remote_session_id",
            "workspace_root",
            "draft",
            "branch",
            "revert_message_id",
            "manual_order",
        ] {
            assert!(
                session.get(key).is_none(),
                "unexpected portable field {key}"
            );
        }
        assert_eq!(session["title"], "实现 AI 工作台布局与历史会话");
        assert_eq!(session["archived_at"], 5);
        assert_eq!(session["pinned_at"], 6);
        assert_eq!(session["unread"], true);
        assert_eq!(session["muted"], true);
        assert_eq!(session["items"].as_array().unwrap().len(), 2);
        assert_eq!(session["todos"].as_array().unwrap().len(), 2);
        assert!(!encoded.contains("/tmp/source"));
        assert!(!encoded.contains("remote-81"));
        assert!(!encoded.contains("仅保存在本机的草稿"));
        assert_eq!(
            agent_session_pack_file_name("我的 Demo!"),
            "我的-Demo-sessions.json"
        );
        assert!(AgentSessions::default().export_pack("", 1).is_err());
        assert!(
            AgentSessions::default()
                .export_pack("/tmp/empty", 1)
                .is_err()
        );
    }

    #[test]
    fn session_pack_strips_runtime_links_from_messages_and_tools() {
        let user = portable_agent_item(AgentItem::User {
            text: "检查迁移".to_owned(),
            context: vec!["文件：src/main.rs".to_owned()],
            message_id: Some("msg-remote".to_owned()),
            images: vec![AiPromptImage {
                path: PathBuf::from("/tmp/private-shot.png"),
                filename: "private-shot.png".to_owned(),
                mime: "image/png".to_owned(),
            }],
        });
        assert_eq!(
            user,
            AgentItem::User {
                text: "检查迁移".to_owned(),
                context: vec!["文件：src/main.rs".to_owned()],
                message_id: None,
                images: Vec::new(),
            }
        );
        let tool = portable_agent_item(AgentItem::Tool {
            name: "task".to_owned(),
            status: "completed".to_owned(),
            title: "委派检查".to_owned(),
            detail: Some("检查完成".to_owned()),
            command: None,
            subtask: Some(deveco_agent::AgentSubtask {
                session_id: Some("ses_child".to_owned()),
                agent: Some("review".to_owned()),
                description: Some("边界检查".to_owned()),
                prompt: Some("检查输入校验".to_owned()),
                background: false,
            }),
            duration_ms: Some(12),
        });
        assert!(matches!(
            tool,
            AgentItem::Tool {
                subtask: Some(subtask),
                ..
            } if subtask.session_id.is_none()
                && subtask.agent.as_deref() == Some("review")
                && subtask.prompt.as_deref() == Some("检查输入校验")
        ));
        let compaction = portable_agent_item(AgentItem::Compaction {
            id: Some("msg-summary".to_owned()),
            status: "completed".to_owned(),
            summary: "已完成整理".to_owned(),
            error: None,
            manual: true,
            expanded: true,
        });
        assert!(matches!(
            compaction,
            AgentItem::Compaction {
                id: None,
                expanded: true,
                ..
            }
        ));
        assert_eq!(
            portable_agent_item(AgentItem::Assistant {
                text: "回复".to_owned(),
                streaming: true,
            }),
            AgentItem::Assistant {
                text: "回复".to_owned(),
                streaming: false,
            }
        );
        assert_eq!(
            portable_agent_item(AgentItem::Reasoning {
                text: "思考".to_owned(),
                streaming: true,
            }),
            AgentItem::Reasoning {
                text: "思考".to_owned(),
                streaming: false,
            }
        );
    }

    #[test]
    fn session_pack_imports_into_current_workspace_and_renames_title_conflicts() {
        let mut source = AgentSessions::default();
        let mut original = sample_conversation(83);
        original.workspace_root = "/tmp/source".to_owned();
        original.title = "共享会话".to_owned();
        original.pinned_at = Some(7);
        original.unread = true;
        original.muted = true;
        original.draft.prompt = "不应迁移的草稿".to_owned();
        source.upsert(original.clone());
        let export = source.export_pack("/tmp/source", 2_000).unwrap();

        let mut target = AgentSessions {
            permission_policy: PermissionPolicy::SmartApproval,
            ..AgentSessions::default()
        };
        let mut existing = sample_conversation(84);
        existing.workspace_root = "/tmp/target".to_owned();
        existing.title = "共享会话".to_owned();
        target.upsert(existing.clone());
        target.active = Some(existing.id.clone());
        target.remember_active("/tmp/target", &existing.id);

        let summary = target.import_pack("/tmp/target", &export.encoded).unwrap();
        assert_eq!(
            summary,
            AgentSessionImportSummary {
                imported: 1,
                renamed: 1,
                skipped: 0,
            }
        );
        assert_eq!(target.conversations.len(), 2);
        assert_eq!(target.active.as_deref(), Some(existing.id.as_str()));
        assert_eq!(
            target.resume_for("/tmp/target").map(|entry| entry.id),
            Some(existing.id.clone())
        );
        let imported = target
            .conversations_for("/tmp/target")
            .into_iter()
            .find(|conversation| conversation.id != existing.id)
            .unwrap();
        assert_eq!(imported.title, "共享会话（2）");
        assert_eq!(imported.workspace_root, "/tmp/target");
        assert_eq!(imported.remote_session_id, None);
        assert_eq!(imported.branch, None);
        assert_eq!(imported.revert_message_id, None);
        assert_eq!(
            imported.permission_policy,
            Some(PermissionPolicy::SmartApproval)
        );
        assert_eq!(imported.draft, AgentConversationDraft::default());
        assert_eq!(imported.pinned_at, Some(7));
        assert!(imported.unread);
        assert!(imported.muted);
        assert_eq!(imported.items.len(), original.items.len());
        assert_eq!(imported.todos.len(), original.todos.len());
        assert!(matches!(
            imported.items.get(1),
            Some(AgentItem::Assistant {
                streaming: false,
                ..
            })
        ));
        target.permission_policy = PermissionPolicy::FullAccess;
        let imported = target
            .conversations_for("/tmp/target")
            .into_iter()
            .find(|conversation| conversation.id != existing.id)
            .unwrap();
        assert_eq!(
            imported.effective_permission_policy(target.permission_policy),
            PermissionPolicy::SmartApproval
        );
    }

    #[test]
    fn session_pack_skips_invalid_entries_and_enforces_capacity() {
        let mut source = AgentSessions::default();
        for index in 90..92 {
            let mut conversation = sample_conversation(index);
            conversation.workspace_root = "/tmp/source".to_owned();
            conversation.title = format!("会话 {index}");
            source.upsert(conversation);
        }
        let export = source.export_pack("/tmp/source", 3_000).unwrap();
        let mut pack = serde_json::from_str::<AgentSessionPack>(&export.encoded).unwrap();
        pack.sessions.push(AgentConversationTransfer::default());
        let encoded = serde_json::to_string(&pack).unwrap();

        let mut target = AgentSessions::default();
        for index in 0..(MAX_AGENT_CONVERSATIONS as u64 - 1) {
            let mut conversation = sample_conversation(100 + index);
            conversation.workspace_root = "/tmp/target".to_owned();
            conversation.title = format!("已有会话 {index}");
            target.upsert(conversation);
        }
        let active = target.conversations[0].id.clone();
        target.active = Some(active.clone());

        let summary = target.import_pack("/tmp/target", &encoded).unwrap();
        assert_eq!(summary.imported, 1);
        assert_eq!(summary.skipped, 2);
        assert_eq!(target.conversations.len(), MAX_AGENT_CONVERSATIONS);
        assert_eq!(target.active.as_deref(), Some(active.as_str()));

        let full = target.import_pack("/tmp/target", &encoded).unwrap();
        assert_eq!(
            full,
            AgentSessionImportSummary {
                imported: 0,
                renamed: 0,
                skipped: 3,
            }
        );
        assert_eq!(target.conversations.len(), MAX_AGENT_CONVERSATIONS);
    }

    #[test]
    fn session_pack_rejects_invalid_format_version_and_payload_size() {
        let wrong_format = AgentSessionPack {
            format: "other".to_owned(),
            sessions: vec![AgentConversationTransfer::default()],
            ..AgentSessionPack::default()
        };
        assert!(
            AgentSessions::default()
                .import_pack(
                    "/tmp/target",
                    &serde_json::to_string(&wrong_format).unwrap()
                )
                .unwrap_err()
                .contains("不是 DevEco Code")
        );
        let wrong_version = AgentSessionPack {
            version: 2,
            sessions: vec![AgentConversationTransfer::default()],
            ..AgentSessionPack::default()
        };
        assert!(
            AgentSessions::default()
                .import_pack(
                    "/tmp/target",
                    &serde_json::to_string(&wrong_version).unwrap()
                )
                .unwrap_err()
                .contains("不支持的会话包版本")
        );
        assert!(AgentSessions::default().import_pack("", "{}").is_err());
        assert!(
            AgentSessions::default()
                .import_pack("/tmp/target", "{")
                .unwrap_err()
                .contains("不是有效的 JSON")
        );
        assert!(validate_agent_session_pack_size(MAX_AGENT_SESSION_PACK_BYTES).is_ok());
        assert!(
            validate_agent_session_pack_size(MAX_AGENT_SESSION_PACK_BYTES + 1)
                .unwrap_err()
                .contains("超过 32 MiB")
        );
    }

    #[test]
    fn restoring_a_removed_conversation_recovers_its_tab_and_active_state() {
        let mut sessions = AgentSessions::default();
        let first = sample_conversation(1);
        let second = sample_conversation(2);
        let expected = first.clone();
        let first_id = first.id.clone();
        let second_id = second.id.clone();
        sessions.upsert(first.clone());
        sessions.upsert(second.clone());
        sessions
            .session_tabs
            .open(&first_id, SessionTabOpenMode::Permanent);
        sessions
            .session_tabs
            .open(&second_id, SessionTabOpenMode::Permanent);
        sessions.session_tabs.select_existing(&first_id);
        let tab = sessions.session_tabs.restore_snapshot(&first_id);

        sessions.remove(&first_id);
        sessions.restore_removed(first, tab, true);

        assert_eq!(sessions.find(&first_id), Some(&expected));
        assert_eq!(
            sessions.session_tabs.tabs,
            [first_id.as_str(), second_id.as_str()]
        );
        assert_eq!(
            sessions.session_tabs.active.as_deref(),
            Some(second_id.as_str())
        );
        assert_eq!(sessions.active.as_deref(), Some(first_id.as_str()));
        assert_eq!(
            sessions
                .active_by_workspace
                .get(&sample_conversation(1).workspace_root),
            Some(&first_id)
        );
    }

    #[test]
    fn groups_create_rename_collapse_and_delete_without_losing_sessions() {
        let directory = temporary_directory("groups-round-trip");
        let path = directory.join("agent-sessions.json");
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        sessions.upsert(sample_conversation(2));
        sessions.find_mut("chat-1").unwrap().manual_order = Some(3);

        let group = sessions.create_group("  产品   体验  ", 10).unwrap();
        assert_eq!(group.name, "产品 体验");
        assert!(
            sessions
                .create_group("产品 体验", 11)
                .unwrap_err()
                .contains("已存在")
        );
        assert!(sessions.create_group("   ", 12).is_err());
        assert!(sessions.set_conversation_group("chat-1", Some(&group.id)));
        assert!(!sessions.set_conversation_group("chat-1", Some(&group.id)));
        assert!(!sessions.set_conversation_group("chat-1", Some("missing")));
        assert_eq!(sessions.find("chat-1").unwrap().manual_order, None);
        assert_eq!(
            sessions.rename_group(&group.id, "发布准备").unwrap(),
            "发布准备"
        );
        sessions.set_session_group_collapsed(&group.id, true);

        save_agent_sessions(&path, &sessions).unwrap();
        let mut loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert_eq!(loaded.groups.len(), 1);
        assert_eq!(loaded.groups[0].name, "发布准备");
        assert!(loaded.session_group_collapsed(&group.id));
        assert_eq!(
            loaded.find("chat-1").unwrap().group_id.as_deref(),
            Some(group.id.as_str())
        );

        assert_eq!(
            loaded
                .delete_group_for_undo(&group.id)
                .map(|removed| removed.members.len()),
            Some(1)
        );
        assert!(loaded.groups.is_empty());
        assert!(!loaded.session_group_collapsed(&group.id));
        assert!(loaded.find("chat-1").is_some());
        assert_eq!(loaded.find("chat-1").unwrap().group_id, None);
        assert!(loaded.find("chat-2").is_some());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn delete_group_for_undo_restores_order_collapse_and_members() {
        let mut sessions = AgentSessions::default();
        sessions.upsert(sample_conversation(1));
        sessions.upsert(sample_conversation(2));
        let first = sessions.create_group("发布准备", 10).unwrap();
        let second = sessions.create_group("交互打磨", 11).unwrap();
        assert!(sessions.set_conversation_group("chat-1", Some(&second.id)));
        sessions.find_mut("chat-1").unwrap().manual_order = Some(4);
        sessions.set_session_group_collapsed(&second.id, true);

        let removed = sessions.delete_group_for_undo(&second.id).unwrap();
        assert_eq!(removed.index, 1);
        assert!(removed.collapsed);
        assert_eq!(removed.members, vec![("chat-1".to_owned(), Some(4))]);
        assert_eq!(sessions.groups.len(), 1);
        assert_eq!(sessions.find("chat-1").unwrap().group_id, None);
        assert_eq!(sessions.find("chat-1").unwrap().manual_order, None);

        let mut conflict = removed.clone();
        conflict.group.id = "debug-duplicate".to_owned();
        let duplicate = sessions.create_group("交互打磨", 12).unwrap();
        assert!(!sessions.restore_removed_group(conflict));
        assert_eq!(sessions.groups.len(), 2);
        assert!(sessions.delete_group_for_undo(&duplicate.id).is_some());

        assert!(sessions.restore_removed_group(removed));
        assert_eq!(
            sessions
                .groups
                .iter()
                .map(|group| group.id.as_str())
                .collect::<Vec<_>>(),
            [first.id.as_str(), second.id.as_str()]
        );
        assert!(sessions.session_group_collapsed(&second.id));
        assert_eq!(
            sessions.find("chat-1").unwrap().group_id.as_deref(),
            Some(second.id.as_str())
        );
        assert_eq!(sessions.find("chat-1").unwrap().manual_order, Some(4));
    }

    #[test]
    fn normalization_drops_orphan_group_links_and_keeps_legacy_files_loadable() {
        let directory = temporary_directory("groups-legacy");
        let path = directory.join("agent-sessions.json");
        fs::write(&path, format!("{{\"version\":{AGENT_SESSIONS_VERSION}}}")).unwrap();
        let loaded = load_agent_sessions(&path).unwrap().unwrap();
        assert!(loaded.groups.is_empty());
        assert!(loaded.collapsed_session_groups.is_empty());

        let mut conversation = sample_conversation(1);
        conversation.group_id = Some("missing-group".to_owned());
        let sessions = AgentSessions {
            conversations: vec![conversation],
            groups: vec![AgentConversationGroup {
                id: "  ".to_owned(),
                name: "无效分组".to_owned(),
                created_at: 1,
            }],
            collapsed_session_groups: vec!["missing-group".to_owned()],
            ..AgentSessions::default()
        }
        .normalized();
        assert!(sessions.groups.is_empty());
        assert_eq!(sessions.find("chat-1").unwrap().group_id, None);
        assert!(sessions.collapsed_session_groups.is_empty());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn manual_order_moves_stay_inside_the_same_custom_group() {
        let mut sessions = AgentSessions::default();
        let mut first = sample_conversation(1);
        first.updated_at = 30;
        let mut second = sample_conversation(2);
        second.updated_at = 20;
        let mut third = sample_conversation(3);
        third.updated_at = 10;
        sessions.upsert(first);
        sessions.upsert(second);
        sessions.upsert(third);
        let group = sessions.create_group("实现", 1).unwrap();
        assert!(sessions.set_conversation_group("chat-1", Some(&group.id)));
        assert!(sessions.set_conversation_group("chat-2", Some(&group.id)));

        assert!(sessions.can_move("chat-1", 1));
        assert!(!sessions.can_move("chat-1", -1));
        assert!(!sessions.can_move("chat-3", -1));
        assert!(sessions.move_conversation("chat-1", 1));
        assert_eq!(sessions.find("chat-1").unwrap().manual_order, Some(1));
        assert_eq!(sessions.find("chat-2").unwrap().manual_order, Some(0));
        assert_eq!(sessions.find("chat-3").unwrap().manual_order, None);
    }

    #[test]
    fn session_pack_preserves_group_names_and_reuses_existing_groups() {
        let mut source = AgentSessions::default();
        let mut first = sample_conversation(1);
        let mut second = sample_conversation(2);
        first.workspace_root = "/tmp/source".to_owned();
        second.workspace_root = "/tmp/source".to_owned();
        first.title = "分组会话一".to_owned();
        second.title = "分组会话二".to_owned();
        source.upsert(first);
        source.upsert(second);
        let group = source.create_group("产品体验", 1).unwrap();
        assert!(source.set_conversation_group("chat-1", Some(&group.id)));
        assert!(source.set_conversation_group("chat-2", Some(&group.id)));

        let export = source.export_pack("/tmp/source", 2_000).unwrap();
        assert!(export.encoded.contains("\"group_name\": \"产品体验\""));
        let mut target = AgentSessions::default();
        let summary = target.import_pack("/tmp/target", &export.encoded).unwrap();
        assert_eq!(summary.imported, 2);
        assert_eq!(target.groups.len(), 1);
        assert_eq!(target.groups[0].name, "产品体验");
        let imported = target.conversations_for("/tmp/target");
        assert_eq!(imported.len(), 2);
        assert!(
            imported
                .iter()
                .all(|conversation| conversation.group_id.as_deref()
                    == Some(target.groups[0].id.as_str()))
        );
    }

    #[test]
    fn goal_is_normalized_and_persisted_on_the_conversation() {
        use deveco_agent::{AgentGoal, AgentGoalStatus};

        let goal = AgentGoal {
            objective: "  把设置页窄窗口溢出修好  ".to_owned(),
            status: AgentGoalStatus::Paused,
            reason: Some("  等待确认  ".to_owned()),
            command: Some(" ".to_owned()),
            created_at: 10,
            updated_at: 20,
        };
        let mut conversation = sample_conversation(1);
        conversation.goal = Some(goal);
        let conversation = conversation.normalized();
        let normalized = conversation.goal.as_ref().unwrap();
        assert_eq!(normalized.objective, "把设置页窄窗口溢出修好");
        assert_eq!(normalized.reason.as_deref(), Some("等待确认"));
        assert_eq!(normalized.command, None);

        let mut sessions = AgentSessions::default();
        sessions.upsert(conversation.clone());
        assert!(sessions.set_goal(&conversation.id, None));
        assert!(sessions.find(&conversation.id).unwrap().goal.is_none());

        let mut blank = sample_conversation(2);
        blank.goal = Some(AgentGoal {
            objective: "   ".to_owned(),
            status: AgentGoalStatus::Active,
            reason: None,
            command: None,
            created_at: 0,
            updated_at: 0,
        });
        assert!(blank.normalized().goal.is_none());
    }
}
