use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::App;
use super::agent_sessions::AgentConversation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub(super) enum AiSidebarOrdering {
    #[default]
    Manual,
    Updated,
    Created,
    Attention,
}

impl AiSidebarOrdering {
    pub(super) const ALL: [Self; 4] = [Self::Manual, Self::Updated, Self::Created, Self::Attention];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Updated => "updated",
            Self::Created => "created",
            Self::Attention => "attention",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Manual => "手动",
            Self::Updated => "最近更新",
            Self::Created => "最近创建",
            Self::Attention => "需要关注",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Self::Manual => "保持置顶与手动调整后的顺序",
            Self::Updated => "最近有消息或状态变化的会话排在前面",
            Self::Created => "最新创建的会话排在前面",
            Self::Attention => "等待处理、失败、未读和运行中的会话优先",
        }
    }
}

impl From<String> for AiSidebarOrdering {
    fn from(value: String) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "updated" => Self::Updated,
            "created" => Self::Created,
            "attention" => Self::Attention,
            _ => Self::Manual,
        }
    }
}

impl From<AiSidebarOrdering> for String {
    fn from(ordering: AiSidebarOrdering) -> Self {
        ordering.key().to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AiSidebarStatus {
    Running,
    Input,
    Unread,
    Failed,
    Idle,
}

impl AiSidebarStatus {
    pub(super) const ALL: [Self; 5] = [
        Self::Running,
        Self::Input,
        Self::Unread,
        Self::Failed,
        Self::Idle,
    ];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Input => "input",
            Self::Unread => "unread",
            Self::Failed => "failed",
            Self::Idle => "idle",
        }
    }

    pub(super) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "running" => Some(Self::Running),
            "input" | "waiting" | "approval" | "question" => Some(Self::Input),
            "unread" => Some(Self::Unread),
            "failed" | "error" => Some(Self::Failed),
            "idle" => Some(Self::Idle),
            _ => None,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Running => "运行中",
            Self::Input => "待处理",
            Self::Unread => "未读",
            Self::Failed => "失败",
            Self::Idle => "空闲",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Self::Running => "正在生成回复或执行工具",
            Self::Input => "正在等待你的授权或回答",
            Self::Unread => "有尚未查看的回复或通知",
            Self::Failed => "有消息发送失败，等待重试或移除",
            Self::Idle => "没有进行中的任务，也没有未读内容",
        }
    }

    pub(super) fn attention(self) -> u8 {
        match self {
            Self::Input => 0,
            Self::Failed => 1,
            Self::Unread => 2,
            Self::Running => 3,
            Self::Idle => 4,
        }
    }

    pub(super) fn index(self) -> usize {
        match self {
            Self::Running => 0,
            Self::Input => 1,
            Self::Unread => 2,
            Self::Failed => 3,
            Self::Idle => 4,
        }
    }
}

impl Serialize for AiSidebarStatus {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.key())
    }
}

fn deserialize_statuses<'de, D>(deserializer: D) -> Result<Vec<AiSidebarStatus>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Vec::<String>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .filter_map(|entry| AiSidebarStatus::parse(&entry))
        .collect())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct AiSidebarView {
    pub ordering: AiSidebarOrdering,
    #[serde(
        deserialize_with = "deserialize_statuses",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub statuses: Vec<AiSidebarStatus>,
}

impl AiSidebarView {
    pub(super) fn normalized(mut self) -> Self {
        self.statuses = AiSidebarStatus::ALL
            .into_iter()
            .filter(|status| self.statuses.contains(status))
            .collect();
        self
    }

    pub(super) fn is_filtered(&self) -> bool {
        !self.statuses.is_empty()
    }

    pub(super) fn is_default(&self) -> bool {
        self.ordering == AiSidebarOrdering::Manual && self.statuses.is_empty()
    }

    pub(super) fn matches(&self, status: AiSidebarStatus) -> bool {
        self.statuses.is_empty() || self.statuses.contains(&status)
    }

    pub(super) fn toggle_status(&mut self, status: AiSidebarStatus) {
        if let Some(index) = self.statuses.iter().position(|entry| *entry == status) {
            self.statuses.remove(index);
        } else {
            self.statuses.push(status);
        }
        self.statuses = AiSidebarStatus::ALL
            .into_iter()
            .filter(|entry| self.statuses.contains(entry))
            .collect();
    }
}

