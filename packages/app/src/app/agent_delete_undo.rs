use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::WorkspaceMode;
use super::agent_changes::ChangeReview;
use super::agent_notifications::AgentNotification;
use super::agent_session_tabs::SessionTabRestore;
use super::agent_sessions::{AgentConversation, RemovedAgentSessionGroup};
use super::send_outbox::SendOutboxEntry;

pub(super) const AGENT_DELETE_UNDO_SECONDS: u64 = 8;
pub(super) const AGENT_DELETE_UNDO_DURATION: Duration =
    Duration::from_secs(AGENT_DELETE_UNDO_SECONDS);

#[derive(Debug)]
pub(super) struct PendingAgentDelete {
    pub(super) conversation: AgentConversation,
    pub(super) tab: Option<SessionTabRestore>,
    pub(super) was_active: bool,
    pub(super) workspace_mode: WorkspaceMode,
    pub(super) outbox: Vec<SendOutboxEntry>,
    pub(super) notifications: Vec<(usize, AgentNotification)>,
    pub(super) reviews: Vec<(usize, ChangeReview)>,
    pub(super) expires_at: Instant,
    pub(super) expires_unix: f64,
}

#[derive(Debug, Default)]
pub(super) struct PendingAgentDeleteAttachments {
    pub(super) outbox: Vec<SendOutboxEntry>,
    pub(super) notifications: Vec<(usize, AgentNotification)>,
    pub(super) reviews: Vec<(usize, ChangeReview)>,
}

impl PendingAgentDelete {
    pub(super) fn new(
        conversation: AgentConversation,
        tab: Option<SessionTabRestore>,
        was_active: bool,
        workspace_mode: WorkspaceMode,
        attachments: PendingAgentDeleteAttachments,
        now: Instant,
        clock: f64,
    ) -> Self {
        Self {
            conversation,
            tab,
            was_active,
            workspace_mode,
            outbox: attachments.outbox,
            notifications: attachments.notifications,
            reviews: attachments.reviews,
            expires_at: now + AGENT_DELETE_UNDO_DURATION,
            expires_unix: clock + AGENT_DELETE_UNDO_SECONDS as f64,
        }
    }

    pub(super) fn id(&self) -> &str {
        &self.conversation.id
    }

    pub(super) fn title(&self) -> &str {
        &self.conversation.title
    }

    pub(super) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub(super) fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}

#[derive(Debug)]
pub(super) struct PendingAgentBatchDelete {
    pub(super) pending: Vec<PendingAgentDelete>,
    pub(super) expires_at: Instant,
    pub(super) expires_unix: f64,
}

impl PendingAgentBatchDelete {
    pub(super) fn new(pending: Vec<PendingAgentDelete>, now: Instant, clock: f64) -> Self {
        Self {
            pending,
            expires_at: now + AGENT_DELETE_UNDO_DURATION,
            expires_unix: clock + AGENT_DELETE_UNDO_SECONDS as f64,
        }
    }

    pub(super) fn count(&self) -> usize {
        self.pending.len()
    }

    pub(super) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub(super) fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}

#[derive(Debug)]
pub(super) struct PendingAgentClear {
    pub(super) conversation: AgentConversation,
    pub(super) was_active: bool,
    pub(super) workspace_mode: WorkspaceMode,
    pub(super) outbox: Vec<SendOutboxEntry>,
    pub(super) reviews: Vec<(usize, ChangeReview)>,
    pub(super) remote_session_id: Option<String>,
    pub(super) expires_at: Instant,
    pub(super) expires_unix: f64,
}

impl PendingAgentClear {
    pub(super) fn new(
        conversation: AgentConversation,
        was_active: bool,
        workspace_mode: WorkspaceMode,
        outbox: Vec<SendOutboxEntry>,
        reviews: Vec<(usize, ChangeReview)>,
        now: Instant,
        clock: f64,
    ) -> Self {
        let remote_session_id = conversation.remote_session_id.clone();
        Self {
            conversation,
            was_active,
            workspace_mode,
            outbox,
            reviews,
            remote_session_id,
            expires_at: now + AGENT_DELETE_UNDO_DURATION,
            expires_unix: clock + AGENT_DELETE_UNDO_SECONDS as f64,
        }
    }

    pub(super) fn title(&self) -> &str {
        &self.conversation.title
    }

    pub(super) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub(super) fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}

