use std::collections::HashMap;

use super::{AgentItem, AgentTaskView};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BackgroundTaskState {
    Running,
    Attention,
    Cancelling,
    Pending,
    Completed,
    Failed,
    Cancelled,
}

impl BackgroundTaskState {
    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Running => "运行中",
            Self::Attention => "待处理",
            Self::Cancelling => "正在取消",
            Self::Pending => "等待中",
            Self::Completed => "已完成",
            Self::Failed => "失败",
            Self::Cancelled => "已取消",
        }
    }

    pub(super) fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Running | Self::Attention | Self::Cancelling | Self::Pending
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BackgroundTaskRow {
    pub(super) item_index: usize,
    pub(super) session_id: Option<String>,
    pub(super) label: String,
    pub(super) agent: String,
    pub(super) state: BackgroundTaskState,
    pub(super) pending_requests: usize,
}

impl BackgroundTaskRow {
    pub(super) fn can_cancel(&self) -> bool {
        self.session_id.is_some()
            && self.state.is_active()
            && self.state != BackgroundTaskState::Cancelling
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct BackgroundTaskSummary {
    pub(super) total: usize,
    pub(super) active: usize,
    pub(super) running: usize,
    pub(super) pending: usize,
    pub(super) attention: usize,
    pub(super) cancelling: usize,
    pub(super) completed: usize,
    pub(super) failed: usize,
    pub(super) cancelled: usize,
}

impl BackgroundTaskSummary {
    pub(super) fn has_active(&self) -> bool {
        self.active > 0
    }

    pub(super) fn status_text(&self) -> String {
        let mut parts = Vec::new();
        if self.running > 0 {
            parts.push(format!("{} 个运行中", self.running));
        }
        if self.pending > 0 {
            parts.push(format!("{} 个等待中", self.pending));
        }
        if self.attention > 0 {
            parts.push(format!("{} 个待处理", self.attention));
        }
        if self.cancelling > 0 {
            parts.push(format!("{} 个正在取消", self.cancelling));
        }
        if self.completed > 0 {
            parts.push(format!("{} 个已完成", self.completed));
        }
        if self.failed > 0 {
            parts.push(format!("{} 个失败", self.failed));
        }
        if self.cancelled > 0 {
            parts.push(format!("{} 个已取消", self.cancelled));
        }
        if parts.is_empty() {
            format!("{} 个任务", self.total)
        } else {
            parts.join(" · ")
        }
    }

    pub(super) fn compact_status_text(&self) -> String {
        let mut parts = Vec::new();
        if self.attention > 0 {
            parts.push(format!("{} 个待处理", self.attention));
        }
        if self.running > 0 {
            parts.push(format!("{} 个运行中", self.running));
        }
        if parts.is_empty() && self.pending > 0 {
            parts.push(format!("{} 个等待中", self.pending));
        }
        if parts.is_empty() && self.cancelling > 0 {
            parts.push(format!("{} 个正在取消", self.cancelling));
        }
        if parts.is_empty() {
            self.status_text()
        } else {
            parts.join(" · ")
        }
    }
}

pub(super) fn background_task_rows(
    items: &[AgentItem],
    views: &HashMap<String, AgentTaskView>,
) -> Vec<BackgroundTaskRow> {
    items
        .iter()
        .enumerate()
        .filter_map(|(item_index, item)| {
            let AgentItem::Tool {
                status,
                title,
                subtask: Some(subtask),
                ..
            } = item
            else {
                return None;
            };
            if !subtask.background {
                return None;
            }
            let view = subtask
                .session_id
                .as_deref()
                .and_then(|session_id| views.get(session_id));
            let pending_requests =
                view.map_or(0, |view| view.permissions.len() + view.questions.len());
            let state = if view.is_some_and(|view| view.cancel_pending) {
                BackgroundTaskState::Cancelling
            } else if pending_requests > 0 || view.is_some_and(|view| view.attention.is_some()) {
                BackgroundTaskState::Attention
            } else if view.is_some_and(|view| view.busy) {
                BackgroundTaskState::Running
            } else if view.is_some_and(|view| view.cancelled) {
                BackgroundTaskState::Cancelled
            } else if view.is_some_and(|view| view.runtime_failed) {
                BackgroundTaskState::Failed
            } else {
                state_from_tool_status(status)
            };
            let label = subtask
                .description
                .as_deref()
                .map(str::trim)
                .filter(|description| !description.is_empty())
                .unwrap_or_else(|| title.trim())
                .to_owned();
            let label = if label.is_empty() {
                "后台任务".to_owned()
            } else {
                label
            };
            let agent = subtask
                .agent
                .as_deref()
                .map(str::trim)
                .filter(|agent| !agent.is_empty())
                .unwrap_or("general")
                .to_owned();
            Some(BackgroundTaskRow {
                item_index,
                session_id: subtask.session_id.clone(),
                label,
                agent,
                state,
                pending_requests,
            })
        })
        .collect()
}

pub(super) fn background_task_summary(rows: &[BackgroundTaskRow]) -> BackgroundTaskSummary {
    let mut summary = BackgroundTaskSummary {
        total: rows.len(),
        ..BackgroundTaskSummary::default()
    };
    for row in rows {
        if row.state.is_active() {
            summary.active += 1;
        }
        match row.state {
            BackgroundTaskState::Running => summary.running += 1,
            BackgroundTaskState::Pending => summary.pending += 1,
            BackgroundTaskState::Attention => summary.attention += 1,
            BackgroundTaskState::Cancelling => summary.cancelling += 1,
            BackgroundTaskState::Completed => summary.completed += 1,
            BackgroundTaskState::Failed => summary.failed += 1,
            BackgroundTaskState::Cancelled => summary.cancelled += 1,
        }
    }
    summary
}

fn state_from_tool_status(status: &str) -> BackgroundTaskState {
    match status.trim().to_ascii_lowercase().as_str() {
        "running" | "in_progress" => BackgroundTaskState::Running,
        "completed" | "success" | "succeeded" => BackgroundTaskState::Completed,
        "error" | "failed" => BackgroundTaskState::Failed,
        _ => BackgroundTaskState::Pending,
    }
}

#[cfg(test)]
mod tests {
    use deveco_agent::AgentSubtask;

    use super::*;

    fn task(
        index: usize,
        status: &str,
        description: &str,
        session_id: Option<&str>,
        background: bool,
    ) -> AgentItem {
        AgentItem::Tool {
            name: "task".to_owned(),
            status: status.to_owned(),
            title: format!("任务 {index}"),
            detail: None,
            command: None,
            subtask: Some(AgentSubtask {
                session_id: session_id.map(ToOwned::to_owned),
                agent: Some("explore".to_owned()),
                description: Some(description.to_owned()),
                prompt: None,
                background,
            }),
            duration_ms: None,
        }
    }

    #[test]
    fn rows_include_only_background_subtasks() {
        let items = vec![
            task(0, "completed", "前台检查", Some("ses_front"), false),
            task(1, "completed", "扫描工作区", Some("ses_bg"), true),
        ];
        let rows = background_task_rows(&items, &HashMap::new());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].item_index, 1);
        assert_eq!(rows[0].label, "扫描工作区");
        assert_eq!(rows[0].session_id.as_deref(), Some("ses_bg"));
        assert_eq!(rows[0].state, BackgroundTaskState::Completed);
    }

