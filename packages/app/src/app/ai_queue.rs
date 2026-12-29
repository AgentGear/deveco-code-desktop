use std::collections::VecDeque;

use deveco_agent::{AgentPrompt, AgentPromptFile};

use super::AiPromptImage;

const MAX_QUEUED_PROMPTS: usize = 8;
const MAX_TOTAL_QUEUED_PROMPTS: usize = 32;
const MAX_QUEUED_PROMPT_BYTES: usize = 32 * 1024 * 1024;
const MAX_TOTAL_QUEUED_PROMPT_BYTES: usize = 64 * 1024 * 1024;

pub(super) const QUEUE_ITEM_HEIGHT: f32 = 30.0;
pub(super) const QUEUE_ITEM_GAP: f32 = 3.0;
pub(super) const QUEUE_ROW_PITCH: f32 = QUEUE_ITEM_HEIGHT + QUEUE_ITEM_GAP;

#[derive(Clone, Debug)]
pub(super) struct QueuedAgentPrompt {
    pub(super) id: u64,
    pub(super) conversation_id: String,
    pub(super) display_prompt: String,
    pub(super) request: AgentPrompt,
    pub(super) context: Vec<String>,
    pub(super) images: Vec<AiPromptImage>,
}

impl QueuedAgentPrompt {
    pub(super) fn context_count(&self) -> usize {
        self.context.len()
    }
}

#[derive(Debug, Default)]
pub(super) struct AiPromptQueue {
    items: VecDeque<QueuedAgentPrompt>,
    next_id: u64,
}

impl AiPromptQueue {
    pub(super) fn items(&self) -> impl Iterator<Item = &QueuedAgentPrompt> {
        self.items.iter()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn items_for<'a>(
        &'a self,
        conversation_id: &'a str,
    ) -> impl Iterator<Item = &'a QueuedAgentPrompt> + 'a {
        self.items
            .iter()
            .filter(move |item| item.conversation_id == conversation_id)
    }

    pub(super) fn len_for(&self, conversation_id: &str) -> usize {
        self.items
            .iter()
            .filter(|item| item.conversation_id == conversation_id)
            .count()
    }

    pub(super) fn is_empty_for(&self, conversation_id: &str) -> bool {
        self.len_for(conversation_id) == 0
    }

    pub(super) fn payload_bytes(&self) -> usize {
        self.items
            .iter()
            .map(|item| prompt_payload_bytes(&item.request))
            .sum()
    }

    fn payload_bytes_for(&self, conversation_id: &str) -> usize {
        self.items
            .iter()
            .filter(|item| item.conversation_id == conversation_id)
            .map(|item| prompt_payload_bytes(&item.request))
            .sum()
    }

    #[cfg(any(test, debug_assertions))]
    pub(super) fn enqueue(
        &mut self,
        conversation_id: String,
        display_prompt: String,
        request: AgentPrompt,
        context: Vec<String>,
    ) -> Result<usize, String> {
        self.enqueue_with_images(
            conversation_id,
            display_prompt,
            request,
            context,
            Vec::new(),
        )
    }

    pub(super) fn enqueue_with_images(
        &mut self,
        conversation_id: String,
        display_prompt: String,
        request: AgentPrompt,
        context: Vec<String>,
        images: Vec<AiPromptImage>,
    ) -> Result<usize, String> {
        if self.len_for(&conversation_id) >= MAX_QUEUED_PROMPTS {
            return Err(format!(
                "当前会话队列已满（最多 {MAX_QUEUED_PROMPTS} 条），请等待当前任务完成或移除排队消息"
            ));
        }
        if self.items.len() >= MAX_TOTAL_QUEUED_PROMPTS {
            return Err(format!(
                "跨会话排队消息合计最多 {MAX_TOTAL_QUEUED_PROMPTS} 条，请先清理不再需要的队列"
            ));
        }
        let request_bytes = prompt_payload_bytes(&request);
        let next_payload = self
            .payload_bytes_for(&conversation_id)
            .saturating_add(request_bytes);
        if next_payload > MAX_QUEUED_PROMPT_BYTES {
            return Err(format!(
                "当前会话排队消息的上下文或图片超过 {} MB 上限，请减少附件或等待当前任务完成",
                MAX_QUEUED_PROMPT_BYTES / (1024 * 1024)
            ));
        }
        let total_payload = self.payload_bytes().saturating_add(request_bytes);
        if total_payload > MAX_TOTAL_QUEUED_PROMPT_BYTES {
            return Err(format!(
                "跨会话排队消息合计超过 {} MB 上限，请先发送或清理其他会话的队列",
                MAX_TOTAL_QUEUED_PROMPT_BYTES / (1024 * 1024)
            ));
        }
        self.next_id = self.next_id.saturating_add(1);
        self.items.push_back(QueuedAgentPrompt {
            id: self.next_id,
            conversation_id,
            display_prompt,
            request,
            context,
            images,
        });
        Ok(self.items.len())
    }