#[derive(Debug)]
pub(super) struct PendingGroupUndo {
    pub(super) removed: RemovedAgentSessionGroup,
    pub(super) summary: String,
    pub(super) undo_notice: String,
    pub(super) expires_at: Instant,
    pub(super) expires_unix: f64,
}

impl PendingGroupUndo {
    pub(super) fn new(removed: RemovedAgentSessionGroup, now: Instant, clock: f64) -> Self {
        let name = removed.group.name.clone();
        let members = removed.members.len();
        let summary = if members > 0 {
            format!("已删除分组「{name}」，{members} 个会话已移至未分组")
        } else {
            format!("已删除分组「{name}」")
        };
        let undo_notice = if members > 0 {
            format!("已恢复分组「{name}」，{members} 个会话回到分组")
        } else {
            format!("已恢复分组「{name}」")
        };
        Self {
            removed,
            summary,
            undo_notice,
            expires_at: now + AGENT_DELETE_UNDO_DURATION,
            expires_unix: clock + AGENT_DELETE_UNDO_SECONDS as f64,
        }
    }

    pub(super) fn is_expired(&self, now: Instant) -> bool {
        now >= self.expires_at
    }

    pub(super) fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}

pub(super) fn unix_clock() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation() -> AgentConversation {
        AgentConversation {
            id: "chat-a".to_owned(),
            title: "验证撤销删除".to_owned(),
            ..AgentConversation::default()
        }
    }

    #[test]
    fn pending_delete_expires_exactly_at_its_deadline() {
        let now = Instant::now();
        let pending = PendingAgentDelete::new(
            conversation(),
            None,
            true,
            WorkspaceMode::Ai,
            PendingAgentDeleteAttachments::default(),
            now,
            100.0,
        );

        assert_eq!(pending.id(), "chat-a");
        assert_eq!(pending.title(), "验证撤销删除");
        assert_eq!(pending.workspace_mode, WorkspaceMode::Ai);
        assert_eq!(pending.remaining(now), AGENT_DELETE_UNDO_DURATION);
        assert!(!pending.is_expired(now + Duration::from_secs(7)));
        assert!(pending.is_expired(now + AGENT_DELETE_UNDO_DURATION));
        assert_eq!(pending.expires_unix, 108.0);
    }

    #[test]
    fn pending_batch_delete_shares_one_deadline_and_counts_entries() {
        let now = Instant::now();
        let first = PendingAgentDelete::new(
            conversation(),
            None,
            false,
            WorkspaceMode::Ai,
            PendingAgentDeleteAttachments::default(),
            now,
            100.0,
        );
        let second = PendingAgentDelete::new(
            AgentConversation {
                id: "chat-b".to_owned(),
                title: "第二个会话".to_owned(),
                ..AgentConversation::default()
            },
            None,
            false,
            WorkspaceMode::Ai,
            PendingAgentDeleteAttachments::default(),
            now,
            100.0,
        );
        let batch = PendingAgentBatchDelete::new(vec![first, second], now, 100.0);

        assert_eq!(batch.count(), 2);
        assert_eq!(batch.remaining(now), AGENT_DELETE_UNDO_DURATION);
        assert!(!batch.is_expired(now + Duration::from_secs(7)));
        assert!(batch.is_expired(now + AGENT_DELETE_UNDO_DURATION));
        assert_eq!(batch.expires_unix, 108.0);
    }

    #[test]
    fn pending_clear_keeps_snapshot_and_remote_session_for_late_finalize() {
        let now = Instant::now();
        let conversation = AgentConversation {
            id: "chat-clear".to_owned(),
            title: "排查构建缓存失效".to_owned(),
            remote_session_id: Some("remote-1".to_owned()),
            ..AgentConversation::default()
        };
        let pending = PendingAgentClear::new(
            conversation,
            true,
            WorkspaceMode::Ai,
            Vec::new(),
            Vec::new(),
            now,
            100.0,
        );

        assert_eq!(pending.title(), "排查构建缓存失效");
        assert_eq!(pending.remote_session_id.as_deref(), Some("remote-1"));
        assert_eq!(pending.remaining(now), AGENT_DELETE_UNDO_DURATION);
        assert!(!pending.is_expired(now + Duration::from_secs(7)));
        assert!(pending.is_expired(now + AGENT_DELETE_UNDO_DURATION));
        assert_eq!(pending.expires_unix, 108.0);
    }
}