    #[test]
    fn live_child_state_overrides_parent_tool_completion() {
        let items = vec![task(0, "completed", "构建索引", Some("ses_child"), true)];
        let mut views = HashMap::new();
        let mut view = AgentTaskView::default();
        view.apply_busy();
        views.insert("ses_child".to_owned(), view.clone());

        let running = background_task_rows(&items, &views);
        assert_eq!(running[0].state, BackgroundTaskState::Running);
        assert!(running[0].can_cancel());

        view.apply_attention("等待授权".to_owned());
        views.insert("ses_child".to_owned(), view.clone());
        let attention = background_task_rows(&items, &views);
        assert_eq!(attention[0].state, BackgroundTaskState::Attention);

        assert!(view.begin_cancel());
        views.insert("ses_child".to_owned(), view);
        let cancelling = background_task_rows(&items, &views);
        assert_eq!(cancelling[0].state, BackgroundTaskState::Cancelling);
        assert!(!cancelling[0].can_cancel());
    }

    #[test]
    fn pending_requests_are_counted_and_prioritized() {
        let items = vec![task(0, "running", "检查接口", Some("ses_child"), true)];
        let mut view = AgentTaskView::default();
        view.apply_busy();
        view.add_permission(
            "ses_child",
            "req_permission".to_owned(),
            "bash".to_owned(),
            vec!["cargo test".to_owned()],
            None,
        );
        let mut views = HashMap::new();
        views.insert("ses_child".to_owned(), view);

        let rows = background_task_rows(&items, &views);
        assert_eq!(rows[0].state, BackgroundTaskState::Attention);
        assert_eq!(rows[0].pending_requests, 1);
        let summary = background_task_summary(&rows);
        assert_eq!(summary.active, 1);
        assert_eq!(summary.attention, 1);
        assert!(summary.status_text().contains("1 个待处理"));
        assert_eq!(summary.compact_status_text(), "1 个待处理");
    }

    #[test]
    fn summary_reports_mixed_terminal_states() {
        let rows = vec![
            BackgroundTaskRow {
                item_index: 0,
                session_id: Some("a".to_owned()),
                label: "运行".to_owned(),
                agent: "explore".to_owned(),
                state: BackgroundTaskState::Running,
                pending_requests: 0,
            },
            BackgroundTaskRow {
                item_index: 1,
                session_id: Some("b".to_owned()),
                label: "完成".to_owned(),
                agent: "explore".to_owned(),
                state: BackgroundTaskState::Completed,
                pending_requests: 0,
            },
            BackgroundTaskRow {
                item_index: 2,
                session_id: Some("c".to_owned()),
                label: "失败".to_owned(),
                agent: "explore".to_owned(),
                state: BackgroundTaskState::Failed,
                pending_requests: 0,
            },
        ];
        let summary = background_task_summary(&rows);
        assert_eq!(summary.total, 3);
        assert_eq!(summary.active, 1);
        assert_eq!(summary.completed, 1);
        assert_eq!(summary.failed, 1);
        assert_eq!(summary.status_text(), "1 个运行中 · 1 个已完成 · 1 个失败");
        assert_eq!(summary.compact_status_text(), "1 个运行中");
    }
}
