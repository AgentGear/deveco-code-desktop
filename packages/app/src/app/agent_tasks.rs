use std::collections::HashMap;

use deveco_agent::{AgentHistoryItem, AgentSubtask, AgentTodo, AgentUpdate};
use rune::TextEdit;

use super::{
    AgentItem, PermissionRequest, QuestionRequest, close_agent_streaming, normalize_agent_tools,
};

const MAX_TASK_ITEMS: usize = 500;

#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct AgentTaskView {
    pub(super) loading: bool,
    pub(super) error: Option<String>,
    pub(super) items: Vec<AgentItem>,
    pub(super) todos: Vec<AgentTodo>,
    pub(super) permissions: Vec<PermissionRequest>,
    pub(super) questions: Vec<QuestionRequest>,
    pub(super) busy: bool,
    pub(super) attention: Option<String>,
    pub(super) cancel_pending: bool,
    pub(super) cancelled: bool,
    pub(super) runtime_failed: bool,
    parts: HashMap<String, usize>,
}

impl AgentTaskView {
    pub(super) fn apply_text_delta(&mut self, part_id: &str, delta: &str) {
        let index = self.assistant_item(part_id);
        if let Some(AgentItem::Assistant {
            text, streaming, ..
        }) = self.items.get_mut(index)
        {
            text.push_str(delta);
            *streaming = true;
        }
    }

    pub(super) fn apply_text_part(&mut self, part_id: &str, text: String) {
        let index = self.assistant_item(part_id);
        if let Some(AgentItem::Assistant { text: content, .. }) = self.items.get_mut(index) {
            *content = text;
        }
    }

    pub(super) fn apply_reasoning_delta(&mut self, part_id: &str, delta: &str) {
        let index = self.reasoning_item(part_id);
        if let Some(AgentItem::Reasoning { text, streaming }) = self.items.get_mut(index) {
            text.push_str(delta);
            *streaming = true;
        }
    }

