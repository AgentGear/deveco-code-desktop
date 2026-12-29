use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use deveco_core::{
    ChangeBaseline, HunkDecision, ReviewDiff, Workspace, compose_review_text, diff_text,
    restore_review_file,
};
use rune::Tx;

#[cfg(debug_assertions)]
use super::WorkspaceMode;
use super::agent_sessions::unix_now;
use super::{AiInspectorTab, App};

const MAX_AGENT_CHANGE_REVIEWS: usize = 16;
static REVIEW_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static CHANGE_FILE_FOCUS_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChangeFileFocus {
    pub(super) review_id: String,
    pub(super) file_index: usize,
    pub(super) sequence: u64,
}

pub(super) fn change_file_focus_key(review_id: &str, file_index: usize, sequence: u64) -> String {
    format!("ai-change-file-focus-{review_id}-{file_index}-{sequence}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChangeHunkFocus {
    pub(super) review_id: String,
    pub(super) file_index: usize,
    pub(super) hunk_index: usize,
}

pub(super) fn change_hunk_key(review_id: &str, file_index: usize, hunk_index: usize) -> String {
    format!("ai-review-hunk-{review_id}-{file_index}-{hunk_index}")
}

fn adjacent_review_file_index(
    current: Option<usize>,
    file_count: usize,
    forward: bool,
) -> Option<usize> {
    if file_count == 0 {
        return None;
    }
    let Some(current) = current else {
        return Some(if forward { 0 } else { file_count - 1 });
    };
    let current = current.min(file_count - 1);
    if file_count == 1 {
        return Some(0);
    }
    Some(if forward {
        (current + 1) % file_count
    } else {
        (current + file_count - 1) % file_count
    })
}

fn adjacent_review_hunk_index(
    current: Option<usize>,
    hunk_count: usize,
    forward: bool,
) -> Option<usize> {
    if hunk_count == 0 {
        return None;
    }
    let Some(current) = current else {
        return Some(if forward { 0 } else { hunk_count - 1 });
    };
    let current = current.min(hunk_count - 1);
    if hunk_count == 1 {
        return Some(0);
    }
    Some(if forward {
        (current + 1) % hunk_count
    } else {
        (current + hunk_count - 1) % hunk_count
    })
}

fn focused_review_hunk_index(
    focus: Option<&ChangeHunkFocus>,
    review_id: &str,
    file_index: usize,
    hunk_count: usize,
) -> Option<usize> {
    if hunk_count == 0 {
        return None;
    }
    focus
        .filter(|focus| {
            focus.review_id == review_id
                && focus.file_index == file_index
                && focus.hunk_index < hunk_count
        })
        .map(|focus| focus.hunk_index)
}

fn composed_hunk_range(
    before: &str,
    after: &str,
    diff: &ReviewDiff,
    decisions: &[HunkDecision],
    hunk_index: usize,
) -> Option<(usize, usize)> {
    if diff.truncated || decisions.len() != diff.hunks.len() || hunk_index >= diff.hunks.len() {
        return None;
    }
    let mut old_cursor = 0usize;
    let mut composed_cursor = 0usize;
    for (index, hunk) in diff.hunks.iter().enumerate() {
        if hunk.old_byte_start < old_cursor
            || hunk.old_byte_end < hunk.old_byte_start
            || hunk.old_byte_end > before.len()
            || hunk.new_byte_end < hunk.new_byte_start
            || hunk.new_byte_end > after.len()
            || !before.is_char_boundary(hunk.old_byte_start)
            || !before.is_char_boundary(hunk.old_byte_end)
            || !after.is_char_boundary(hunk.new_byte_start)
            || !after.is_char_boundary(hunk.new_byte_end)
        {
            return None;
        }
        composed_cursor += hunk.old_byte_start - old_cursor;
        let chosen_len = match decisions[index] {
            HunkDecision::Pending | HunkDecision::Accepted => {
                hunk.new_byte_end - hunk.new_byte_start
            }
            HunkDecision::Rejected => hunk.old_byte_end - hunk.old_byte_start,
        };
        if index == hunk_index {
            return Some((composed_cursor, composed_cursor + chosen_len));
        }
        composed_cursor += chosen_len;
        old_cursor = hunk.old_byte_end;
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReviewDecision {
    Pending,
    Accepted,
    Rejected,
    Partial,
}

impl ReviewDecision {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Pending => "待审阅",
            Self::Accepted => "已接受",
            Self::Rejected => "已回滚",
            Self::Partial => "部分审阅",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct ReviewedFile {
    pub(super) relative_path: PathBuf,
    pub(super) before: Option<String>,
    pub(super) after: Option<String>,
    pub(super) diff: ReviewDiff,
    pub(super) decision: ReviewDecision,
    pub(super) hunk_decisions: Vec<HunkDecision>,
}

impl ReviewedFile {
    fn new(
        relative_path: PathBuf,
        before: Option<String>,
        after: Option<String>,
        diff: ReviewDiff,
    ) -> Self {
        let hunk_decisions = vec![HunkDecision::Pending; diff.hunks.len()];
        Self {
            relative_path,
            before,
            after,
            diff,
            decision: ReviewDecision::Pending,
            hunk_decisions,
        }
    }

    pub(super) fn kind_label(&self) -> &'static str {
        match (&self.before, &self.after) {
            (None, Some(_)) => "新增",
            (Some(_), None) => "删除",
            _ => "修改",
        }
    }

    pub(super) fn can_review_hunks(&self) -> bool {
        !self.diff.truncated
            && !self.diff.hunks.is_empty()
            && self.hunk_decisions.len() == self.diff.hunks.len()
    }

    fn expected_content(&self) -> Result<Option<String>, ()> {
        if self.can_review_hunks() {
            review_content_for(&self.before, &self.after, &self.diff, &self.hunk_decisions)
        } else {
            Ok(self.after.clone())
        }
    }

    fn sync_decision(&mut self) {
        if !self.can_review_hunks() {
            return;
        }
        let pending = self
            .hunk_decisions
            .iter()
            .filter(|decision| **decision == HunkDecision::Pending)
            .count();
        let accepted = self
            .hunk_decisions
            .iter()
            .filter(|decision| **decision == HunkDecision::Accepted)
            .count();
        let rejected = self
            .hunk_decisions
            .iter()
            .filter(|decision| **decision == HunkDecision::Rejected)
            .count();
        self.decision = if pending == self.hunk_decisions.len() {
            ReviewDecision::Pending
        } else if accepted == self.hunk_decisions.len() {
            ReviewDecision::Accepted
        } else if rejected == self.hunk_decisions.len() {
            ReviewDecision::Rejected
        } else {
            ReviewDecision::Partial
        };
    }
}

fn review_content_for(
    before: &Option<String>,
    after: &Option<String>,
    diff: &ReviewDiff,
    decisions: &[HunkDecision],
) -> Result<Option<String>, ()> {
    let text = compose_review_text(
        before.as_deref().unwrap_or_default(),
        after.as_deref().unwrap_or_default(),
        diff,
        decisions,
    )
    .ok_or(())?;
    let all_rejected = decisions
        .iter()
        .all(|decision| *decision == HunkDecision::Rejected);
    let all_applied = decisions
        .iter()
        .all(|decision| *decision != HunkDecision::Rejected);
    Ok(match (before, after) {
        (None, Some(_)) if all_rejected => None,
        (Some(_), None) if all_applied => None,
        _ => Some(text),
    })
}

#[derive(Clone, Debug)]
pub(super) struct ChangeReview {
    pub(super) id: String,
    pub(super) conversation_id: Option<String>,
    pub(super) workspace_root: PathBuf,
    pub(super) files: Vec<ReviewedFile>,
    pub(super) complete: bool,
    pub(super) anchor_item_count: usize,
}

impl ChangeReview {
    pub(super) fn anchor_position(&self, visible_count: usize) -> usize {
        self.anchor_item_count.min(visible_count)
    }

    pub(super) fn added(&self) -> usize {
        self.files.iter().map(|file| file.diff.added).sum()
    }

    pub(super) fn removed(&self) -> usize {
        self.files.iter().map(|file| file.diff.removed).sum()
    }

    pub(super) fn pending_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| file_has_pending(file))
            .count()
    }

    pub(super) fn has_open_decisions(&self) -> bool {
        self.files.iter().any(|file| {
            matches!(
                file.decision,
                ReviewDecision::Pending | ReviewDecision::Partial
            )
        })
    }

    pub(super) fn total_hunk_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| file.can_review_hunks())
            .map(|file| file.diff.hunks.len())
            .sum()
    }

    pub(super) fn pending_hunk_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| file.can_review_hunks())
            .map(|file| {
                file.hunk_decisions
                    .iter()
                    .filter(|decision| **decision == HunkDecision::Pending)
                    .count()
            })
            .sum()
    }

    pub(super) fn decided_hunk_count(&self) -> usize {
        self.total_hunk_count()
            .saturating_sub(self.pending_hunk_count())
    }

    pub(super) fn accepted_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| file.decision == ReviewDecision::Accepted)
            .count()
    }

    pub(super) fn rejected_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| file.decision == ReviewDecision::Rejected)
            .count()
    }

    pub(super) fn partial_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| file.decision == ReviewDecision::Partial)
            .count()
    }

    pub(super) fn status_label(&self) -> &'static str {
        if self.pending_count() > 0 {
            "待审阅"
        } else if self.accepted_count() == 0 && self.partial_count() == 0 {
            "已全部回滚"
        } else if self.rejected_count() == 0 && self.partial_count() == 0 {
            "已全部接受"
        } else {
            "部分接受"
        }
    }
}

