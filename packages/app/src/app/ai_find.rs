use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use deveco_agent::{AgentTodo, AgentUpdate};
use rune::{LiveRegion, TextEdit, Tx};
use rune_kit::markdown::{Case, find as find_markdown};

use super::AgentItem;
use super::agent_sessions::revert_boundary_index;
use super::agent_tasks::task_result_text;
use super::ai_tools::{output_preview, sanitize_terminal_output, tool_activity_text};
use super::find::{FindOptions, find_ranges};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum AiFindTarget {
    Item(usize),
    Todo(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum AiFindField {
    UserText,
    AssistantText,
    ReasoningText,
    CompactionSummary,
    CompactionError,
    ToolActivity,
    ToolCommand,
    ToolDetail,
    ErrorMessage,
    TodoContent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AiFindMatch {
    pub(super) target: AiFindTarget,
    pub(super) field: AiFindField,
    pub(super) ranges: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AiMarkdownHit {
    pub(super) id: usize,
    pub(super) ranges: Vec<Range<usize>>,
    pub(super) active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AiPlainHit {
    pub(super) id: usize,
    pub(super) range: Range<usize>,
    pub(super) active: bool,
}

#[derive(Default)]
struct AiFindCache {
    conversation_id: Option<String>,
    query: String,
    revision: u64,
    visible_count: usize,
    matches: Rc<[AiFindMatch]>,
}

pub(super) struct AiFindState {
    open: bool,
    pub(super) query: TextEdit,
    active: usize,
    conversation_id: Option<String>,
    cache: RefCell<AiFindCache>,
}

impl Default for AiFindState {
    fn default() -> Self {
        Self {
            open: false,
            query: TextEdit::new(""),
            active: 0,
            conversation_id: None,
            cache: RefCell::new(AiFindCache::default()),
        }
    }
}

impl AiFindState {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn open(&mut self, conversation_id: Option<String>) {
        if !self.open {
            self.open = true;
            self.active = 0;
        }
        self.conversation_id = conversation_id;
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.active = 0;
        self.conversation_id = None;
        self.query.replace_text("");
    }

    pub(super) fn switch_conversation(&mut self, conversation_id: Option<String>) {
        if !self.open {
            return;
        }
        if self.conversation_id != conversation_id {
            self.active = 0;
            self.conversation_id = conversation_id;
        }
    }

    pub(super) fn query_changed(&mut self, conversation_id: Option<String>) {
        self.active = 0;
        self.conversation_id = conversation_id;
    }

    pub(super) fn set_active(&mut self, active: usize, conversation_id: Option<String>) {
        self.active = active;
        self.conversation_id = conversation_id;
    }

    pub(super) fn view(&self, s: &super::App, visible_count: usize) -> AiFindView {
        let query = self.query.text.trim().to_owned();
        if !self.open || query.is_empty() {
            return AiFindView::empty();
        }
        let visible_count = visible_count.min(s.agent_items.len());
        let conversation_id = s.active_conversation.clone();
        let mut cache = self.cache.borrow_mut();
        let stale = cache.conversation_id != conversation_id
            || cache.query != query
            || cache.revision != s.ai_transcript_revision
            || cache.visible_count != visible_count;
        if stale {
            let matches = collect_matches(&s.agent_items[..visible_count], &s.agent_todos, &query);
            *cache = AiFindCache {
                conversation_id: conversation_id.clone(),
                query: query.clone(),
                revision: s.ai_transcript_revision,
                visible_count,
                matches: Rc::from(matches),
            };
        }
        let matches = Rc::clone(&cache.matches);
        drop(cache);
        let same_conversation = self.conversation_id == conversation_id;
        let active = (!matches.is_empty()).then(|| {
            if same_conversation {
                self.active.min(matches.len() - 1)
            } else {
                0
            }
        });
        AiFindView { matches, active }
    }
}

#[derive(Clone, Default)]
pub(super) struct AiFindView {
    matches: Rc<[AiFindMatch]>,
    active: Option<usize>,
}

impl AiFindView {
    fn empty() -> Self {
        Self {
            matches: Rc::from([]),
            active: None,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.matches.len()
    }

    pub(super) fn active(&self) -> Option<usize> {
        self.active
    }

    pub(super) fn current(&self) -> Option<(usize, &AiFindMatch)> {
        let active = self.active?;
        Some((active, self.matches.get(active)?))
    }

    pub(super) fn active_is(&self, target: AiFindTarget, field: AiFindField) -> bool {
        self.current()
            .is_some_and(|(_, hit)| hit.target == target && hit.field == field)
    }

    pub(super) fn item_has_active(&self, item: usize) -> bool {
        self.current()
            .is_some_and(|(_, hit)| hit.target == AiFindTarget::Item(item))
    }

    pub(super) fn markdown_highlights(
        &self,
        target: AiFindTarget,
        field: AiFindField,
    ) -> Vec<AiMarkdownHit> {
        self.matches
            .iter()
            .enumerate()
            .filter(|(_, hit)| hit.target == target && hit.field == field)
            .map(|(id, hit)| AiMarkdownHit {
                id,
                ranges: hit.ranges.clone(),
                active: self.active == Some(id),
            })
            .collect()
    }

    pub(super) fn plain_highlights(
        &self,
        target: AiFindTarget,
        field: AiFindField,
    ) -> Vec<AiPlainHit> {
        self.matches
            .iter()
            .enumerate()
            .filter(|(_, hit)| hit.target == target && hit.field == field)
            .flat_map(|(id, hit)| {
                hit.ranges.iter().cloned().map(move |range| AiPlainHit {
                    id,
                    range,
                    active: self.active == Some(id),
                })
            })
            .collect()
    }
}

pub(super) fn active_visible_count(s: &super::App) -> usize {
    let boundary = super::ai_mode::active_revert_boundary(s);
    revert_boundary_index(&s.agent_items, boundary.as_deref())
}

pub(super) fn transcript_update_changed(update: &AgentUpdate) -> bool {
    matches!(
        update,
        AgentUpdate::TextDelta { .. }
            | AgentUpdate::TextPart { .. }
            | AgentUpdate::ReasoningDelta { .. }
            | AgentUpdate::ReasoningPart { .. }
            | AgentUpdate::ToolUpdate { .. }
            | AgentUpdate::TodoUpdated { .. }
            | AgentUpdate::SessionHistoryLoaded { .. }
            | AgentUpdate::SessionError { .. }
            | AgentUpdate::CompactionStarted { .. }
            | AgentUpdate::CompactionUpdated { .. }
            | AgentUpdate::CompactionSettled { .. }
    )
}

impl super::App {
    pub(super) fn ai_find_view(&self) -> AiFindView {
        self.ai_find.view(self, active_visible_count(self))
    }

    pub(super) fn open_ai_find(&mut self, tx: &mut Tx) {
        self.workspace_mode = super::WorkspaceMode::Ai;
        let was_open = self.ai_find.is_open();
        let conversation_id = self.active_conversation.clone();
        self.ai_find.open(conversation_id);
        if was_open {
            let end = self.ai_find.query.text.len();
            self.ai_find.query.set_selection(0, end);
        }
        tx.focus("ai-find-bar", true);
        tx.animated();
    }

    pub(super) fn close_ai_find(&mut self, tx: &mut Tx) {
        self.ai_find.close();
        if self.workspace_mode == super::WorkspaceMode::Ai && self.active_page().is_none() {
            self.focus_ai_composer_or_recovery(tx);
        }
        tx.animated();
    }

    pub(super) fn ai_find_query_changed(&mut self, tx: &mut Tx) {
        let conversation_id = self.active_conversation.clone();
        self.ai_find.query_changed(conversation_id);
        let view = self.ai_find_view();
        if view.len() > 0 {
            self.reveal_ai_find_match(view.active().unwrap_or(0), &view, tx);
        }
    }

    pub(super) fn step_ai_find(&mut self, forward: bool, tx: &mut Tx) -> bool {
        let view = self.ai_find_view();
        let count = view.len();
        if count == 0 {
            return false;
        }
        let current = view.active().unwrap_or(0);
        let next = if forward {
            (current + 1) % count
        } else {
            (current + count - 1) % count
        };
        let conversation_id = self.active_conversation.clone();
        self.ai_find.set_active(next, conversation_id);
        let next_view = self.ai_find_view();
        self.reveal_ai_find_match(next, &next_view, tx);
        true
    }

    fn reveal_ai_find_match(&mut self, index: usize, view: &AiFindView, tx: &mut Tx) {
        let Some((id, hit)) = view.current().filter(|(id, _)| *id == index) else {
            return;
        };
        match hit.target {
            AiFindTarget::Todo(todo) => {
                self.show_ai_inspector_tab(super::AiInspectorTab::Plan);
                tx.scroll_center_in("ai-plan-scroll", format!("ai-plan-inspector-{todo}"));
            }
            AiFindTarget::Item(item) => {
                self.expand_ai_branch_context_for_item(item);
                let target = match hit.field {
                    AiFindField::AssistantText
                    | AiFindField::ReasoningText
                    | AiFindField::CompactionSummary => format!("ai-find-hit-{id}"),
                    _ => format!("ai-item-{item}"),
                };
                tx.scroll_center_in("ai-messages", target);
            }
        }
        tx.announce(
            format!("第 {} 个匹配，共 {} 个", index + 1, view.len()),
            LiveRegion::Polite,
        );
        tx.animated();
    }
}

fn collect_matches(items: &[AgentItem], todos: &[AgentTodo], query: &str) -> Vec<AiFindMatch> {
    let mut matches = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let target = AiFindTarget::Item(index);
        match item {
            AgentItem::User { text, .. } => {
                push_plain(&mut matches, target, AiFindField::UserText, text, query);
            }
            AgentItem::Assistant { text, .. } => {
                push_markdown(
                    &mut matches,
                    target,
                    AiFindField::AssistantText,
                    text,
                    query,
                );
            }
            AgentItem::Compaction { summary, error, .. } => {
                push_markdown(
                    &mut matches,
                    target,
                    AiFindField::CompactionSummary,
                    summary,
                    query,
                );
                if let Some(error) = error.as_deref().map(str::trim) {
                    push_plain(
                        &mut matches,
                        target,
                        AiFindField::CompactionError,
                        error,
                        query,
                    );
                }
            }
            AgentItem::Reasoning { text, .. } => {
                push_markdown(
                    &mut matches,
                    target,
                    AiFindField::ReasoningText,
                    text,
                    query,
                );
            }
            AgentItem::Tool {
                name,
                status,
                title,
                detail,
                command,
                subtask,
                duration_ms,
            } => {
                let command = command
                    .as_deref()
                    .filter(|_| subtask.is_none())
                    .map(str::trim)
                    .filter(|command| !command.is_empty());
                let activity = tool_activity_text(name, status, title, command, *duration_ms);
                push_plain(
                    &mut matches,
                    target,
                    AiFindField::ToolActivity,
                    &activity,
                    query,
                );
                let sanitized = detail
                    .as_deref()
                    .map(sanitize_terminal_output)
                    .map(|detail| {
                        if subtask.is_some() {
                            task_result_text(&detail)
                        } else {
                            detail
                        }
                    })
                    .unwrap_or_default();
                let has_detail = !sanitized.trim().is_empty();
                if has_detail {
                    let (preview, _) = output_preview(&sanitized);
                    push_plain(
                        &mut matches,
                        target,
                        AiFindField::ToolDetail,
                        &preview,
                        query,
                    );
                } else if let Some(command) = command {
                    push_plain(
                        &mut matches,
                        target,
                        AiFindField::ToolCommand,
                        &format!("$ {command}"),
                        query,
                    );
                }
            }
            AgentItem::Error { message, .. } => {
                push_plain(
                    &mut matches,
                    target,
                    AiFindField::ErrorMessage,
                    message,
                    query,
                );
            }
            AgentItem::Aborted => {}
        }
    }
    for (index, todo) in todos.iter().enumerate() {
        push_plain(
            &mut matches,
            AiFindTarget::Todo(index),
            AiFindField::TodoContent,
            &todo.content,
            query,
        );
    }
    matches
}

fn push_plain(
    matches: &mut Vec<AiFindMatch>,
    target: AiFindTarget,
    field: AiFindField,
    text: &str,
    query: &str,
) {
    for range in find_ranges(text, query, FindOptions::default()) {
        matches.push(AiFindMatch {
            target,
            field,
            ranges: vec![range],
        });
    }
}

fn push_markdown(
    matches: &mut Vec<AiFindMatch>,
    target: AiFindTarget,
    field: AiFindField,
    text: &str,
    query: &str,
) {
    for ranges in find_markdown(text, query, Case::Insensitive) {
        matches.push(AiFindMatch {
            target,
            field,
            ranges,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deveco_agent::AgentTodoStatus;

    fn user(text: &str) -> AgentItem {
        AgentItem::User {
            text: text.to_owned(),
            context: Vec::new(),
            message_id: None,
            images: Vec::new(),
        }
    }

    fn assistant(text: &str) -> AgentItem {
        AgentItem::Assistant {
            text: text.to_owned(),
            streaming: false,
        }
    }

    fn tool(name: &str, title: &str, detail: Option<&str>, command: Option<&str>) -> AgentItem {
        AgentItem::Tool {
            name: name.to_owned(),
            status: "completed".to_owned(),
            title: title.to_owned(),
            detail: detail.map(ToOwned::to_owned),
            command: command.map(ToOwned::to_owned),
            subtask: None,
            duration_ms: None,
        }
    }

    #[test]
    fn finds_plain_and_markdown_text_with_visible_ranges() {
        let items = vec![
            user("定位 Needle 配置"),
            assistant("结果在 **needle** 与 `needle` 中"),
            AgentItem::Reasoning {
                text: "先查 NEEDLE".to_owned(),
                streaming: false,
            },
            AgentItem::Error {
                message: "needle 连接失败".to_owned(),
                model: None,
                provider_id: None,
            },
        ];
        let matches = collect_matches(&items, &[], "needle");
        assert_eq!(matches.len(), 5);
        assert_eq!(matches[0].target, AiFindTarget::Item(0));
        assert_eq!(matches[0].field, AiFindField::UserText);
        assert_eq!(items_text(&items, &matches[0]), "Needle");
        for hit in matches
            .iter()
            .filter(|hit| hit.field == AiFindField::AssistantText)
        {
            let shown = hit
                .ranges
                .iter()
                .map(|range| &items[1].markdown_text()[range.clone()])
                .collect::<String>();
            assert_eq!(shown.to_lowercase(), "needle");
        }
    }

    #[test]
    fn finds_tool_activity_displayed_command_and_sanitized_output() {
        let items = vec![
            tool("bash", "运行构建", None, Some("cargo build")),
            tool(
                "read",
                "读取结果",
                Some("\u{1b}[31mBuild failed\u{1b}[0m"),
                None,
            ),
        ];
        let activity = collect_matches(&items, &[], "build");
        assert_eq!(
            activity.iter().map(|hit| hit.field).collect::<Vec<_>>(),
            vec![
                AiFindField::ToolActivity,
                AiFindField::ToolCommand,
                AiFindField::ToolDetail
            ]
        );
        let detail = activity.last().expect("detail match");
        let rendered = sanitize_terminal_output("Build failed");
        assert_eq!(&rendered[detail.ranges[0].clone()], "Build");
    }

    #[test]
    fn finds_plan_items_after_transcript_items() {
        let todos = vec![AgentTodo {
            content: "补齐会话查找".to_owned(),
            status: AgentTodoStatus::InProgress,
        }];
        let matches = collect_matches(&[user("开始")], &todos, "查找");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].target, AiFindTarget::Todo(0));
        assert_eq!(matches[0].field, AiFindField::TodoContent);
        let plan_range = 12..18;
        assert_eq!(
            matches[0].ranges.as_slice(),
            std::slice::from_ref(&plan_range)
        );
        assert_eq!(&todos[0].content[matches[0].ranges[0].clone()], "查找");
    }

    #[test]
    fn empty_queries_and_non_matching_fields_return_nothing() {
        let items = vec![user("alpha"), assistant("beta")];
        assert!(collect_matches(&items, &[], "").is_empty());
        assert!(collect_matches(&items, &[], "gamma").is_empty());
    }

    #[test]
    fn view_highlights_mark_only_the_current_hit() {
        let first = 0..3;
        let second = 4..7;
        let matches: Rc<[AiFindMatch]> = Rc::from([
            AiFindMatch {
                target: AiFindTarget::Item(0),
                field: AiFindField::AssistantText,
                ranges: vec![first],
            },
            AiFindMatch {
                target: AiFindTarget::Item(0),
                field: AiFindField::AssistantText,
                ranges: vec![second],
            },
        ]);
        let view = AiFindView {
            matches,
            active: Some(1),
        };
        let hits = view.markdown_highlights(AiFindTarget::Item(0), AiFindField::AssistantText);
        assert_eq!(hits.len(), 2);
        assert!(!hits[0].active);
        assert!(hits[1].active);
        assert!(view.active_is(AiFindTarget::Item(0), AiFindField::AssistantText));
        assert!(view.item_has_active(0));
        assert!(!view.item_has_active(1));
    }

    fn items_text<'a>(items: &'a [AgentItem], hit: &AiFindMatch) -> &'a str {
        match (&items[0], hit.field) {
            (AgentItem::User { text, .. }, AiFindField::UserText) => &text[hit.ranges[0].clone()],
            _ => panic!("unexpected item field"),
        }
    }

    trait MarkdownText {
        fn markdown_text(&self) -> &str;
    }

    impl MarkdownText for AgentItem {
        fn markdown_text(&self) -> &str {
            match self {
                AgentItem::Assistant { text, .. } => text,
                _ => "",
            }
        }
    }
}