    pub(super) fn apply_reasoning_part(&mut self, part_id: &str, text: String) {
        let index = self.reasoning_item(part_id);
        if let Some(AgentItem::Reasoning { text: content, .. }) = self.items.get_mut(index) {
            *content = text;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_tool(
        &mut self,
        part_id: &str,
        name: String,
        status: String,
        title: String,
        detail: Option<String>,
        command: Option<String>,
        subtask: Option<AgentSubtask>,
        duration_ms: Option<u64>,
    ) {
        let next = AgentItem::Tool {
            name,
            status,
            title,
            detail,
            command,
            subtask,
            duration_ms,
        };
        if let Some(index) = self.parts.get(part_id).copied() {
            if let Some(slot) = self.items.get_mut(index) {
                *slot = next;
            }
            return;
        }
        self.ensure_capacity();
        let index = self.items.len();
        self.items.push(next);
        self.parts.insert(part_id.to_owned(), index);
    }

    pub(super) fn apply_todos(&mut self, todos: Vec<AgentTodo>) {
        self.todos = todos;
    }

    pub(super) fn apply_busy(&mut self) {
        self.busy = true;
        self.cancelled = false;
        self.runtime_failed = false;
    }

    pub(super) fn apply_idle(&mut self) {
        self.busy = false;
        self.attention = None;
        if self.cancel_pending {
            self.cancelled = true;
            self.cancel_pending = false;
        }
        for item in &mut self.items {
            match item {
                AgentItem::Assistant { streaming, .. } | AgentItem::Reasoning { streaming, .. } => {
                    *streaming = false
                }
                _ => {}
            }
        }
        normalize_agent_tools(&mut self.items);
    }

    pub(super) fn apply_attention(&mut self, message: String) {
        self.busy = true;
        self.attention = Some(message);
    }

    pub(super) fn apply_error(&mut self, message: String) {
        self.busy = false;
        self.attention = None;
        self.cancel_pending = false;
        self.cancelled = false;
        self.runtime_failed = true;
        close_agent_streaming(&mut self.items);
        normalize_agent_tools(&mut self.items);
        self.ensure_capacity();
        self.items.push(AgentItem::Error {
            message,
            model: None,
            provider_id: None,
        });
    }

    pub(super) fn begin_cancel(&mut self) -> bool {
        if self.cancel_pending {
            return false;
        }
        self.cancel_pending = true;
        self.cancelled = false;
        true
    }

    pub(super) fn apply_history(&mut self, items: Vec<AgentHistoryItem>, todos: Vec<AgentTodo>) {
        let mut live = self
            .parts
            .iter()
            .filter_map(|(part_id, index)| {
                self.items
                    .get(*index)
                    .cloned()
                    .map(|item| (*index, part_id.clone(), item))
            })
            .collect::<Vec<_>>();
        live.sort_by_key(|(index, _, _)| *index);

        let mut merged = Vec::with_capacity(items.len() + live.len());
        let mut parts = HashMap::new();
        for item in items {
            let (item, part_id) = history_item(item);
            let item = if let Some(part_id) = part_id.as_deref()
                && let Some(position) = live
                    .iter()
                    .position(|(_, live_part_id, _)| live_part_id == part_id)
            {
                let (_, _, live_item) = live.remove(position);
                merge_history_and_live(item, live_item)
            } else {
                item
            };
            let index = merged.len();
            merged.push(item);
            if let Some(part_id) = part_id {
                parts.insert(part_id, index);
            }
        }
        for (_, part_id, item) in live {
            let index = merged.len();
            if index >= MAX_TASK_ITEMS {
                break;
            }
            merged.push(item);
            parts.insert(part_id, index);
        }

        self.items = merged;
        self.parts = parts;
        self.todos = todos;
        self.loading = false;
        self.error = None;
        self.runtime_failed = false;
    }

    pub(super) fn add_permission(
        &mut self,
        session_id: &str,
        request_id: String,
        permission: String,
        patterns: Vec<String>,
        preview: Option<String>,
    ) {
        if self
            .permissions
            .iter()
            .any(|request| request.request_id == request_id)
        {
            return;
        }
        self.permissions.push(PermissionRequest {
            session_id: Some(session_id.to_owned()),
            request_id,
            permission,
            patterns,
            preview,
            pending: false,
            error: None,
        });
    }

    pub(super) fn add_question(
        &mut self,
        session_id: &str,
        request_id: String,
        questions: Vec<deveco_agent::AgentQuestion>,
    ) {
        if self
            .questions
            .iter()
            .any(|request| request.request_id == request_id)
        {
            return;
        }
        let answers = questions.iter().map(|_| TextEdit::new("")).collect();
        let selections = questions.iter().map(|_| Vec::new()).collect();
        self.questions.push(QuestionRequest {
            session_id: Some(session_id.to_owned()),
            request_id,
            questions,
            answers,
            selections,
            pending: false,
            error: None,
        });
    }

    pub(super) fn fail_request(&mut self, request_id: &str, message: &str) -> bool {
        if let Some(request) = self
            .permissions
            .iter_mut()
            .find(|request| request.request_id == request_id)
        {
            request.pending = false;
            request.error = Some(message.to_owned());
            return true;
        }
        if let Some(request) = self
            .questions
            .iter_mut()
            .find(|request| request.request_id == request_id)
        {
            request.pending = false;
            request.error = Some(message.to_owned());
            return true;
        }
        false
    }

    pub(super) fn resolve_request(&mut self, request_id: &str) {
        self.permissions
            .retain(|request| request.request_id != request_id);
        self.questions
            .retain(|request| request.request_id != request_id);
    }

    /// 清空挂在子会话上的权限 / 提问请求，返回被清理的 `request_id`。
    ///
    /// 与主会话相同：子会话被中止或出错时上游只中断挂起的 ask，不广播
    /// `permission.replied` / `question.rejected`，等不到 `RequestResolved`
    /// 的卡片会一直留在任务面板里并让子 Agent 看起来仍在等待确认。
    pub(super) fn clear_pending_requests(&mut self) -> Vec<String> {
        let cleared = self
            .permissions
            .iter()
            .map(|request| request.request_id.clone())
            .chain(
                self.questions
                    .iter()
                    .map(|request| request.request_id.clone()),
            )
            .collect::<Vec<_>>();
        self.permissions.clear();
        self.questions.clear();
        cleared
    }

    fn assistant_item(&mut self, part_id: &str) -> usize {
        if let Some(index) = self.parts.get(part_id).copied() {
            if !matches!(self.items.get(index), Some(AgentItem::Assistant { .. })) {
                let text = match self.items.get(index) {
                    Some(AgentItem::Reasoning { text, .. }) => text.clone(),
                    _ => String::new(),
                };
                if let Some(slot) = self.items.get_mut(index) {
                    *slot = AgentItem::Assistant {
                        text,
                        streaming: true,
                    };
                }
            }
            return index;
        }
        self.ensure_capacity();
        let index = self.items.len();
        self.items.push(AgentItem::Assistant {
            text: String::new(),
            streaming: true,
        });
        self.parts.insert(part_id.to_owned(), index);
        index
    }

    fn reasoning_item(&mut self, part_id: &str) -> usize {
        if let Some(index) = self.parts.get(part_id).copied() {
            if !matches!(self.items.get(index), Some(AgentItem::Reasoning { .. })) {
                let text = match self.items.get(index) {
                    Some(AgentItem::Assistant { text, .. }) => text.clone(),
                    _ => String::new(),
                };
                if let Some(slot) = self.items.get_mut(index) {
                    *slot = AgentItem::Reasoning {
                        text,
                        streaming: true,
                    };
                }
            }
            return index;
        }
        self.ensure_capacity();
        let index = self.items.len();
        self.items.push(AgentItem::Reasoning {
            text: String::new(),
            streaming: true,
        });
        self.parts.insert(part_id.to_owned(), index);
        index
    }

    fn ensure_capacity(&mut self) {
        if self.items.len() < MAX_TASK_ITEMS {
            return;
        }
        self.items.remove(0);
        self.parts.retain(|_, index| {
            if *index == 0 {
                return false;
            }
            *index -= 1;
            true
        });
    }
}

fn history_item(item: AgentHistoryItem) -> (AgentItem, Option<String>) {
    match item {
        AgentHistoryItem::Assistant { text, part_id } => (
            AgentItem::Assistant {
                text,
                streaming: false,
            },
            part_id,
        ),
        AgentHistoryItem::Reasoning { text, part_id } => (
            AgentItem::Reasoning {
                text,
                streaming: false,
            },
            part_id,
        ),
        AgentHistoryItem::Tool {
            name,
            status,
            title,
            detail,
            command,
            subtask,
            duration_ms,
            part_id,
        } => (
            AgentItem::Tool {
                name,
                status,
                title,
                detail,
                command,
                subtask,
                duration_ms,
            },
            part_id,
        ),
        item => (AgentItem::from(item), None),
    }
}

fn merge_history_and_live(history: AgentItem, live: AgentItem) -> AgentItem {
    match (history, live) {
        (
            AgentItem::Assistant {
                text: history_text, ..
            },
            AgentItem::Assistant {
                text: live_text,
                streaming,
            },
        ) => {
            if streaming || live_text.len() >= history_text.len() {
                AgentItem::Assistant {
                    text: live_text,
                    streaming,
                }
            } else {
                AgentItem::Assistant {
                    text: history_text,
                    streaming: false,
                }
            }
        }
        (
            AgentItem::Reasoning {
                text: history_text, ..
            },
            AgentItem::Reasoning {
                text: live_text,
                streaming,
            },
        ) => {
            if streaming || live_text.len() >= history_text.len() {
                AgentItem::Reasoning {
                    text: live_text,
                    streaming,
                }
            } else {
                AgentItem::Reasoning {
                    text: history_text,
                    streaming: false,
                }
            }
        }
        (history @ AgentItem::Tool { .. }, live @ AgentItem::Tool { .. }) => {
            let keep_live = match (&history, &live) {
                (
                    AgentItem::Tool {
                        status: history_status,
                        ..
                    },
                    AgentItem::Tool { status, .. },
                ) => tool_status_rank(status) >= tool_status_rank(history_status),
                _ => true,
            };
            if keep_live { live } else { history }
        }
        (_, live) => live,
    }
}

fn tool_status_rank(status: &str) -> u8 {
    match status {
        "completed" | "error" => 3,
        "running" => 2,
        "pending" => 1,
        _ => 0,
    }
}

pub(super) fn update_session_id(update: &AgentUpdate) -> Option<&str> {
    match update {
        AgentUpdate::SessionBusy { session_id }
        | AgentUpdate::SessionIdle { session_id }
        | AgentUpdate::TextDelta { session_id, .. }
        | AgentUpdate::TextPart { session_id, .. }
        | AgentUpdate::ReasoningDelta { session_id, .. }
        | AgentUpdate::ReasoningPart { session_id, .. }
        | AgentUpdate::Attention { session_id, .. }
        | AgentUpdate::ToolUpdate { session_id, .. }
        | AgentUpdate::TodoUpdated { session_id, .. }
        | AgentUpdate::SessionHistoryStarted { session_id }
        | AgentUpdate::SessionHistoryLoaded { session_id, .. }
        | AgentUpdate::SessionHistoryFailed { session_id, .. }
        | AgentUpdate::PermissionAsked { session_id, .. }
        | AgentUpdate::QuestionAsked { session_id, .. }
        | AgentUpdate::RequestResolved { session_id, .. }
        | AgentUpdate::RequestReplyFailed { session_id, .. } => Some(session_id.as_str()),
        AgentUpdate::SessionError { session_id, .. } => session_id.as_deref(),
        _ => None,
    }
}

pub(super) fn normalize_agent_subtasks(items: &mut [AgentItem]) -> bool {
    let mut changed = false;
    for item in items {
        let AgentItem::Tool {
            name,
            title,
            detail,
            subtask,
            ..
        } = item
        else {
            continue;
        };
        if !is_subtask_tool_name(name) {
            continue;
        }
        let task_id = detail
            .as_deref()
            .and_then(task_session_id_from_output)
            .or_else(|| task_session_id_from_output(title.as_str()));
        if subtask.is_none() && task_id.is_none() {
            continue;
        }
        let entry = subtask.get_or_insert_with(AgentSubtask::default);
        if entry.session_id.is_none()
            && let Some(task_id) = task_id
        {
            entry.session_id = Some(task_id.to_owned());
            changed = true;
        }
        if entry
            .description
            .as_deref()
            .is_none_or(|description| description.trim().is_empty())
        {
            let description = title.trim();
            if !description.is_empty() {
                entry.description = Some(description.to_owned());
                changed = true;
            }
        }
    }
    changed
}

fn is_subtask_tool_name(name: &str) -> bool {
    let normalized = name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    normalized == "task" || normalized == "subtask"
}

fn task_session_id_from_output(text: &str) -> Option<&str> {
    let mut rest = text;
    while let Some(open) = rest.find("<task") {
        let after = &rest[open + 5..];
        let tag_end = after.find('>')?;
        let tag = &after[..tag_end];
        for token in tag.split_whitespace() {
            let Some(value) = token.strip_prefix("id=") else {
                continue;
            };
            let value = value
                .strip_prefix('"')
                .and_then(|value| value.strip_suffix('"'))
                .or_else(|| {
                    value
                        .strip_prefix('\'')
                        .and_then(|value| value.strip_suffix('\''))
                })
                .unwrap_or(value)
                .trim();
            if !value.is_empty() {
                return Some(value);
            }
        }
        rest = &after[tag_end + 1..];
    }
    None
}

pub(super) fn task_result_text(detail: &str) -> String {
    let detail = detail.trim();
    for (open, close) in [
        ("<task_result>", "</task_result>"),
        ("<task_error>", "</task_error>"),
    ] {
        if let Some(start) = detail.find(open) {
            let after = &detail[start + open.len()..];
            if let Some(end) = after.rfind(close) {
                return after[..end].trim().to_owned();
            }
        }
    }
    if let Some(rest) = detail.strip_prefix("<task")
        && rest.starts_with(|character: char| character == '>' || character.is_whitespace())
        && let Some(open_end) = rest.find('>')
    {
        let after = rest[open_end + 1..].trim_end();
        return after
            .strip_suffix("</task>")
            .unwrap_or(after)
            .trim()
            .to_owned();
    }
    detail.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history_tool(part_id: &str, status: &str, output: Option<&str>) -> AgentHistoryItem {
        AgentHistoryItem::Tool {
            name: "read".to_owned(),
            status: status.to_owned(),
            title: "读取文件".to_owned(),
            detail: output.map(ToOwned::to_owned),
            command: None,
            subtask: None,
            duration_ms: None,
            part_id: Some(part_id.to_owned()),
        }
    }

    #[test]
    fn recovers_legacy_task_metadata_from_tool_output() {
        let mut items = vec![AgentItem::Tool {
            name: "task".to_owned(),
            status: "completed".to_owned(),
            title: "review changes [commit|branch|pr]".to_owned(),
            detail: Some(
                "<task id=\"ses_child123\" state=\"completed\">\n<task_result>done</task_result>\n</task>"
                    .to_owned(),
            ),
            command: Some("review".to_owned()),
            subtask: None,
            duration_ms: None,
        }];
        assert!(normalize_agent_subtasks(&mut items));
        let AgentItem::Tool {
            subtask: Some(subtask),
            ..
        } = &items[0]
        else {
            panic!("legacy task should recover subtask metadata");
        };
        assert_eq!(subtask.session_id.as_deref(), Some("ses_child123"));
        assert_eq!(
            subtask.description.as_deref(),
            Some("review changes [commit|branch|pr]")
        );
        assert!(!normalize_agent_subtasks(&mut items));
    }

    #[test]
    fn task_output_strips_xml_wrappers() {
        assert_eq!(
            task_result_text(
                "<task id=\"ses_child\" state=\"completed\">\n<task_result>\n找到了 2 个问题\n</task_result>\n</task>"
            ),
            "找到了 2 个问题"
        );
        assert_eq!(
            task_result_text(
                "<task id='ses_child' state='error'>\n<task_error>执行失败</task_error>\n</task>"
            ),
            "执行失败"
        );
        assert_eq!(
            task_result_text("<task_result>探索完成</task_result>"),
            "探索完成"
        );
        assert_eq!(
            task_result_text("<task_error>执行失败</task_error>"),
            "执行失败"
        );
        assert_eq!(
            task_result_text("<task id=\"ses_child\">普通结果</task>"),
            "普通结果"
        );
        assert_eq!(task_result_text("普通输出"), "普通输出");
    }

    #[test]
    fn subtask_normalization_fills_missing_fields_without_touching_other_tools() {
        let mut items = vec![
            AgentItem::Tool {
                name: "task".to_owned(),
                status: "running".to_owned(),
                title: "检查渲染".to_owned(),
                detail: None,
                command: None,
                subtask: Some(AgentSubtask {
                    session_id: None,
                    agent: Some("explore".to_owned()),
                    description: None,
                    prompt: Some("读取组件".to_owned()),
                    background: false,
                }),
                duration_ms: None,
            },
            AgentItem::Tool {
                name: "bash".to_owned(),
                status: "completed".to_owned(),
                title: "<task id=\"not_a_task\">".to_owned(),
                detail: Some("<task id=\"not_a_task\">".to_owned()),
                command: None,
                subtask: None,
                duration_ms: None,
            },
            AgentItem::Tool {
                name: "task".to_owned(),
                status: "completed".to_owned(),
                title: "没有会话标识".to_owned(),
                detail: Some("<task_result>done</task_result>".to_owned()),
                command: None,
                subtask: None,
                duration_ms: None,
            },
        ];
        assert!(normalize_agent_subtasks(&mut items));
        let AgentItem::Tool {
            subtask: Some(subtask),
            ..
        } = &items[0]
        else {
            panic!("existing subtask should be preserved");
        };
        assert_eq!(subtask.agent.as_deref(), Some("explore"));
        assert_eq!(subtask.description.as_deref(), Some("检查渲染"));
        assert!(matches!(&items[1], AgentItem::Tool { subtask: None, .. }));
        assert!(matches!(&items[2], AgentItem::Tool { subtask: None, .. }));
    }

    #[test]
    fn streams_text_tools_plan_and_completion_inside_one_child_view() {
        let mut view = AgentTaskView::default();
        view.apply_busy();
        view.apply_text_delta("prt_text", "# 结果\n");
        view.apply_text_delta("prt_text", "- 完成");
        view.apply_tool(
            "prt_tool",
            "read".to_owned(),
            "running".to_owned(),
            "读取文件".to_owned(),
            None,
            None,
            None,
            None,
        );
        view.apply_todos(vec![AgentTodo {
            content: "检查实现".to_owned(),
            status: deveco_agent::AgentTodoStatus::InProgress,
        }]);

        assert!(view.busy);
        assert_eq!(
            view.items,
            vec![
                AgentItem::Assistant {
                    text: "# 结果\n- 完成".to_owned(),
                    streaming: true,
                },
                AgentItem::Tool {
                    name: "read".to_owned(),
                    status: "running".to_owned(),
                    title: "读取文件".to_owned(),
                    detail: None,
                    command: None,
                    subtask: None,
                    duration_ms: None,
                },
            ]
        );
        assert_eq!(view.todos.len(), 1);

        view.apply_tool(
            "prt_tool",
            "read".to_owned(),
            "completed".to_owned(),
            "读取文件".to_owned(),
            Some("ok".to_owned()),
            None,
            None,
            None,
        );
        view.apply_idle();

        assert!(!view.busy);
        assert_eq!(view.items.len(), 2);
        assert!(matches!(
            &view.items[1],
            AgentItem::Tool {
                status,
                detail: Some(detail),
                ..
            } if status == "completed" && detail == "ok"
        ));
        assert!(matches!(
            &view.items[0],
            AgentItem::Assistant { streaming, .. } if !streaming
        ));
    }

    #[test]
    fn history_restores_part_ids_so_late_events_update_without_duplicates() {
        let mut view = AgentTaskView::default();
        view.apply_text_delta("prt_text", "实时");
        view.apply_tool(
            "prt_tool",
            "read".to_owned(),
            "running".to_owned(),
            "读取文件".to_owned(),
            None,
            None,
            None,
            None,
        );

        view.apply_history(
            vec![
                AgentHistoryItem::User {
                    text: "检查文件".to_owned(),
                    context: Vec::new(),
                    message_id: None,
                },
                AgentHistoryItem::Assistant {
                    text: "历史".to_owned(),
                    part_id: Some("prt_text".to_owned()),
                },
                history_tool("prt_tool", "pending", None),
            ],
            vec![AgentTodo {
                content: "读取".to_owned(),
                status: deveco_agent::AgentTodoStatus::Pending,
            }],
        );
        view.apply_text_delta("prt_text", "更新");
        view.apply_tool(
            "prt_tool",
            "read".to_owned(),
            "completed".to_owned(),
            "读取文件".to_owned(),
            Some("完成".to_owned()),
            None,
            None,
            None,
        );

        assert!(!view.loading);
        assert_eq!(view.items.len(), 3);
        assert!(matches!(
            &view.items[1],
            AgentItem::Assistant { text, .. } if text == "实时更新"
        ));
        assert!(matches!(
            &view.items[2],
            AgentItem::Tool { status, .. } if status == "completed"
        ));
    }

    #[test]
    fn streams_reasoning_and_merges_history_by_part_id() {
        let mut view = AgentTaskView::default();
        view.apply_reasoning_delta("prt_reason", "先检查");
        view.apply_reasoning_delta("prt_reason", "事件顺序");
        assert_eq!(
            view.items,
            vec![AgentItem::Reasoning {
                text: "先检查事件顺序".to_owned(),
                streaming: true,
            }]
        );

        view.apply_history(
            vec![AgentHistoryItem::Reasoning {
                text: "已有历史".to_owned(),
                part_id: Some("prt_reason".to_owned()),
            }],
            Vec::new(),
        );
        assert!(matches!(
            &view.items[0],
            AgentItem::Reasoning { text, streaming }
                if text == "先检查事件顺序" && *streaming
        ));

        view.apply_reasoning_part("prt_reason", "最终思考".to_owned());
        view.apply_idle();
        assert_eq!(
            view.items,
            vec![AgentItem::Reasoning {
                text: "最终思考".to_owned(),
                streaming: false,
            }]
        );
    }

    #[test]
    fn child_permissions_and_questions_resolve_independently() {
        let mut view = AgentTaskView::default();
        view.add_permission(
            "ses_child",
            "per_1".to_owned(),
            "bash".to_owned(),
            vec!["cargo test".to_owned()],
            None,
        );
        view.add_question("ses_child", "que_1".to_owned(), Vec::new());
        view.add_permission(
            "ses_child",
            "per_1".to_owned(),
            "bash".to_owned(),
            vec!["cargo test".to_owned()],
            None,
        );

        assert_eq!(view.permissions.len(), 1);
        assert_eq!(view.permissions[0].session_id.as_deref(), Some("ses_child"));
        assert_eq!(view.questions.len(), 1);

        view.resolve_request("per_1");
        assert!(view.permissions.is_empty());
        assert_eq!(view.questions.len(), 1);
        view.resolve_request("que_1");
        assert!(view.questions.is_empty());
    }

    #[test]
    fn failed_request_reply_restores_pending_request_for_retry() {
        let mut view = AgentTaskView::default();
        view.add_permission(
            "ses_child",
            "per_1".to_owned(),
            "bash".to_owned(),
            vec!["cargo test".to_owned()],
            None,
        );
        view.add_question("ses_child", "que_1".to_owned(), Vec::new());
        view.permissions[0].pending = true;
        view.questions[0].pending = true;

        assert!(view.fail_request("per_1", "服务未连接"));
        assert!(!view.permissions[0].pending);
        assert_eq!(view.permissions[0].error.as_deref(), Some("服务未连接"));
        assert!(view.questions[0].pending);
        assert!(view.questions[0].error.is_none());

        assert!(view.fail_request("que_1", "提交问题回答失败"));
        assert!(!view.questions[0].pending);
        assert_eq!(view.questions[0].error.as_deref(), Some("提交问题回答失败"));
        assert!(!view.fail_request("missing", "无匹配请求"));
    }

    #[test]
    fn cancellation_is_idempotent_until_the_child_session_becomes_idle() {
        let mut view = AgentTaskView::default();
        view.apply_busy();
        view.apply_tool(
            "prt_tool",
            "read".to_owned(),
            "running".to_owned(),
            "读取文件".to_owned(),
            None,
            None,
            None,
            None,
        );
        assert!(view.begin_cancel());
        assert!(view.cancel_pending);
        assert!(!view.begin_cancel());

        view.apply_attention("仍在运行".to_owned());
        assert!(view.cancel_pending);

        view.apply_idle();
        assert!(!view.cancel_pending);
        assert!(view.cancelled);
        assert!(!view.busy);
        assert!(!view.runtime_failed);
        assert!(matches!(
            view.items.last(),
            Some(AgentItem::Tool { status, .. }) if status == "cancelled"
        ));

        view.apply_error("子会话错误".to_owned());
        assert!(!view.cancel_pending);
        assert!(view.runtime_failed);
        assert!(matches!(view.items.last(), Some(AgentItem::Error { .. })));
    }

    #[test]
    fn clearing_pending_requests_returns_removed_ids_and_empties_both_lists() {
        let mut view = AgentTaskView::default();
        view.add_permission(
            "ses_child",
            "per_1".to_owned(),
            "bash".to_owned(),
            vec!["cargo test".to_owned()],
            None,
        );
        view.add_permission(
            "ses_child",
            "per_2".to_owned(),
            "write".to_owned(),
            Vec::new(),
            None,
        );
        view.add_question("ses_child", "que_1".to_owned(), Vec::new());

        let cleared = view.clear_pending_requests();
        assert_eq!(
            cleared,
            vec!["per_1".to_owned(), "per_2".to_owned(), "que_1".to_owned()]
        );
        assert!(view.permissions.is_empty());
        assert!(view.questions.is_empty());
        assert!(view.clear_pending_requests().is_empty());
    }

    #[test]
    fn error_settles_streaming_text_and_running_tools_in_child_view() {
        let mut view = AgentTaskView::default();
        view.apply_busy();
        view.apply_reasoning_delta("prt_reasoning", "先确认入口文件的位置");
        view.apply_text_delta("prt_text", "正在定位入口文件");
        view.apply_tool(
            "prt_tool",
            "read".to_owned(),
            "running".to_owned(),
            "读取 src/index.ts".to_owned(),
            None,
            None,
            None,
            None,
        );
        view.apply_tool(
            "prt_done",
            "grep".to_owned(),
            "completed".to_owned(),
            "搜索入口引用".to_owned(),
            None,
            None,
            None,
            None,
        );

        view.apply_error("子 Agent 请求失败".to_owned());

        assert!(!view.busy);
        assert!(view.runtime_failed);
        assert!(matches!(
            view.items.first(),
            Some(AgentItem::Reasoning {
                streaming: false,
                text,
            }) if text == "先确认入口文件的位置"
        ));
        assert!(matches!(
            view.items.get(1),
            Some(AgentItem::Assistant {
                streaming: false,
                text,
            }) if text == "正在定位入口文件"
        ));
        assert!(matches!(
            view.items.get(2),
            Some(AgentItem::Tool { status, .. }) if status == "cancelled"
        ));
        assert!(matches!(
            view.items.get(3),
            Some(AgentItem::Tool { status, .. }) if status == "completed"
        ));
        assert!(matches!(
            view.items.last(),
            Some(AgentItem::Error { message, .. }) if message == "子 Agent 请求失败"
        ));
    }
}