fn file_has_pending(file: &ReviewedFile) -> bool {
    if file.can_review_hunks() {
        file.hunk_decisions.contains(&HunkDecision::Pending)
    } else {
        file.decision == ReviewDecision::Pending
    }
}

fn file_can_rollback(file: &ReviewedFile) -> bool {
    if file.can_review_hunks() {
        file.hunk_decisions
            .iter()
            .any(|decision| *decision != HunkDecision::Rejected)
    } else {
        file.decision != ReviewDecision::Rejected
    }
}

pub(super) fn ordered_change_reviews(
    reviews: Vec<(usize, &ChangeReview)>,
    visible_count: usize,
) -> Vec<(usize, &ChangeReview)> {
    let mut ordered = reviews
        .into_iter()
        .rev()
        .map(|(_, review)| (review.anchor_position(visible_count), review))
        .collect::<Vec<_>>();
    ordered.sort_by_key(|(position, _)| *position);
    ordered
}

#[derive(Clone)]
struct ReviewMutationPlan {
    index: usize,
    relative_path: PathBuf,
    expected_current: Option<String>,
    target: Option<String>,
    next_hunk_decisions: Option<Vec<HunkDecision>>,
    next_decision: Option<ReviewDecision>,
}

impl ReviewMutationPlan {
    fn changes_disk(&self) -> bool {
        self.expected_current != self.target
    }
}

fn mutation_plan_for_decisions(
    file_index: usize,
    file: &ReviewedFile,
    decisions: Vec<HunkDecision>,
) -> Result<ReviewMutationPlan, ()> {
    let expected_current = file.expected_content()?;
    let target = review_content_for(&file.before, &file.after, &file.diff, &decisions)?;
    Ok(ReviewMutationPlan {
        index: file_index,
        relative_path: file.relative_path.clone(),
        expected_current,
        target,
        next_hunk_decisions: Some(decisions),
        next_decision: None,
    })
}

fn mutation_plan_for_legacy(
    file_index: usize,
    file: &ReviewedFile,
    decision: ReviewDecision,
    target: Option<String>,
) -> ReviewMutationPlan {
    ReviewMutationPlan {
        index: file_index,
        relative_path: file.relative_path.clone(),
        expected_current: file.after.clone(),
        target,
        next_hunk_decisions: None,
        next_decision: Some(decision),
    }
}

impl App {
    pub(super) fn move_change_review_file_selection(&mut self, forward: bool, tx: &mut Tx) -> bool {
        let Some(review) = self.selected_change_review().cloned() else {
            return false;
        };
        let current = self.selected_review_file.as_ref().and_then(|selected| {
            review
                .files
                .iter()
                .position(|file| &file.relative_path == selected)
        });
        let Some(file_index) = adjacent_review_file_index(current, review.files.len(), forward)
        else {
            return false;
        };
        let relative_path = review.files[file_index].relative_path.clone();
        self.selected_review_id = Some(review.id.clone());
        self.selected_review_file = Some(relative_path);
        self.show_ai_inspector_tab(AiInspectorTab::Changes);
        self.change_hunk_focus = None;
        let sequence = CHANGE_FILE_FOCUS_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.change_file_focus = Some(ChangeFileFocus {
            review_id: review.id.clone(),
            file_index,
            sequence,
        });
        tx.scroll_into_view_in(
            "ai-change-file-scroll",
            change_file_focus_key(&review.id, file_index, sequence),
        );
        tx.focus(format!("ai-change-file-{}-{file_index}", review.id), true);
        tx.animated();
        true
    }