pub(super) fn sort_conversations(
    conversations: &mut [AgentConversation],
    ordering: AiSidebarOrdering,
    status_of: impl Fn(&AgentConversation) -> AiSidebarStatus,
) {
    match ordering {
        AiSidebarOrdering::Manual => {}
        AiSidebarOrdering::Updated => conversations.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.created_at.cmp(&left.created_at))
                .then_with(|| left.id.cmp(&right.id))
        }),
        AiSidebarOrdering::Created => conversations.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.updated_at.cmp(&left.updated_at))
                .then_with(|| left.id.cmp(&right.id))
        }),
        AiSidebarOrdering::Attention => conversations.sort_by(|left, right| {
            status_of(left)
                .attention()
                .cmp(&status_of(right).attention())
                .then_with(|| right.updated_at.cmp(&left.updated_at))
                .then_with(|| right.created_at.cmp(&left.created_at))
                .then_with(|| left.id.cmp(&right.id))
        }),
    }
}

pub(super) fn apply_to_conversations(
    conversations: &mut Vec<AgentConversation>,
    view: &AiSidebarView,
    status_of: &impl Fn(&AgentConversation) -> AiSidebarStatus,
) {
    sort_conversations(conversations, view.ordering, status_of);
    if view.is_filtered() {
        conversations.retain(|conversation| view.matches(status_of(conversation)));
    }
}

impl App {
    pub(super) fn set_ai_sidebar_ordering(&mut self, ordering: AiSidebarOrdering) {
        if self.agent_sessions.sidebar_view.ordering != ordering {
            self.agent_sessions.sidebar_view.ordering = ordering;
            self.persist_agent_sessions();
            self.notice = Some(format!("会话排序已切换为「{}」", ordering.label()));
        }
    }

    pub(super) fn toggle_ai_sidebar_status_filter(&mut self, status: AiSidebarStatus) {
        self.agent_sessions.sidebar_view.toggle_status(status);
        let message = if self.agent_sessions.sidebar_view.is_filtered() {
            format!(
                "会话筛选已启用：{} 类状态",
                self.agent_sessions.sidebar_view.statuses.len()
            )
        } else {
            "已清除会话状态筛选".to_owned()
        };
        self.persist_agent_sessions();
        self.notice = Some(message);
    }