    pub(super) fn pop_next(&mut self, conversation_id: &str) -> Option<QueuedAgentPrompt> {
        let index = self
            .items
            .iter()
            .position(|item| item.conversation_id == conversation_id)?;
        self.items.remove(index)
    }

    pub(super) fn remove(&mut self, id: u64) -> Option<QueuedAgentPrompt> {
        let index = self.items.iter().position(|item| item.id == id)?;
        self.items.remove(index)
    }

    pub(super) fn position(&self, id: u64) -> Option<usize> {
        let conversation_id = self
            .items
            .iter()
            .find(|item| item.id == id)?
            .conversation_id
            .as_str();
        self.items_for(conversation_id)
            .position(|item| item.id == id)
    }

    pub(super) fn conversation_len(&self, id: u64) -> Option<usize> {
        let conversation_id = self
            .items
            .iter()
            .find(|item| item.id == id)?
            .conversation_id
            .as_str();
        Some(self.len_for(conversation_id))
    }

    pub(super) fn move_by(&mut self, id: u64, delta: isize) -> Option<usize> {
        let conversation_id = self
            .items
            .iter()
            .find(|item| item.id == id)?
            .conversation_id
            .clone();
        let scoped_indices = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| (item.conversation_id == conversation_id).then_some(index))
            .collect::<Vec<_>>();
        let from = scoped_indices
            .iter()
            .position(|&index| self.items[index].id == id)?;
        let to = from.checked_add_signed(delta)?;
        if to >= scoped_indices.len() || to == from {
            return None;
        }
        let item = self.items.remove(scoped_indices[from])?;
        let remaining = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                (entry.conversation_id == conversation_id).then_some(index)
            })
            .collect::<Vec<_>>();
        let insert_at = remaining
            .get(to)
            .copied()
            .or_else(|| remaining.last().map(|index| index + 1))
            .unwrap_or_else(|| scoped_indices[from].min(self.items.len()));
        self.items.insert(insert_at, item);
        Some(to)
    }

    pub(super) fn take(&mut self, id: u64) -> Option<(usize, QueuedAgentPrompt)> {
        let local_index = self.position(id)?;
        let global_index = self.items.iter().position(|item| item.id == id)?;
        let item = self.items.remove(global_index)?;
        Some((local_index, item))
    }

    pub(super) fn restore(
        &mut self,
        index: usize,
        mut item: QueuedAgentPrompt,
    ) -> Result<usize, Box<(String, QueuedAgentPrompt)>> {
        if self.len_for(&item.conversation_id) >= MAX_QUEUED_PROMPTS {
            return Err(Box::new((
                format!("当前会话队列已满（最多 {MAX_QUEUED_PROMPTS} 条），无法恢复被移除的消息"),
                item,
            )));
        }
        if self.items.len() >= MAX_TOTAL_QUEUED_PROMPTS {
            return Err(Box::new((
                format!(
                    "跨会话排队消息合计最多 {MAX_TOTAL_QUEUED_PROMPTS} 条，无法恢复被移除的消息"
                ),
                item,
            )));
        }
        let item_bytes = prompt_payload_bytes(&item.request);
        let next_payload = self
            .payload_bytes_for(&item.conversation_id)
            .saturating_add(item_bytes);
        if next_payload > MAX_QUEUED_PROMPT_BYTES {
            return Err(Box::new((
                format!(
                    "恢复后当前会话排队消息超过 {} MB 上限",
                    MAX_QUEUED_PROMPT_BYTES / (1024 * 1024)
                ),
                item,
            )));
        }
        let total_payload = self.payload_bytes().saturating_add(item_bytes);
        if total_payload > MAX_TOTAL_QUEUED_PROMPT_BYTES {
            return Err(Box::new((
                format!(
                    "恢复后跨会话排队消息合计超过 {} MB 上限",
                    MAX_TOTAL_QUEUED_PROMPT_BYTES / (1024 * 1024)
                ),
                item,
            )));
        }
        if self.items.iter().any(|existing| existing.id == item.id) {
            self.next_id = self.next_id.saturating_add(1);
            item.id = self.next_id;
        } else {
            self.next_id = self.next_id.max(item.id);
        }
        let scoped_indices = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(global_index, existing)| {
                (existing.conversation_id == item.conversation_id).then_some(global_index)
            })
            .collect::<Vec<_>>();
        let local_index = index.min(scoped_indices.len());
        let insert_at = if local_index < scoped_indices.len() {
            scoped_indices[local_index]
        } else {
            scoped_indices
                .last()
                .map_or(self.items.len(), |global_index| global_index + 1)
        };
        self.items.insert(insert_at, item);
        Ok(local_index)
    }

    pub(super) fn clear(&mut self) -> usize {
        let count = self.items.len();
        self.items.clear();
        count
    }

    pub(super) fn clear_for(&mut self, conversation_id: &str) -> usize {
        let before = self.items.len();
        self.items
            .retain(|item| item.conversation_id != conversation_id);
        before.saturating_sub(self.items.len())
    }

    pub(super) fn take_all_for(
        &mut self,
        conversation_id: &str,
    ) -> Vec<(usize, QueuedAgentPrompt)> {
        let mut removed = Vec::new();
        let mut kept = VecDeque::with_capacity(self.items.len());
        while let Some(item) = self.items.pop_front() {
            if item.conversation_id == conversation_id {
                let index = removed.len();
                removed.push((index, item));
            } else {
                kept.push_back(item);
            }
        }
        self.items = kept;
        removed
    }
}