    pub(super) fn move_change_review_hunk_selection(&mut self, forward: bool, tx: &mut Tx) -> bool {
        let Some(review) = self.selected_change_review().cloned() else {
            return false;
        };
        let Some((_, file_index)) = self.selected_change_review_target() else {
            return false;
        };
        let Some(file) = review.files.get(file_index) else {
            return false;
        };
        if !file.can_review_hunks() {
            return false;
        }
        let hunk_count = file.diff.hunks.len();
        let current = focused_review_hunk_index(
            self.change_hunk_focus.as_ref(),
            &review.id,
            file_index,
            hunk_count,
        );
        let Some(hunk_index) = adjacent_review_hunk_index(current, hunk_count, forward) else {
            return false;
        };
        self.selected_review_id = Some(review.id.clone());
        self.selected_review_file = Some(file.relative_path.clone());
        self.show_ai_inspector_tab(AiInspectorTab::Changes);
        self.change_hunk_focus = Some(ChangeHunkFocus {
            review_id: review.id.clone(),
            file_index,
            hunk_index,
        });
        tx.scroll_into_view_in(
            "ai-review-diff-scroll",
            change_hunk_key(&review.id, file_index, hunk_index),
        );
        tx.focus_when_shown(
            format!("ai-hunk-header-{}-{file_index}-{hunk_index}", review.id),
            true,
        );
        tx.animated();
        self.notice = Some(format!(
            "第 {} / {} 处修改 · {}",
            hunk_index + 1,
            hunk_count,
            file.relative_path.display()
        ));
        true
    }

    pub(super) fn select_change_review_hunk_focus(
        &mut self,
        review_id: &str,
        file_index: usize,
        hunk_index: usize,
    ) {
        let next = ChangeHunkFocus {
            review_id: review_id.to_owned(),
            file_index,
            hunk_index,
        };
        if self.change_hunk_focus.as_ref() != Some(&next) {
            self.change_hunk_focus = Some(next);
        }
    }

    pub(super) fn selected_change_review_hunk_index(
        &self,
        review_id: &str,
        file_index: usize,
        hunk_count: usize,
    ) -> Option<usize> {
        focused_review_hunk_index(
            self.change_hunk_focus.as_ref(),
            review_id,
            file_index,
            hunk_count,
        )
        .or_else(|| (hunk_count > 0).then_some(0))
    }

    pub(super) fn accept_current_change_review_hunk(&mut self, tx: &mut Tx) {
        self.decide_current_change_review_hunk(HunkDecision::Accepted, tx);
    }

    pub(super) fn rollback_current_change_review_hunk(&mut self, tx: &mut Tx) {
        self.decide_current_change_review_hunk(HunkDecision::Rejected, tx);
    }

    fn decide_current_change_review_hunk(&mut self, decision: HunkDecision, tx: &mut Tx) {
        let Some((review_id, file_index, hunk_index)) = self.selected_change_review_hunk_target()
        else {
            self.notice = Some("当前文件没有可审阅的修改块".to_owned());
            return;
        };
        let Some(file) = self.change_review_file(&review_id, file_index) else {
            self.notice = Some("当前审阅文件已不可用".to_owned());
            return;
        };
        let current = file
            .hunk_decisions
            .get(hunk_index)
            .copied()
            .unwrap_or(HunkDecision::Pending);
        if current == decision {
            self.notice = Some(match decision {
                HunkDecision::Accepted => format!("第 {} 处修改已接受", hunk_index + 1),
                HunkDecision::Rejected => format!("第 {} 处修改已回滚", hunk_index + 1),
                HunkDecision::Pending => "该修改块仍待审阅".to_owned(),
            });
        } else {
            self.set_change_review_hunk_decision(&review_id, file_index, hunk_index, decision);
            self.select_change_review_hunk_focus(&review_id, file_index, hunk_index);
        }
        self.reveal_change_review_after_action(tx);
        tx.focus_when_shown(
            format!("ai-hunk-header-{review_id}-{file_index}-{hunk_index}"),
            true,
        );
    }

    pub(super) fn open_change_review_hunk_in_editor(
        &mut self,
        review_id: String,
        file_index: usize,
        hunk_index: usize,
        tx: &mut Tx,
    ) {
        let Some(file) = self.change_review_file(&review_id, file_index) else {
            self.notice = Some("当前审阅文件已不可用".to_owned());
            return;
        };
        if !file.can_review_hunks() || hunk_index >= file.diff.hunks.len() {
            self.select_change_review_file(review_id, file.relative_path.clone(), tx);
            return;
        }
        let range = composed_hunk_range(
            file.before.as_deref().unwrap_or_default(),
            file.after.as_deref().unwrap_or_default(),
            &file.diff,
            &file.hunk_decisions,
            hunk_index,
        );
        let expected =
            review_content_for(&file.before, &file.after, &file.diff, &file.hunk_decisions)
                .ok()
                .flatten();
        let focus_review_id = review_id.clone();
        self.selected_review_id = Some(review_id);
        self.selected_review_file = Some(file.relative_path.clone());
        self.select_change_review_hunk_focus(&focus_review_id, file_index, hunk_index);
        if !self.open_relative_path(file.relative_path.clone(), None) {
            self.register_ai_inspector_tab(AiInspectorTab::Changes);
            return;
        }
        let mut exact = true;
        if let (Some(index), Some((start, end))) = (self.active_tab, range)
            && let Some(document) = self.documents.get_mut(index)
        {
            let start = super::floor_char_boundary(&document.edit.text, start);
            if expected.as_deref() == Some(document.edit.text.as_str()) {
                let end = super::floor_char_boundary(&document.edit.text, end);
                document.edit.set_selection(start, end.max(start));
            } else {
                exact = false;
                document.edit.set_caret(start);
            }
        }
        self.show_ai_inspector_tab(AiInspectorTab::Editor);
        self.notice = Some(if exact {
            format!("已在检查器编辑器中定位第 {} 处修改", hunk_index + 1)
        } else {
            format!(
                "文件内容已变化，已按偏移近似定位第 {} 处修改",
                hunk_index + 1
            )
        });
        self.focus_editor(tx);
    }

