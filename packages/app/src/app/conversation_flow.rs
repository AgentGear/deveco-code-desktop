use serde::{Deserialize, Serialize};

use super::App;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub(super) enum ToolDisplayMode {
    #[default]
    Detailed,
    Compact,
}

impl ToolDisplayMode {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Detailed => "详细",
            Self::Compact => "精简",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Self::Detailed => "每条工具调用单独显示，可逐条展开输出",
            Self::Compact => "连续完成的工具合并为一条摘要，失败与运行中的工具保持可见",
        }
    }
}

impl From<String> for ToolDisplayMode {
    fn from(value: String) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "compact" | "grouped" => Self::Compact,
            _ => Self::Detailed,
        }
    }
}

impl From<ToolDisplayMode> for String {
    fn from(mode: ToolDisplayMode) -> Self {
        match mode {
            ToolDisplayMode::Detailed => "detailed",
            ToolDisplayMode::Compact => "compact",
        }
        .to_owned()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub(super) enum BusySendBehavior {
    #[default]
    Queue,
    Immediate,
}

impl BusySendBehavior {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Queue => "排队发送",
            Self::Immediate => "立即发送",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Self::Queue => "回复生成期间发送的消息会在当前任务完成后自动发出",
            Self::Immediate => "回复生成期间发送的消息会先中止当前任务，再立即发出",
        }
    }
}

impl From<String> for BusySendBehavior {
    fn from(value: String) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "immediate" | "interrupt" | "steer" => Self::Immediate,
            _ => Self::Queue,
        }
    }
}

impl From<BusySendBehavior> for String {
    fn from(behavior: BusySendBehavior) -> Self {
        match behavior {
            BusySendBehavior::Queue => "queue",
            BusySendBehavior::Immediate => "immediate",
        }
        .to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompactToolChunk {
    Group { start: usize, count: usize },
    Single { start: usize },
}

pub(super) fn compact_tool_chunks(statuses: &[&str]) -> Vec<CompactToolChunk> {
    let mut chunks = Vec::new();
    let mut index = 0;
    while index < statuses.len() {
        if statuses[index] == "completed" {
            let start = index;
            while index < statuses.len() && statuses[index] == "completed" {
                index += 1;
            }
            let count = index - start;
            if count >= 2 {
                chunks.push(CompactToolChunk::Group { start, count });
            } else {
                chunks.push(CompactToolChunk::Single { start });
            }
        } else {
            chunks.push(CompactToolChunk::Single { start: index });
            index += 1;
        }
    }
    chunks
}

impl App {
    pub(super) fn set_tool_display_mode(&mut self, mode: ToolDisplayMode) {
        if self.agent_sessions.tool_display != mode {
            self.agent_sessions.tool_display = mode;
            self.persist_agent_sessions();
            self.notice = Some(format!("工具显示已切换为「{}」", mode.label()));
        }
    }

    pub(super) fn set_busy_send_behavior(&mut self, behavior: BusySendBehavior) {
        if self.agent_sessions.busy_send != behavior {
            self.agent_sessions.busy_send = behavior;
            self.persist_agent_sessions();
            self.notice = Some(format!("回复中发送消息已设为「{}」", behavior.label()));
        }
    }

    pub(super) fn set_keep_awake_enabled(&mut self, enabled: bool) {
        if self.agent_sessions.keep_awake != enabled {
            self.agent_sessions.keep_awake = enabled;
            self.persist_agent_sessions();
            self.sync_keep_awake();
            self.notice = Some(if enabled {
                "已启用「运行时防止系统休眠」；Agent 运行时阻止系统进入空闲休眠".to_owned()
            } else {
                "已停用「运行时防止系统休眠」；Agent 运行时系统可正常进入空闲休眠".to_owned()
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_display_mode_round_trips_and_falls_back_to_detailed() {
        assert_eq!(ToolDisplayMode::default(), ToolDisplayMode::Detailed);
        assert_eq!(
            ToolDisplayMode::from("compact".to_owned()),
            ToolDisplayMode::Compact
        );
        assert_eq!(
            ToolDisplayMode::from(" COMPACT ".to_owned()),
            ToolDisplayMode::Compact
        );
        assert_eq!(
            ToolDisplayMode::from("detailed".to_owned()),
            ToolDisplayMode::Detailed
        );
        assert_eq!(
            ToolDisplayMode::from("future-mode".to_owned()),
            ToolDisplayMode::Detailed
        );
        assert_eq!(String::from(ToolDisplayMode::Compact), "compact");
        assert_eq!(String::from(ToolDisplayMode::Detailed), "detailed");
    }

    #[test]
    fn busy_send_behavior_round_trips_and_falls_back_to_queue() {
        assert_eq!(BusySendBehavior::default(), BusySendBehavior::Queue);
        assert_eq!(
            BusySendBehavior::from("immediate".to_owned()),
            BusySendBehavior::Immediate
        );
        assert_eq!(
            BusySendBehavior::from("queue".to_owned()),
            BusySendBehavior::Queue
        );
        assert_eq!(
            BusySendBehavior::from("unknown".to_owned()),
            BusySendBehavior::Queue
        );
        assert_eq!(String::from(BusySendBehavior::Immediate), "immediate");
        assert_eq!(String::from(BusySendBehavior::Queue), "queue");
    }

    #[test]
    fn compact_chunks_group_only_consecutive_completed_tools() {
        assert!(compact_tool_chunks(&[]).is_empty());
        assert_eq!(
            compact_tool_chunks(&["completed"]),
            vec![CompactToolChunk::Single { start: 0 }]
        );
        assert_eq!(
            compact_tool_chunks(&["completed", "completed", "completed"]),
            vec![CompactToolChunk::Group { start: 0, count: 3 }]
        );
        assert_eq!(
            compact_tool_chunks(&["completed", "error", "completed", "completed", "running"]),
            vec![
                CompactToolChunk::Single { start: 0 },
                CompactToolChunk::Single { start: 1 },
                CompactToolChunk::Group { start: 2, count: 2 },
                CompactToolChunk::Single { start: 4 },
            ]
        );
        assert_eq!(
            compact_tool_chunks(&["running", "pending", "completed", "completed", "error"]),
            vec![
                CompactToolChunk::Single { start: 0 },
                CompactToolChunk::Single { start: 1 },
                CompactToolChunk::Group { start: 2, count: 2 },
                CompactToolChunk::Single { start: 4 },
            ]
        );
    }
}