fn prompt_payload_bytes(prompt: &AgentPrompt) -> usize {
    prompt.text.len()
        + prompt.files.iter().map(file_payload_bytes).sum::<usize>()
        + prompt
            .mentions
            .iter()
            .map(|mention| mention.name.len() + mention.value.len())
            .sum::<usize>()
}

fn file_payload_bytes(file: &AgentPromptFile) -> usize {
    file.mime.len() + file.filename.len() + file.url.len()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn queued_request(text: &str) -> AgentPrompt {
        AgentPrompt::new(text)
    }

    #[test]
    fn queued_prompt_keeps_sent_image_metadata_in_order() {
        let mut queue = AiPromptQueue::default();
        let images = vec![
            AiPromptImage {
                path: PathBuf::from("/tmp/first.png"),
                filename: "first.png".to_owned(),
                mime: "image/png".to_owned(),
            },
            AiPromptImage {
                path: PathBuf::from("/tmp/second.png"),
                filename: "second.png".to_owned(),
                mime: "image/png".to_owned(),
            },
        ];
        queue
            .enqueue_with_images(
                "chat".to_owned(),
                "compare".to_owned(),
                queued_request("wire"),
                Vec::new(),
                images.clone(),
            )
            .unwrap();
        let queued = queue.pop_next("chat").unwrap();
        assert_eq!(queued.images, images);
    }

    #[test]
    fn queue_pops_prompts_in_order_without_discarding_other_conversations() {
        let mut queue = AiPromptQueue::default();
        queue
            .enqueue(
                "chat-a".to_owned(),
                "first".to_owned(),
                queued_request("wire first"),
                vec!["src/main.rs".to_owned()],
            )
            .unwrap();
        queue
            .enqueue(
                "chat-b".to_owned(),
                "other".to_owned(),
                queued_request("wire other"),
                Vec::new(),
            )
            .unwrap();
        queue
            .enqueue(
                "chat-a".to_owned(),
                "second".to_owned(),
                queued_request("wire second"),
                Vec::new(),
            )
            .unwrap();
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.len_for("chat-a"), 2);
        assert_eq!(queue.len_for("chat-b"), 1);
        let first = queue.pop_next("chat-a").unwrap();
        assert_eq!(first.display_prompt, "first");
        assert_eq!(first.context_count(), 1);
        assert_eq!(queue.len_for("chat-a"), 1);
        assert_eq!(queue.len_for("chat-b"), 1);
        let second = queue.pop_next("chat-a").unwrap();
        assert_eq!(second.display_prompt, "second");
        assert!(queue.pop_next("chat-a").is_none());
        let other = queue.pop_next("chat-b").unwrap();
        assert_eq!(other.display_prompt, "other");
        assert!(queue.pop_next("chat-b").is_none());
        assert!(queue.is_empty());
    }

    #[test]
    fn queue_keeps_per_conversation_order_and_scoped_limits() {
        let mut queue = AiPromptQueue::default();
        for name in ["a-one", "b-one", "a-two", "b-two", "a-three"] {
            let conversation = if name.starts_with('a') {
                "chat-a"
            } else {
                "chat-b"
            };
            queue
                .enqueue(
                    conversation.to_owned(),
                    name.to_owned(),
                    queued_request(name),
                    Vec::new(),
                )
                .unwrap();
        }
        let a_two = queue
            .items_for("chat-a")
            .find(|item| item.display_prompt == "a-two")
            .unwrap()
            .id;
        assert_eq!(queue.position(a_two), Some(1));
        assert_eq!(queue.conversation_len(a_two), Some(3));
        assert_eq!(queue.move_by(a_two, -1), Some(0));
        let order = queue
            .items_for("chat-a")
            .map(|item| item.display_prompt.as_str())
            .collect::<Vec<_>>();
        assert_eq!(order, ["a-two", "a-one", "a-three"]);
        let b_order = queue
            .items_for("chat-b")
            .map(|item| item.display_prompt.as_str())
            .collect::<Vec<_>>();
        assert_eq!(b_order, ["b-one", "b-two"]);
        let a_one = queue
            .items_for("chat-a")
            .find(|item| item.display_prompt == "a-one")
            .unwrap()
            .id;
        let (removed_index, removed) = queue.take(a_one).unwrap();
        assert_eq!(removed_index, 1);
        assert_eq!(queue.restore(removed_index, removed).unwrap(), 1);
        let restored_order = queue
            .items_for("chat-a")
            .map(|item| item.display_prompt.as_str())
            .collect::<Vec<_>>();
        assert_eq!(restored_order, ["a-two", "a-one", "a-three"]);
        assert_eq!(queue.len_for("chat-b"), 2);

        for index in 3..MAX_QUEUED_PROMPTS {
            queue
                .enqueue(
                    "chat-a".to_owned(),
                    format!("a-{index}"),
                    queued_request("wire"),
                    Vec::new(),
                )
                .unwrap();
        }
        assert!(queue.len_for("chat-a") == MAX_QUEUED_PROMPTS);
        let error = queue
            .enqueue(
                "chat-a".to_owned(),
                "overflow".to_owned(),
                queued_request("wire"),
                Vec::new(),
            )
            .unwrap_err();
        assert!(error.contains("当前会话队列已满"));
        queue
            .enqueue(
                "chat-b".to_owned(),
                "still-accepted".to_owned(),
                queued_request("wire"),
                Vec::new(),
            )
            .unwrap();
        assert_eq!(queue.len_for("chat-b"), 3);
        assert_eq!(queue.clear_for("chat-a"), MAX_QUEUED_PROMPTS);
        assert!(queue.is_empty_for("chat-a"));
        assert_eq!(queue.len_for("chat-b"), 3);
    }

    #[test]
    fn queue_take_all_for_returns_ordered_indices_and_restores_in_place() {
        let mut queue = AiPromptQueue::default();
        for name in ["a-one", "b-one", "a-two", "a-three"] {
            let conversation = if name.starts_with('a') {
                "chat-a"
            } else {
                "chat-b"
            };
            queue
                .enqueue(
                    conversation.to_owned(),
                    name.to_owned(),
                    queued_request(name),
                    Vec::new(),
                )
                .unwrap();
        }
        let removed = queue.take_all_for("chat-a");
        assert_eq!(removed.len(), 3);
        assert!(
            removed
                .iter()
                .enumerate()
                .all(|(position, (index, _))| *index == position)
        );
        assert_eq!(
            removed
                .iter()
                .map(|(_, item)| item.display_prompt.as_str())
                .collect::<Vec<_>>(),
            vec!["a-one", "a-two", "a-three"]
        );
        assert!(queue.is_empty_for("chat-a"));
        assert_eq!(queue.len_for("chat-b"), 1);
        for (index, item) in removed {
            queue.restore(index, item).unwrap();
        }
        assert_eq!(
            queue
                .items_for("chat-a")
                .map(|item| item.display_prompt.as_str())
                .collect::<Vec<_>>(),
            vec!["a-one", "a-two", "a-three"]
        );
    }

    #[test]
    fn queue_enforces_cross_conversation_total_limit() {
        let mut queue = AiPromptQueue::default();
        for conversation in 0..4 {
            for index in 0..MAX_QUEUED_PROMPTS {
                queue
                    .enqueue(
                        format!("chat-{conversation}"),
                        format!("prompt {index}"),
                        queued_request("wire"),
                        Vec::new(),
                    )
                    .unwrap();
            }
        }
        assert_eq!(queue.len(), MAX_TOTAL_QUEUED_PROMPTS);
        let error = queue
            .enqueue(
                "chat-extra".to_owned(),
                "overflow".to_owned(),
                queued_request("wire"),
                Vec::new(),
            )
            .unwrap_err();
        assert!(error.contains("跨会话排队消息合计最多"));
        assert_eq!(queue.len(), MAX_TOTAL_QUEUED_PROMPTS);
    }

    #[test]
    fn queue_limits_count_and_payload_without_dropping_existing_items() {
        let mut queue = AiPromptQueue::default();
        for index in 0..MAX_QUEUED_PROMPTS {
            queue
                .enqueue(
                    "chat".to_owned(),
                    format!("prompt {index}"),
                    queued_request("wire"),
                    Vec::new(),
                )
                .unwrap();
        }
        let error = queue
            .enqueue(
                "chat".to_owned(),
                "overflow".to_owned(),
                queued_request("wire"),
                Vec::new(),
            )
            .unwrap_err();
        assert!(error.contains("队列已满"));
        assert_eq!(queue.len(), MAX_QUEUED_PROMPTS);

        let mut oversized = AiPromptQueue::default();
        let mut request = queued_request("text");
        request.files.push(AgentPromptFile {
            mime: "image/png".to_owned(),
            filename: "large.png".to_owned(),
            url: "x".repeat(MAX_QUEUED_PROMPT_BYTES),
        });
        let error = oversized
            .enqueue("chat".to_owned(), "image".to_owned(), request, Vec::new())
            .unwrap_err();
        assert!(error.contains("上限"));
        assert!(oversized.is_empty());
    }

    #[test]
    fn queue_removes_individual_items_and_clears_all() {
        let mut queue = AiPromptQueue::default();
        queue
            .enqueue(
                "chat".to_owned(),
                "one".to_owned(),
                queued_request("one"),
                Vec::new(),
            )
            .unwrap();
        queue
            .enqueue(
                "chat".to_owned(),
                "two".to_owned(),
                queued_request("two"),
                Vec::new(),
            )
            .unwrap();
        let second_id = queue.items().nth(1).unwrap().id;
        assert!(queue.remove(second_id).is_some());
        assert_eq!(queue.len(), 1);
        assert!(queue.remove(second_id).is_none());
        assert_eq!(queue.clear(), 1);
        assert!(queue.is_empty());
    }

    #[test]
    fn queue_payload_includes_text_files_and_mentions() {
        let mut request = queued_request("hello");
        request.files.push(AgentPromptFile {
            mime: "image/png".to_owned(),
            filename: "a.png".to_owned(),
            url: "data:image/png;base64,abc".to_owned(),
        });
        request.mentions.push(deveco_agent::AgentPromptMention {
            name: "build".to_owned(),
            value: "agent:build".to_owned(),
            start: 0,
            end: 6,
        });
        let size = prompt_payload_bytes(&request);
        assert!(size >= "hello".len() + "a.png".len() + "agent:build".len());
    }

    #[test]
    fn queue_reorders_items_within_bounds() {
        let mut queue = AiPromptQueue::default();
        for name in ["one", "two", "three"] {
            queue
                .enqueue(
                    "chat".to_owned(),
                    name.to_owned(),
                    queued_request(name),
                    Vec::new(),
                )
                .unwrap();
        }
        let ids = queue.items().map(|item| item.id).collect::<Vec<_>>();
        assert_eq!(queue.move_by(ids[0], -1), None);
        assert_eq!(queue.move_by(ids[2], 1), None);
        assert_eq!(queue.move_by(ids[0], 1), Some(1));
        let order = queue
            .items()
            .map(|item| item.display_prompt.clone())
            .collect::<Vec<_>>();
        assert_eq!(order, ["two", "one", "three"]);
        assert_eq!(queue.move_by(ids[0], 1), Some(2));
        let order = queue
            .items()
            .map(|item| item.display_prompt.clone())
            .collect::<Vec<_>>();
        assert_eq!(order, ["two", "three", "one"]);
        assert_eq!(queue.move_by(999, 1), None);
    }

    #[test]
    fn queue_long_jump_moves_item_instead_of_swapping_endpoints() {
        let mut queue = AiPromptQueue::default();
        for name in ["one", "two", "three", "four"] {
            queue
                .enqueue(
                    "chat".to_owned(),
                    name.to_owned(),
                    queued_request(name),
                    Vec::new(),
                )
                .unwrap();
        }
        let ids = queue.items().map(|item| item.id).collect::<Vec<_>>();
        assert_eq!(queue.move_by(ids[0], 2), Some(2));
        let order = queue
            .items()
            .map(|item| item.display_prompt.clone())
            .collect::<Vec<_>>();
        assert_eq!(order, ["two", "three", "one", "four"]);
        assert_eq!(queue.move_by(ids[3], -3), Some(0));
        let order = queue
            .items()
            .map(|item| item.display_prompt.clone())
            .collect::<Vec<_>>();
        assert_eq!(order, ["four", "two", "three", "one"]);
        assert_eq!(queue.move_by(ids[3], 3), Some(3));
        let order = queue
            .items()
            .map(|item| item.display_prompt.clone())
            .collect::<Vec<_>>();
        assert_eq!(order, ["two", "three", "one", "four"]);
        assert_eq!(queue.move_by(ids[0], 4), None);
    }

    #[test]
    fn queue_reorder_keeps_other_conversations_untouched() {
        let mut queue = AiPromptQueue::default();
        for (conversation, name) in [
            ("chat-a", "a-one"),
            ("chat-b", "b-one"),
            ("chat-a", "a-two"),
            ("chat-b", "b-two"),
            ("chat-a", "a-three"),
        ] {
            queue
                .enqueue(
                    conversation.to_owned(),
                    name.to_owned(),
                    queued_request(name),
                    Vec::new(),
                )
                .unwrap();
        }
        let ids = queue.items().map(|item| item.id).collect::<Vec<_>>();
        assert_eq!(queue.move_by(ids[0], 2), Some(2));
        let order = queue
            .items()
            .map(|item| (item.conversation_id.clone(), item.display_prompt.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            order,
            [
                ("chat-b".to_owned(), "b-one".to_owned()),
                ("chat-a".to_owned(), "a-two".to_owned()),
                ("chat-b".to_owned(), "b-two".to_owned()),
                ("chat-a".to_owned(), "a-three".to_owned()),
                ("chat-a".to_owned(), "a-one".to_owned()),
            ]
        );
        assert_eq!(queue.move_by(ids[1], 1), Some(1));
        let other = queue
            .items()
            .map(|item| (item.conversation_id.clone(), item.display_prompt.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            other,
            [
                ("chat-a".to_owned(), "a-two".to_owned()),
                ("chat-b".to_owned(), "b-two".to_owned()),
                ("chat-b".to_owned(), "b-one".to_owned()),
                ("chat-a".to_owned(), "a-three".to_owned()),
                ("chat-a".to_owned(), "a-one".to_owned()),
            ]
        );
    }

    #[test]
    fn queue_take_and_restore_round_trip_keeps_slot_and_order() {
        let mut queue = AiPromptQueue::default();
        for name in ["first", "second", "third"] {
            queue
                .enqueue(
                    "chat".to_owned(),
                    name.to_owned(),
                    queued_request(name),
                    vec![format!("ctx-{name}")],
                )
                .unwrap();
        }
        let removed_id = queue.items().nth(1).unwrap().id;
        let (index, item) = queue.take(removed_id).unwrap();
        assert_eq!(index, 1);
        assert_eq!(queue.len(), 2);
        assert!(queue.take(removed_id).is_none());
        let restored = queue.restore(index, item).unwrap();
        assert_eq!(restored, 1);
        let order = queue
            .items()
            .map(|item| item.display_prompt.clone())
            .collect::<Vec<_>>();
        assert_eq!(order, ["first", "second", "third"]);
        assert_eq!(queue.items().nth(1).unwrap().context_count(), 1);
    }

    #[test]
    fn queue_restore_rejects_full_queue_and_keeps_item() {
        let mut queue = AiPromptQueue::default();
        for index in 0..MAX_QUEUED_PROMPTS {
            queue
                .enqueue(
                    "chat".to_owned(),
                    format!("prompt {index}"),
                    queued_request("wire"),
                    Vec::new(),
                )
                .unwrap();
        }
        let (index, item) = queue.take(1).unwrap();
        queue
            .enqueue(
                "chat".to_owned(),
                "replacement".to_owned(),
                queued_request("wire"),
                Vec::new(),
            )
            .unwrap();
        let error = queue.restore(index, item).unwrap_err();
        assert!(error.0.contains("队列已满"));
        assert_eq!(error.1.display_prompt, "prompt 0");
        assert_eq!(queue.len(), MAX_QUEUED_PROMPTS);
    }
}