    pub(super) fn finalize_pending_agent_changes(&mut self) {
        if self.agent_change_baseline.is_some() {
            self.refresh_workspace();
            self.finish_agent_change_review();
        }
    }

    pub(super) fn capture_agent_change_baseline(&mut self) {
        if let Some(workspace) = self.workspace.as_mut() {
            workspace.refresh();
        }
        self.agent_change_baseline = self.workspace.as_ref().map(ChangeBaseline::capture);
    }

    pub(super) fn finish_agent_change_review(&mut self) {
        let Some(baseline) = self.agent_change_baseline.take() else {
            return;
        };
        let Some(workspace) = self.workspace.as_ref() else {
            return;
        };
        let comparison = baseline.compare(workspace);
        if comparison.files.is_empty() {
            if !comparison.complete {
                self.notice = Some("部分文件超出审阅上限，本次未生成完整的修改列表".to_owned());
            }
            return;
        }
        let files = comparison
            .files
            .into_iter()
            .map(|change| {
                let diff = diff_text(
                    change.before.as_deref().unwrap_or_default(),
                    change.after.as_deref().unwrap_or_default(),
                );
                ReviewedFile::new(change.relative_path, change.before, change.after, diff)
            })
            .collect::<Vec<_>>();
        let sequence = REVIEW_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let id = format!("change-{}-{sequence}", unix_now());
        let first_path = files
            .first()
            .map(|file| file.relative_path.clone())
            .unwrap_or_default();
        let file_count = files.len();
        let anchor_item_count = self.agent_items.len();
        self.change_reviews.push_front(ChangeReview {
            id: id.clone(),
            conversation_id: self.active_conversation.clone(),
            workspace_root: workspace.root().to_path_buf(),
            files,
            complete: comparison.complete,
            anchor_item_count,
        });
        self.change_reviews.truncate(MAX_AGENT_CHANGE_REVIEWS);
        self.selected_review_id = Some(id);
        self.selected_review_file = Some(first_path);
        self.change_hunk_focus = None;
        self.register_ai_inspector_tab(AiInspectorTab::Changes);
        self.notice = Some(format!("AI 修改了 {file_count} 个文件，可在“变更”中审阅"));
    }

    pub(super) fn active_change_reviews(&self) -> Vec<(usize, &ChangeReview)> {
        let Some(root) = self.workspace.as_ref().map(|workspace| workspace.root()) else {
            return Vec::new();
        };
        self.change_reviews
            .iter()
            .enumerate()
            .filter(|(_, review)| {
                review.workspace_root == root && review.conversation_id == self.active_conversation
            })
            .collect()
    }

    pub(super) fn take_agent_change_reviews_for(
        &mut self,
        conversation_id: &str,
    ) -> Vec<(usize, ChangeReview)> {
        let previous = std::mem::take(&mut self.change_reviews);
        let mut removed = Vec::new();
        for (index, review) in previous.into_iter().enumerate() {
            if review.conversation_id.as_deref() == Some(conversation_id) {
                removed.push((index, review));
            } else {
                self.change_reviews.push_back(review);
            }
        }
        self.prune_change_review_focus();
        removed
    }

    pub(super) fn restore_agent_change_reviews(&mut self, reviews: Vec<(usize, ChangeReview)>) {
        let mut first_restored = None;
        for (index, review) in reviews {
            if self
                .change_reviews
                .iter()
                .any(|existing| existing.id == review.id)
            {
                continue;
            }
            if first_restored.is_none() {
                first_restored = Some((
                    review.id.clone(),
                    review
                        .files
                        .first()
                        .map(|file| file.relative_path.clone())
                        .unwrap_or_default(),
                ));
            }
            let index = index.min(self.change_reviews.len());
            self.change_reviews.insert(index, review);
        }
        self.change_reviews.truncate(MAX_AGENT_CHANGE_REVIEWS);
        if self.selected_review_id.is_none()
            && let Some((id, file)) = first_restored
        {
            self.selected_review_id = Some(id);
            self.selected_review_file = Some(file);
        }
    }

    pub(super) fn discard_agent_change_reviews_for(&mut self, conversation_id: &str) {
        let _ = self.take_agent_change_reviews_for(conversation_id);
    }

    fn prune_change_review_focus(&mut self) {
        if self.selected_review_id.as_deref().is_some_and(|selected| {
            !self
                .change_reviews
                .iter()
                .any(|review| review.id == selected)
        }) {
            self.selected_review_id = None;
            self.selected_review_file = None;
        }
        if self.change_file_focus.as_ref().is_some_and(|focus| {
            !self
                .change_reviews
                .iter()
                .any(|review| review.id == focus.review_id)
        }) {
            self.change_file_focus = None;
        }
        if self.change_hunk_focus.as_ref().is_some_and(|focus| {
            !self
                .change_reviews
                .iter()
                .any(|review| review.id == focus.review_id)
        }) {
            self.change_hunk_focus = None;
        }
    }

    pub(super) fn selected_change_review(&self) -> Option<&ChangeReview> {
        self.selected_review_id
            .as_deref()
            .and_then(|id| self.change_reviews.iter().find(|review| review.id == id))
            .or_else(|| {
                self.change_reviews.iter().find(|review| {
                    self.workspace
                        .as_ref()
                        .is_some_and(|workspace| review.workspace_root == workspace.root())
                        && review.conversation_id == self.active_conversation
                })
            })
    }

    pub(super) fn select_change_review_file(
        &mut self,
        review_id: String,
        relative_path: PathBuf,
        tx: &mut Tx,
    ) {
        self.selected_review_id = Some(review_id.clone());
        self.selected_review_file = Some(relative_path.clone());
        self.show_ai_inspector_tab(AiInspectorTab::Changes);
        self.change_hunk_focus = None;
        let file_index = self.selected_change_review().and_then(|review| {
            review
                .files
                .iter()
                .position(|file| file.relative_path == relative_path)
        });
        if let Some(file_index) = file_index {
            let sequence = CHANGE_FILE_FOCUS_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            self.change_file_focus = Some(ChangeFileFocus {
                review_id: review_id.clone(),
                file_index,
                sequence,
            });
            tx.scroll_into_view_in(
                "ai-change-file-scroll",
                change_file_focus_key(&review_id, file_index, sequence),
            );
            tx.animated();
        }
    }

