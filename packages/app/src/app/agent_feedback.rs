use std::collections::BTreeMap;

use super::agent_sessions::{AgentFeedbackRating, AgentFeedbackReason, AgentMessageFeedback};
use super::{AgentItem, App, unix_now};

fn feedback_item_eligible(item: Option<&AgentItem>) -> bool {
    matches!(
        item,
        Some(AgentItem::Assistant {
            text,
            streaming: false,
        }) if !text.trim().is_empty()
    )
}

fn shift_feedback_after_remove(
    feedback: &mut BTreeMap<usize, AgentMessageFeedback>,
    removed: usize,
) {
    feedback.remove(&removed);
    *feedback = std::mem::take(feedback)
        .into_iter()
        .map(|(index, value)| (if index > removed { index - 1 } else { index }, value))
        .collect();
}

fn truncate_feedback(feedback: &mut BTreeMap<usize, AgentMessageFeedback>, len: usize) {
    feedback.retain(|index, _| *index < len);
}

impl App {
    pub(super) fn active_agent_feedback(&self, index: usize) -> Option<&AgentMessageFeedback> {
        self.agent_feedback.get(&index)
    }

    pub(super) fn toggle_agent_feedback(&mut self, index: usize, rating: AgentFeedbackRating) {
        if !feedback_item_eligible(self.agent_items.get(index)) {
            self.notice = Some("请等待回复完成后再评价".to_owned());
            return;
        }
        if self
            .agent_feedback
            .get(&index)
            .is_some_and(|feedback| feedback.rating == rating)
        {
            self.agent_feedback.remove(&index);
            if self.agent_feedback_reason_for == Some(index) {
                self.agent_feedback_reason_for = None;
            }
            self.notice = Some(
                match rating {
                    AgentFeedbackRating::Helpful => "已撤销“有帮助”标记",
                    AgentFeedbackRating::NeedsWork => "已撤销改进反馈",
                }
                .to_owned(),
            );
        } else {
            self.agent_feedback
                .insert(index, AgentMessageFeedback::new(rating, unix_now()));
            match rating {
                AgentFeedbackRating::Helpful => {
                    self.agent_feedback_reason_for = None;
                    self.notice = Some("已记录本地反馈：有帮助".to_owned());
                }
                AgentFeedbackRating::NeedsWork => {
                    self.agent_feedback_reason_for = Some(index);
                    self.notice = Some("已标记为需要改进，可选择具体原因".to_owned());
                }
            }
        }
        self.sync_active_conversation(true);
    }

    pub(super) fn open_agent_feedback_reason(&mut self, index: usize) {
        if self
            .agent_feedback
            .get(&index)
            .is_some_and(|feedback| feedback.rating == AgentFeedbackRating::NeedsWork)
        {
            self.agent_feedback_reason_for = Some(index);
        }
    }

    pub(super) fn close_agent_feedback_reason(&mut self, index: usize) {
        if self.agent_feedback_reason_for == Some(index) {
            self.agent_feedback_reason_for = None;
        }
    }

    pub(super) fn set_agent_feedback_reason(&mut self, index: usize, reason: AgentFeedbackReason) {
        let Some(feedback) = self.agent_feedback.get_mut(&index) else {
            return;
        };
        if feedback.rating != AgentFeedbackRating::NeedsWork {
            return;
        }
        feedback.reason = Some(reason);
        feedback.updated_at = unix_now();
        self.agent_feedback_reason_for = None;
        self.notice = Some(format!("已记录本地反馈：{}", reason.label()));
        self.sync_active_conversation(true);
    }

    pub(super) fn clear_agent_feedback(&mut self) {
        self.agent_feedback.clear();
        self.agent_feedback_reason_for = None;
    }

    pub(super) fn load_agent_feedback(&mut self, feedback: BTreeMap<usize, AgentMessageFeedback>) {
        self.agent_feedback = feedback;
        self.agent_feedback_reason_for = None;
        self.retain_valid_agent_feedback();
    }

    pub(super) fn retain_valid_agent_feedback(&mut self) {
        let items = &self.agent_items;
        self.agent_feedback
            .retain(|index, _| feedback_item_eligible(items.get(*index)));
        if self
            .agent_feedback_reason_for
            .is_some_and(|index| !self.agent_feedback.contains_key(&index))
        {
            self.agent_feedback_reason_for = None;
        }
    }

    pub(super) fn clear_agent_feedback_at(&mut self, index: usize) {
        self.agent_feedback.remove(&index);
        if self.agent_feedback_reason_for == Some(index) {
            self.agent_feedback_reason_for = None;
        }
    }

    pub(super) fn remove_agent_feedback_at(&mut self, index: usize) {
        shift_feedback_after_remove(&mut self.agent_feedback, index);
        self.agent_feedback_reason_for = match self.agent_feedback_reason_for {
            Some(selected) if selected == index => None,
            Some(selected) if selected > index => Some(selected - 1),
            selected => selected,
        };
    }

    pub(super) fn shift_agent_feedback_for_insert(&mut self, index: usize) {
        self.agent_feedback = std::mem::take(&mut self.agent_feedback)
            .into_iter()
            .map(|(at, feedback)| (if at >= index { at + 1 } else { at }, feedback))
            .collect();
        if let Some(selected) = self.agent_feedback_reason_for.as_mut()
            && *selected >= index
        {
            *selected += 1;
        }
    }

    pub(super) fn truncate_agent_feedback(&mut self, len: usize) {
        truncate_feedback(&mut self.agent_feedback, len);
        if self
            .agent_feedback_reason_for
            .is_some_and(|index| index >= len)
        {
            self.agent_feedback_reason_for = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feedback(updated_at: u64) -> AgentMessageFeedback {
        AgentMessageFeedback::new(AgentFeedbackRating::NeedsWork, updated_at)
    }

    #[test]
    fn removing_an_item_shifts_later_feedback_indices() {
        let mut feedback =
            BTreeMap::from([(0, feedback(10)), (2, feedback(20)), (4, feedback(30))]);
        shift_feedback_after_remove(&mut feedback, 2);
        assert_eq!(feedback.keys().copied().collect::<Vec<_>>(), vec![0, 3]);
        assert_eq!(feedback.get(&3).map(|entry| entry.updated_at), Some(30));
    }

    #[test]
    fn truncating_items_drops_feedback_beyond_the_new_tail() {
        let mut feedback = BTreeMap::from([(1, feedback(10)), (3, feedback(20))]);
        truncate_feedback(&mut feedback, 2);
        assert_eq!(feedback.len(), 1);
        assert!(feedback.contains_key(&1));
    }
}