    pub(super) fn clear_ai_sidebar_status_filters(&mut self) {
        if self.agent_sessions.sidebar_view.statuses.is_empty() {
            return;
        }
        self.agent_sessions.sidebar_view.statuses.clear();
        self.persist_agent_sessions();
        self.notice = Some("已清除会话状态筛选".to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conversation(id: &str, created_at: u64, updated_at: u64) -> AgentConversation {
        AgentConversation {
            id: id.to_owned(),
            created_at,
            updated_at,
            ..AgentConversation::default()
        }
    }

    #[test]
    fn ordering_round_trips_and_falls_back_to_manual() {
        assert_eq!(AiSidebarOrdering::default(), AiSidebarOrdering::Manual);
        assert_eq!(
            AiSidebarOrdering::from(" UPDATED ".to_owned()),
            AiSidebarOrdering::Updated
        );
        assert_eq!(
            AiSidebarOrdering::from("attention".to_owned()),
            AiSidebarOrdering::Attention
        );
        assert_eq!(
            AiSidebarOrdering::from("future-ordering".to_owned()),
            AiSidebarOrdering::Manual
        );
        assert_eq!(String::from(AiSidebarOrdering::Created), "created");
        assert_eq!(String::from(AiSidebarOrdering::Manual), "manual");
    }

    #[test]
    fn status_attention_prioritizes_input_then_failure_then_unread_then_running() {
        let mut ranks = AiSidebarStatus::ALL.map(AiSidebarStatus::attention);
        ranks.sort_unstable();
        assert_eq!(ranks, [0, 1, 2, 3, 4]);
        assert!(AiSidebarStatus::Input.attention() < AiSidebarStatus::Failed.attention());
        assert!(AiSidebarStatus::Failed.attention() < AiSidebarStatus::Unread.attention());
        assert!(AiSidebarStatus::Unread.attention() < AiSidebarStatus::Running.attention());
        assert!(AiSidebarStatus::Running.attention() < AiSidebarStatus::Idle.attention());
    }

    #[test]
    fn view_normalizes_filters_and_round_trips_through_json() {
        let parsed: AiSidebarView = serde_json::from_str(
            r#"{"ordering":"attention","statuses":["failed","future","unread","failed"]}"#,
        )
        .expect("view should parse");
        let view = parsed.normalized();
        assert_eq!(view.ordering, AiSidebarOrdering::Attention);
        assert_eq!(
            view.statuses,
            vec![AiSidebarStatus::Unread, AiSidebarStatus::Failed]
        );
        assert!(view.is_filtered());
        assert!(!view.is_default());
        let encoded = serde_json::to_string(&view).expect("view should encode");
        let decoded: AiSidebarView = serde_json::from_str(&encoded).expect("view should decode");
        assert_eq!(decoded.normalized(), view);
    }

    #[test]
    fn default_view_keeps_every_session() {
        let view = AiSidebarView::default();
        assert!(view.is_default());
        assert!(!view.is_filtered());
        for status in AiSidebarStatus::ALL {
            assert!(view.matches(status));
        }
    }

    #[test]
    fn toggling_status_filters_keeps_canonical_order_and_clears_cleanly() {
        let mut view = AiSidebarView::default();
        view.toggle_status(AiSidebarStatus::Failed);
        view.toggle_status(AiSidebarStatus::Running);
        view.toggle_status(AiSidebarStatus::Failed);
        assert_eq!(view.statuses, vec![AiSidebarStatus::Running]);
        assert!(view.matches(AiSidebarStatus::Running));
        assert!(!view.matches(AiSidebarStatus::Idle));
        view.toggle_status(AiSidebarStatus::Running);
        assert!(view.is_default());
    }

    #[test]
    fn attention_order_sorts_by_status_rank_then_recency() {
        let mut conversations = vec![
            conversation("idle-new", 1, 500),
            conversation("unread-old", 1, 100),
            conversation("failed", 1, 50),
            conversation("unread-new", 1, 200),
            conversation("input", 1, 10),
        ];
        sort_conversations(
            &mut conversations,
            AiSidebarOrdering::Attention,
            |entry| match entry.id.as_str() {
                "input" => AiSidebarStatus::Input,
                "failed" => AiSidebarStatus::Failed,
                "unread-old" | "unread-new" => AiSidebarStatus::Unread,
                _ => AiSidebarStatus::Idle,
            },
        );
        assert_eq!(
            conversations
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            vec!["input", "failed", "unread-new", "unread-old", "idle-new"]
        );
    }

    #[test]
    fn updated_and_created_orderings_keep_manual_untouched() {
        let mut conversations = vec![
            conversation("manual-first", 1, 10),
            conversation("middle", 2, 30),
            conversation("recent", 3, 20),
        ];
        let original = conversations.clone();
        sort_conversations(&mut conversations, AiSidebarOrdering::Manual, |_| {
            AiSidebarStatus::Idle
        });
        assert_eq!(conversations, original);

        sort_conversations(&mut conversations, AiSidebarOrdering::Updated, |_| {
            AiSidebarStatus::Idle
        });
        assert_eq!(
            conversations
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            vec!["middle", "recent", "manual-first"]
        );

        sort_conversations(&mut conversations, AiSidebarOrdering::Created, |_| {
            AiSidebarStatus::Idle
        });
        assert_eq!(
            conversations
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            vec!["recent", "middle", "manual-first"]
        );
    }

    #[test]
    fn status_filter_keeps_matching_conversations_in_requested_order() {
        let mut conversations = vec![
            conversation("running", 1, 10),
            conversation("unread", 1, 20),
            conversation("idle", 1, 30),
        ];
        let mut view = AiSidebarView {
            ordering: AiSidebarOrdering::Updated,
            statuses: vec![AiSidebarStatus::Running, AiSidebarStatus::Unread],
        }
        .normalized();
        let status_of = |entry: &AgentConversation| match entry.id.as_str() {
            "running" => AiSidebarStatus::Running,
            "unread" => AiSidebarStatus::Unread,
            _ => AiSidebarStatus::Idle,
        };
        apply_to_conversations(&mut conversations, &view, &status_of);
        assert_eq!(
            conversations
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            vec!["unread", "running"]
        );

        view.toggle_status(AiSidebarStatus::Unread);
        let mut conversations = vec![
            conversation("running", 1, 10),
            conversation("unread", 1, 20),
            conversation("idle", 1, 30),
        ];
        apply_to_conversations(&mut conversations, &view, &status_of);
        assert_eq!(
            conversations
                .iter()
                .map(|entry| entry.id.as_str())
                .collect::<Vec<_>>(),
            vec!["running"]
        );
    }
}