    pub(super) fn open_change_review_file_in_editor(
        &mut self,
        review_id: String,
        relative_path: PathBuf,
        tx: &mut Tx,
    ) {
        self.selected_review_id = Some(review_id);
        self.selected_review_file = Some(relative_path.clone());
        if !self.open_relative_path(relative_path, None) {
            self.register_ai_inspector_tab(AiInspectorTab::Changes);
            return;
        }
        self.show_ai_inspector_tab(AiInspectorTab::Editor);
        self.focus_editor(tx);
    }

    fn selected_change_review_target(&self) -> Option<(String, usize)> {
        let review = self.selected_change_review()?;
        if review.files.is_empty() {
            return None;
        }
        let file_index = self
            .selected_review_file
            .as_ref()
            .and_then(|selected| {
                review
                    .files
                    .iter()
                    .position(|file| &file.relative_path == selected)
            })
            .unwrap_or(0);
        Some((review.id.clone(), file_index))
    }

    pub(super) fn selected_change_review_hunk_target(&self) -> Option<(String, usize, usize)> {
        let (review_id, file_index) = self.selected_change_review_target()?;
        let file = self.change_review_file(&review_id, file_index)?;
        if !file.can_review_hunks() {
            return None;
        }
        let hunk_index = self
            .selected_change_review_hunk_index(&review_id, file_index, file.diff.hunks.len())
            .unwrap_or(0);
        Some((review_id, file_index, hunk_index))
    }

    pub(super) fn accept_current_change_review_file(&mut self, tx: &mut Tx) {
        let Some((review_id, file_index)) = self.selected_change_review_target() else {
            self.notice = Some("当前没有可审阅的 AI 文件变更".to_owned());
            return;
        };
        let Some(file) = self.change_review_file(&review_id, file_index) else {
            self.notice = Some("当前审阅文件已不可用".to_owned());
            return;
        };
        if !file_has_pending(&file) {
            self.notice = Some("当前文件没有待审阅的修改".to_owned());
            return;
        }
        self.accept_change_review_file(&review_id, file_index);
        self.reveal_change_review_after_action(tx);
    }

    pub(super) fn rollback_current_change_review_file(&mut self, tx: &mut Tx) {
        let Some((review_id, file_index)) = self.selected_change_review_target() else {
            self.notice = Some("当前没有可审阅的 AI 文件变更".to_owned());
            return;
        };
        let Some(file) = self.change_review_file(&review_id, file_index) else {
            self.notice = Some("当前审阅文件已不可用".to_owned());
            return;
        };
        if !file_can_rollback(&file) {
            self.notice = Some("当前文件已全部回滚".to_owned());
            return;
        }
        self.reject_change_review_file(&review_id, file_index);
        self.reveal_change_review_after_action(tx);
    }

    fn reveal_change_review_after_action(&mut self, tx: &mut Tx) {
        let notice = self.notice.clone();
        self.open_ai_inspector(AiInspectorTab::Changes, tx);
        self.notice = notice;
    }

    pub(super) fn select_change_review(&mut self, review_id: String, tx: &mut Tx) {
        self.selected_review_id = Some(review_id);
        self.change_hunk_focus = None;
        if let Some(review) = self.selected_change_review()
            && let Some(first) = review.files.first()
        {
            let review_id = review.id.clone();
            let relative_path = first.relative_path.clone();
            self.select_change_review_file(review_id, relative_path, tx);
            return;
        }
        self.show_ai_inspector_tab(AiInspectorTab::Changes);
    }

    fn change_review_file(&self, review_id: &str, file_index: usize) -> Option<ReviewedFile> {
        self.change_reviews
            .iter()
            .find(|review| review.id == review_id)
            .and_then(|review| review.files.get(file_index))
            .cloned()
    }

    pub(super) fn set_change_review_hunk_decision(
        &mut self,
        review_id: &str,
        file_index: usize,
        hunk_index: usize,
        decision: HunkDecision,
    ) {
        if decision == HunkDecision::Pending {
            return;
        }
        let Some(file) = self.change_review_file(review_id, file_index) else {
            return;
        };
        if !file.can_review_hunks()
            || hunk_index >= file.hunk_decisions.len()
            || file.hunk_decisions[hunk_index] == decision
        {
            return;
        }
        let mut desired = file.hunk_decisions.clone();
        desired[hunk_index] = decision;
        let Ok(plan) = mutation_plan_for_decisions(file_index, &file, desired) else {
            self.notice = Some("无法计算该块修改，请使用文件级操作".to_owned());
            return;
        };
        let verb = match decision {
            HunkDecision::Accepted => "已接受",
            HunkDecision::Rejected => "已回滚",
            HunkDecision::Pending => return,
        };
        let notice = format!(
            "{verb} {} 的第 {} 处修改",
            file.relative_path.display(),
            hunk_index + 1
        );
        self.apply_review_mutations(review_id, vec![plan], notice);
    }

    pub(super) fn accept_change_review_file(&mut self, review_id: &str, file_index: usize) {
        let Some(file) = self.change_review_file(review_id, file_index) else {
            return;
        };
        if file.decision == ReviewDecision::Accepted {
            return;
        }
        let plan = if file.can_review_hunks() {
            let decisions = vec![HunkDecision::Accepted; file.hunk_decisions.len()];
            match mutation_plan_for_decisions(file_index, &file, decisions) {
                Ok(plan) => plan,
                Err(()) => {
                    self.notice = Some("无法计算文件修改，请重新运行 AI 任务".to_owned());
                    return;
                }
            }
        } else {
            if file.decision != ReviewDecision::Pending {
                return;
            }
            mutation_plan_for_legacy(
                file_index,
                &file,
                ReviewDecision::Accepted,
                file.after.clone(),
            )
        };
        let notice = format!("已接受 {}", file.relative_path.display());
        self.apply_review_mutations(review_id, vec![plan], notice);
    }

    pub(super) fn accept_all_change_review_files(&mut self, review_id: &str) {
        let Some(review) = self
            .change_reviews
            .iter()
            .find(|review| review.id == review_id)
        else {
            return;
        };
        let files = review.files.clone();
        let mut plans = Vec::new();
        let mut count = 0usize;
        for (index, file) in files.iter().enumerate() {
            if file.can_review_hunks() {
                if !file.hunk_decisions.contains(&HunkDecision::Pending) {
                    continue;
                }
                let mut desired = file.hunk_decisions.clone();
                for decision in &mut desired {
                    if *decision == HunkDecision::Pending {
                        *decision = HunkDecision::Accepted;
                    }
                }
                if let Ok(plan) = mutation_plan_for_decisions(index, file, desired) {
                    plans.push(plan);
                    count += 1;
                }
            } else if file.decision == ReviewDecision::Pending {
                plans.push(mutation_plan_for_legacy(
                    index,
                    file,
                    ReviewDecision::Accepted,
                    file.after.clone(),
                ));
                count += 1;
            }
        }
        if count == 0 {
            self.notice = Some("没有待审阅的修改".to_owned());
            return;
        }
        self.apply_review_mutations(
            review_id,
            plans,
            format!("已接受 {count} 个文件的待审阅修改"),
        );
    }

    pub(super) fn reject_change_review_file(&mut self, review_id: &str, file_index: usize) {
        self.restore_change_review_file(review_id, file_index);
    }

    pub(super) fn rollback_change_review_file(&mut self, review_id: &str, file_index: usize) {
        self.restore_change_review_file(review_id, file_index);
    }

    fn restore_change_review_file(&mut self, review_id: &str, file_index: usize) {
        let Some(file) = self.change_review_file(review_id, file_index) else {
            return;
        };
        if file.decision == ReviewDecision::Rejected {
            return;
        }
        let plan = if file.can_review_hunks() {
            let decisions = vec![HunkDecision::Rejected; file.hunk_decisions.len()];
            match mutation_plan_for_decisions(file_index, &file, decisions) {
                Ok(plan) => plan,
                Err(()) => {
                    self.notice = Some("无法计算文件回滚内容，请重新运行 AI 任务".to_owned());
                    return;
                }
            }
        } else {
            mutation_plan_for_legacy(
                file_index,
                &file,
                ReviewDecision::Rejected,
                file.before.clone(),
            )
        };
        let notice = format!("已回滚 {}", file.relative_path.display());
        self.apply_review_mutations(review_id, vec![plan], notice);
    }

    pub(super) fn reject_all_change_review_files(&mut self, review_id: &str) {
        let Some(review) = self
            .change_reviews
            .iter()
            .find(|review| review.id == review_id)
        else {
            return;
        };
        let files = review.files.clone();
        let mut plans = Vec::new();
        let mut count = 0usize;
        for (index, file) in files.iter().enumerate() {
            if file.can_review_hunks() {
                if !file.hunk_decisions.contains(&HunkDecision::Pending) {
                    continue;
                }
                let mut desired = file.hunk_decisions.clone();
                for decision in &mut desired {
                    if *decision == HunkDecision::Pending {
                        *decision = HunkDecision::Rejected;
                    }
                }
                if let Ok(plan) = mutation_plan_for_decisions(index, file, desired) {
                    plans.push(plan);
                    count += 1;
                }
            } else if file.decision == ReviewDecision::Pending {
                plans.push(mutation_plan_for_legacy(
                    index,
                    file,
                    ReviewDecision::Rejected,
                    file.before.clone(),
                ));
                count += 1;
            }
        }
        if count == 0 {
            self.notice = Some("没有待审阅的修改".to_owned());
            return;
        }
        self.apply_review_mutations(
            review_id,
            plans,
            format!("已回滚 {count} 个文件的待审阅修改"),
        );
    }

    fn apply_review_mutations(
        &mut self,
        review_id: &str,
        plans: Vec<ReviewMutationPlan>,
        success_notice: String,
    ) -> bool {
        if plans.is_empty() {
            return false;
        }
        let Some(workspace) = self.workspace.as_ref() else {
            self.notice = Some("请先打开工作区".to_owned());
            return false;
        };
        let Some(review) = self
            .change_reviews
            .iter()
            .find(|review| review.id == review_id)
        else {
            return false;
        };
        if review.workspace_root != workspace.root() {
            self.notice = Some("该变更属于另一个工作区，无法在当前项目中应用".to_owned());
            return false;
        }
        for plan in &plans {
            match current_workspace_file(workspace, &plan.relative_path) {
                Ok(current) if current == plan.expected_current => {}
                Ok(_) => {
                    self.notice = Some(format!(
                        "{} 在审阅后已被修改，未覆盖现有内容",
                        plan.relative_path.display()
                    ));
                    return false;
                }
                Err(error) => {
                    self.notice = Some(format!(
                        "无法确认 {} 的当前内容：{error}",
                        plan.relative_path.display()
                    ));
                    return false;
                }
            }
        }
        let mut written: Vec<usize> = Vec::new();
        for (plan_index, plan) in plans.iter().enumerate() {
            if !plan.changes_disk() {
                continue;
            }
            if let Err(error) =
                restore_review_file(workspace, &plan.relative_path, plan.target.as_deref())
            {
                let mut rollback_failed = Vec::new();
                for &completed_index in written.iter().rev() {
                    let completed = &plans[completed_index];
                    if restore_review_file(
                        workspace,
                        &completed.relative_path,
                        completed.expected_current.as_deref(),
                    )
                    .is_err()
                    {
                        rollback_failed.push(completed_index);
                    }
                }
                let rollback_complete = rollback_failed.is_empty();
                if !rollback_complete {
                    self.apply_mutation_states(review_id, &plans, &rollback_failed);
                }
                self.refresh_workspace();
                self.notice = Some(if rollback_complete {
                    format!(
                        "回滚 {} 失败，未应用任何修改：{error}",
                        plan.relative_path.display()
                    )
                } else {
                    format!(
                        "回滚 {} 失败，且部分文件未能恢复：{error}",
                        plan.relative_path.display()
                    )
                });
                return false;
            }
            written.push(plan_index);
        }
        let applied = (0..plans.len()).collect::<Vec<_>>();
        self.apply_mutation_states(review_id, &plans, &applied);
        self.refresh_workspace();
        self.notice = Some(success_notice);
        true
    }

    fn apply_mutation_states(
        &mut self,
        review_id: &str,
        plans: &[ReviewMutationPlan],
        indices: &[usize],
    ) {
        let Some(review) = self
            .change_reviews
            .iter_mut()
            .find(|review| review.id == review_id)
        else {
            return;
        };
        for &plan_index in indices {
            let Some(plan) = plans.get(plan_index) else {
                continue;
            };
            let Some(file) = review.files.get_mut(plan.index) else {
                continue;
            };
            if let Some(decisions) = &plan.next_hunk_decisions {
                file.hunk_decisions = decisions.clone();
                file.sync_decision();
            }
            if let Some(decision) = plan.next_decision {
                file.decision = decision;
            }
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn install_debug_change_review_fixture(&mut self) {
        let Some(path) = std::env::var_os("DEVECO_RUNE_DEBUG_CHANGE_REVIEW") else {
            return;
        };
        let Ok(encoded) = fs::read_to_string(&path) else {
            return;
        };
        let Ok(fixture) = serde_json::from_str::<DebugReviewFixture>(&encoded) else {
            return;
        };
        let Some(workspace) = self.workspace.as_ref() else {
            return;
        };
        let files = fixture
            .files
            .into_iter()
            .map(|entry| {
                let relative_path = PathBuf::from(entry.path);
                let diff = diff_text(
                    entry.before.as_deref().unwrap_or_default(),
                    entry.after.as_deref().unwrap_or_default(),
                );
                ReviewedFile::new(relative_path, entry.before, entry.after, diff)
            })
            .collect::<Vec<_>>();
        if files.is_empty() {
            return;
        }
        let sequence = REVIEW_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let id = format!("debug-change-{sequence}");
        self.selected_review_file = files.first().map(|file| file.relative_path.clone());
        self.selected_review_id = Some(id.clone());
        self.change_reviews.push_front(ChangeReview {
            id,
            conversation_id: self.active_conversation.clone(),
            workspace_root: workspace.root().to_path_buf(),
            files,
            complete: fixture.complete.unwrap_or(true),
            anchor_item_count: self.agent_items.len(),
        });
        self.workspace_mode = WorkspaceMode::Ai;
        self.show_ai_inspector_tab(AiInspectorTab::Changes);
    }
}

#[cfg(debug_assertions)]
#[derive(serde::Deserialize)]
struct DebugReviewFixture {
    #[serde(default)]
    complete: Option<bool>,
    files: Vec<DebugReviewFixtureFile>,
}

#[cfg(debug_assertions)]
#[derive(serde::Deserialize)]
struct DebugReviewFixtureFile {
    path: String,
    #[serde(default)]
    before: Option<String>,
    #[serde(default)]
    after: Option<String>,
}

fn current_workspace_file(
    workspace: &Workspace,
    relative: &Path,
) -> Result<Option<String>, String> {
    let absolute = workspace.root().join(relative);
    match fs::symlink_metadata(&absolute) {
        Ok(metadata) if metadata.is_file() => workspace
            .read_text(relative)
            .map(Some)
            .map_err(|error| error.to_string()),
        Ok(_) => Err("目标不是普通文本文件".to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ChangeHunkFocus, ChangeReview, HunkDecision, ReviewDecision, ReviewedFile,
        adjacent_review_file_index, adjacent_review_hunk_index, composed_hunk_range, diff_text,
        file_can_rollback, file_has_pending, focused_review_hunk_index,
        mutation_plan_for_decisions, ordered_change_reviews, review_content_for,
    };
    use std::path::PathBuf;

    fn review_at(id: &str, anchor_item_count: usize) -> ChangeReview {
        ChangeReview {
            id: id.to_owned(),
            conversation_id: Some("conv-1".to_owned()),
            workspace_root: PathBuf::from("/tmp/workspace"),
            files: Vec::new(),
            complete: true,
            anchor_item_count,
        }
    }

    #[test]
    fn change_reviews_keep_their_turn_anchor_as_later_messages_arrive() {
        let first_turn = review_at("first", 4);
        let second_turn = review_at("second", 9);
        let active = vec![(0, &second_turn), (1, &first_turn)];

        let ordered = ordered_change_reviews(active, 12);
        assert_eq!(
            ordered
                .iter()
                .map(|(position, review)| (*position, review.id.as_str()))
                .collect::<Vec<_>>(),
            vec![(4, "first"), (9, "second")]
        );

        let clamped = ordered_change_reviews(vec![(0, &second_turn), (1, &first_turn)], 5);
        assert_eq!(
            clamped
                .iter()
                .map(|(position, review)| (*position, review.id.as_str()))
                .collect::<Vec<_>>(),
            vec![(4, "first"), (5, "second")]
        );

        let reverted = ordered_change_reviews(vec![(0, &second_turn), (1, &first_turn)], 2);
        assert_eq!(
            reverted
                .iter()
                .map(|(position, review)| (*position, review.id.as_str()))
                .collect::<Vec<_>>(),
            vec![(2, "first"), (2, "second")]
        );
    }

    #[test]
    fn adjacent_review_file_index_wraps_in_both_directions() {
        assert_eq!(adjacent_review_file_index(None, 3, true), Some(0));
        assert_eq!(adjacent_review_file_index(Some(0), 3, false), Some(2));
        assert_eq!(adjacent_review_file_index(Some(2), 3, true), Some(0));
        assert_eq!(adjacent_review_file_index(Some(9), 3, false), Some(1));
    }

    #[test]
    fn adjacent_review_file_index_handles_empty_and_single_lists() {
        assert_eq!(adjacent_review_file_index(None, 0, true), None);
        assert_eq!(adjacent_review_file_index(Some(4), 1, true), Some(0));
        assert_eq!(adjacent_review_file_index(None, 1, false), Some(0));
    }

    #[test]
    fn adjacent_review_hunk_index_wraps_and_handles_empty_lists() {
        assert_eq!(adjacent_review_hunk_index(None, 0, true), None);
        assert_eq!(adjacent_review_hunk_index(None, 3, true), Some(0));
        assert_eq!(adjacent_review_hunk_index(None, 3, false), Some(2));
        assert_eq!(adjacent_review_hunk_index(Some(0), 3, false), Some(2));
        assert_eq!(adjacent_review_hunk_index(Some(2), 3, true), Some(0));
        assert_eq!(adjacent_review_hunk_index(Some(1), 1, true), Some(0));
    }

    #[test]
    fn focused_review_hunk_index_rejects_other_files_and_out_of_range() {
        let focus = ChangeHunkFocus {
            review_id: "change-1".to_owned(),
            file_index: 1,
            hunk_index: 2,
        };
        assert_eq!(
            focused_review_hunk_index(Some(&focus), "change-1", 1, 3),
            Some(2)
        );
        assert_eq!(
            focused_review_hunk_index(Some(&focus), "change-2", 1, 3),
            None
        );
        assert_eq!(
            focused_review_hunk_index(Some(&focus), "change-1", 0, 3),
            None
        );
        assert_eq!(
            focused_review_hunk_index(Some(&focus), "change-1", 1, 2),
            None
        );
        assert_eq!(focused_review_hunk_index(None, "change-1", 1, 0), None);
    }

    #[test]
    fn composed_hunk_range_tracks_mixed_decisions_in_expected_content() {
        let before = (1..=20).map(|n| format!("line {n}\n")).collect::<String>();
        let after = (1..=20)
            .map(|n| {
                if n == 2 || n == 18 {
                    format!("changed {n}\n")
                } else {
                    format!("line {n}\n")
                }
            })
            .collect::<String>();
        let diff = diff_text(&before, &after);
        assert_eq!(diff.hunks.len(), 2);

        let decisions = [HunkDecision::Rejected, HunkDecision::Accepted];
        let expected_mixed = (1..=20)
            .map(|n| {
                if n == 18 {
                    "changed 18\n".to_owned()
                } else {
                    format!("line {n}\n")
                }
            })
            .collect::<String>();
        for (index, hunk) in diff.hunks.iter().enumerate() {
            let (start, end) = composed_hunk_range(&before, &after, &diff, &decisions, index)
                .expect("valid hunk range");
            assert!(expected_mixed.is_char_boundary(start));
            assert!(expected_mixed.is_char_boundary(end));
            let expected_slice = if decisions[index] == HunkDecision::Rejected {
                &before[hunk.old_byte_start..hunk.old_byte_end]
            } else {
                &after[hunk.new_byte_start..hunk.new_byte_end]
            };
            assert_eq!(&expected_mixed[start..end], expected_slice);
        }
        assert_ne!(
            composed_hunk_range(&before, &after, &diff, &decisions, 1),
            None
        );
        assert_eq!(
            composed_hunk_range(
                &before,
                &after,
                &diff,
                &[HunkDecision::Accepted, HunkDecision::Accepted],
                2,
            ),
            None
        );
        assert_eq!(
            composed_hunk_range(&before, &after, &diff, &[HunkDecision::Accepted], 0,),
            None
        );
    }

    #[test]
    fn review_content_maps_fully_rejected_new_and_deleted_files_to_none() {
        let added_diff = diff_text("", "a\nb\n");
        assert_eq!(
            review_content_for(
                &None,
                &Some("a\nb\n".to_owned()),
                &added_diff,
                &[HunkDecision::Rejected]
            ),
            Ok(None)
        );
        assert_eq!(
            review_content_for(
                &None,
                &Some("a\nb\n".to_owned()),
                &added_diff,
                &[HunkDecision::Pending]
            ),
            Ok(Some("a\nb\n".to_owned()))
        );

        let deleted_diff = diff_text("a\nb\n", "");
        assert_eq!(
            review_content_for(
                &Some("a\nb\n".to_owned()),
                &None,
                &deleted_diff,
                &[HunkDecision::Accepted]
            ),
            Ok(None)
        );
        assert_eq!(
            review_content_for(
                &Some("a\nb\n".to_owned()),
                &None,
                &deleted_diff,
                &[HunkDecision::Rejected]
            ),
            Ok(Some("a\nb\n".to_owned()))
        );
    }

    #[test]
    fn reviewed_file_tracks_partial_hunk_decisions_and_plans_mixed_writes() {
        let before = (1..=20).map(|n| format!("line {n}\n")).collect::<String>();
        let after = (1..=20)
            .map(|n| {
                if n == 2 || n == 18 {
                    format!("changed {n}\n")
                } else {
                    format!("line {n}\n")
                }
            })
            .collect::<String>();
        let diff = diff_text(&before, &after);
        assert_eq!(diff.hunks.len(), 2);
        let mut file = ReviewedFile::new(
            PathBuf::from("src/demo.ts"),
            Some(before.clone()),
            Some(after.clone()),
            diff,
        );
        assert_eq!(file.decision, ReviewDecision::Pending);
        assert_eq!(file.expected_content(), Ok(Some(after.clone())));

        file.hunk_decisions[0] = HunkDecision::Accepted;
        file.sync_decision();
        assert_eq!(file.decision, ReviewDecision::Partial);
        assert_eq!(file.expected_content(), Ok(Some(after.clone())));

        file.hunk_decisions[1] = HunkDecision::Rejected;
        file.sync_decision();
        assert_eq!(file.decision, ReviewDecision::Partial);
        let expected_mixed = (1..=20)
            .map(|n| {
                if n == 2 {
                    "changed 2\n".to_owned()
                } else {
                    format!("line {n}\n")
                }
            })
            .collect::<String>();
        assert_eq!(file.expected_content(), Ok(Some(expected_mixed.clone())));

        let plan = mutation_plan_for_decisions(
            0,
            &file,
            vec![HunkDecision::Accepted, HunkDecision::Accepted],
        )
        .expect("valid partial decisions");
        assert_eq!(plan.expected_current, Some(expected_mixed));
        assert_eq!(plan.target, Some(after.clone()));
        assert!(plan.changes_disk());

        file.hunk_decisions = vec![HunkDecision::Accepted, HunkDecision::Accepted];
        file.sync_decision();
        assert_eq!(file.decision, ReviewDecision::Accepted);
        file.hunk_decisions = vec![HunkDecision::Rejected, HunkDecision::Rejected];
        file.sync_decision();
        assert_eq!(file.decision, ReviewDecision::Rejected);
        assert_eq!(file.expected_content(), Ok(Some(before)));
    }

    #[test]
    fn review_file_eligibility_tracks_pending_and_rollbackable_hunks() {
        let before = "a\n";
        let after = "b\n";
        let file = ReviewedFile::new(
            PathBuf::from("src/demo.ts"),
            Some(before.to_owned()),
            Some(after.to_owned()),
            diff_text(before, after),
        );
        assert!(file_has_pending(&file));
        assert!(file_can_rollback(&file));

        let mut accepted = file.clone();
        accepted.hunk_decisions[0] = HunkDecision::Accepted;
        accepted.sync_decision();
        assert!(!file_has_pending(&accepted));
        assert!(file_can_rollback(&accepted));

        let mut rejected = file;
        rejected.hunk_decisions[0] = HunkDecision::Rejected;
        rejected.sync_decision();
        assert!(!file_has_pending(&rejected));
        assert!(!file_can_rollback(&rejected));
    }
}
