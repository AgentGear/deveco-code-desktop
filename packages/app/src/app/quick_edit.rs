use std::ops::Range;
use std::path::PathBuf;

use deveco_agent::{AgentPrompt, AgentUpdate, fresh_message_id};
use deveco_core::{DiffLineKind, ReviewDiff, diff_text, replace_selection};
use rune::{Color, El, TextEdit, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, TextInput};
use rune_theme_opencode::icons as ic;

use super::ai_code_blocks::{parse_fenced_code_blocks, prepare_ai_code_block};
use super::{
    App, WorkspaceMode, blue_soft, focus_active_editor, green, red, text_hi, text_low, text_mid,
    theme, ui,
};

const MAX_TARGET_BYTES: usize = 24 * 1024;
const MAX_PROMPT_BYTES: usize = 64 * 1024;
const MAX_REPLACEMENT_BYTES: usize = 64 * 1024;
const MAX_CONTEXT_BYTES: usize = 1_600;
const MAX_CONTEXT_LINES: usize = 12;
const COLLAPSED_DIFF_LINES: usize = 4;
const EXPANDED_DIFF_LINES: usize = 12;
const MAX_EXPANDED_DIFF_LINES: usize = 240;
const DIFF_LINE_HEIGHT: f32 = 16.5;
const DIFF_BOTTOM_PADDING: f32 = 5.0;
const COLLAPSED_DIFF_HEIGHT: f32 = 72.0;
const READY_HEADER_HEIGHT: f32 = 44.0;
const PROMPT_HEIGHT: f32 = 44.0;
const WAITING_HEIGHT: f32 = 44.0;
const ERROR_HEIGHT: f32 = 20.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct QuickEditTarget {
    document_id: String,
    relative_path: PathBuf,
    language: &'static str,
    range: Range<usize>,
    original: String,
    start_line: usize,
    end_line: usize,
    context_before: String,
    context_after: String,
}

impl QuickEditTarget {
    fn label(&self) -> String {
        let location = if self.start_line == self.end_line {
            format!("{}", self.start_line)
        } else {
            format!("{}–{}", self.start_line, self.end_line)
        };
        let file = self.relative_path.file_name().map_or_else(
            || self.relative_path.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        format!("{file}:{location}")
    }
}

#[derive(Clone, Debug)]
pub(super) struct QuickEditResponse {
    request_id: String,
    session_id: Option<String>,
    active_part: Option<String>,
    text: String,
}

#[derive(Clone, Debug)]
pub(super) struct QuickEditProposal {
    candidate: String,
    preview: ReviewDiff,
    expanded: bool,
}

#[derive(Clone, Debug)]
pub(super) enum QuickEditPhase {
    Prompt,
    Waiting(QuickEditResponse),
    Ready(QuickEditProposal),
}

#[derive(Clone, Debug)]
pub(super) struct QuickEditState {
    prompt: TextEdit,
    target: QuickEditTarget,
    pub(super) phase: QuickEditPhase,
    error: Option<String>,
}

enum QuickEditObservation {
    Ignored,
    Handled,
    Completed {
        session_id: String,
        response: String,
    },
    Failed {
        session_id: Option<String>,
        message: String,
    },
}

pub(super) fn bar_height(s: &App, index: usize) -> Option<f32> {
    let state = s.quick_edit.as_ref()?;
    let document = s.documents.get(index)?;
    if state.target.document_id != document.id {
        return None;
    }
    let base = match &state.phase {
        QuickEditPhase::Prompt => PROMPT_HEIGHT,
        QuickEditPhase::Waiting(_) => WAITING_HEIGHT,
        QuickEditPhase::Ready(proposal) => {
            if quick_edit_preview_line_count(&proposal.preview) == 0 {
                PROMPT_HEIGHT
            } else {
                READY_HEADER_HEIGHT + quick_edit_diff_height(&proposal.preview, proposal.expanded)
            }
        }
    };
    Some(
        base + if state.error.is_some() {
            ERROR_HEIGHT
        } else {
            0.0
        },
    )
}

pub(super) fn bar(s: &App, k: &Kit, index: usize) -> Option<El> {
    let state = s.quick_edit.as_ref()?;
    let document = s.documents.get(index)?;
    if state.target.document_id != document.id {
        return None;
    }
    let mut body = row()
        .key("quick-edit-header")
        .w_full()
        .h(40.0)
        .px(9.0)
        .gap(7.0)
        .center_y()
        .child(icon(&ic::OUTLINE_BRAIN, 14.0).color(blue_soft()))
        .child(text("AI 快速修改").font(ui(10.0, 610.0)).color(text_hi()))
        .child(
            row()
                .h(22.0)
                .px(6.0)
                .center()
                .radius(4.0)
                .fill(Color::WHITE.alpha(0.055))
                .child(
                    text(state.target.label())
                        .font(theme::mono(8.8, 480.0))
                        .color(text_mid()),
                ),
        );
    match &state.phase {
        QuickEditPhase::Prompt => {
            body = body.child(
                row().grow(1.0).min_w(0.0).child(
                    TextInput::new(&state.prompt)
                        .label("描述要如何修改当前选区或当前行")
                        .placeholder("例如：提取校验函数并保留原有错误提示…")
                        .width(None)
                        .on_edit(|s: &mut App| {
                            &mut s
                                .quick_edit
                                .as_mut()
                                .expect("quick edit must remain open")
                                .prompt
                        })
                        .on_submit(|s: &mut App, tx: &mut Tx| s.submit_quick_edit(tx))
                        .build(k)
                        .key("quick-edit-input"),
                ),
            );
            body = body
                .child(
                    Button::new("取消")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, tx: &mut Tx| s.cancel_quick_edit(tx))
                        .build(k),
                )
                .child(
                    Button::new("生成修改")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .disabled(state.prompt.text.trim().is_empty())
                        .on_press(|s: &mut App, tx: &mut Tx| s.submit_quick_edit(tx))
                        .build(k)
                        .key("quick-edit-submit"),
                );
        }
        QuickEditPhase::Waiting(response) => {
            body = body
                .child(
                    text(if response.session_id.is_some() {
                        "正在请求模型改写…"
                    } else {
                        "正在创建临时会话…"
                    })
                    .font(ui(9.8, 470.0))
                    .color(text_mid())
                    .grow(1.0)
                    .truncate(),
                )
                .child(
                    Button::new("取消")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, tx: &mut Tx| s.cancel_quick_edit(tx))
                        .build(k)
                        .key("quick-edit-cancel"),
                );
        }
        QuickEditPhase::Ready(proposal) => {
            let summary = format!("+{}  -{}", proposal.preview.added, proposal.preview.removed);
            let diff_lines = quick_edit_preview_line_count(&proposal.preview);
            body = body.child(
                text(summary)
                    .font(theme::mono(9.2, 560.0))
                    .color(if diff_lines == 0 { text_low() } else { green() })
                    .grow(1.0),
            );
            if diff_lines > COLLAPSED_DIFF_LINES {
                body = body.child(
                    Button::new(if proposal.expanded {
                        "收起差异".to_owned()
                    } else {
                        format!("展开差异（{diff_lines} 行）")
                    })
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut App, _tx: &mut Tx| s.toggle_quick_edit_diff())
                    .build(k)
                    .key("quick-edit-toggle-diff"),
                );
            }
            body = body
                .child(
                    Button::new("修改描述")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, tx: &mut Tx| s.edit_quick_edit_prompt(tx))
                        .build(k),
                )
                .child(
                    Button::new("拒绝")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, tx: &mut Tx| s.reject_quick_edit(tx))
                        .build(k)
                        .key("quick-edit-reject"),
                )
                .child(
                    Button::new("接受")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .disabled(diff_lines == 0)
                        .on_press(|s: &mut App, tx: &mut Tx| s.accept_quick_edit(tx))
                        .build(k)
                        .key("quick-edit-accept"),
                );
        }
    }
    let mut surface = col()
        .key("quick-edit-bar")
        .w_full()
        .fill(theme::raised())
        .border(0.5, theme::border());
    surface = surface.child(body);
    if let Some(error) = &state.error {
        surface = surface.child(
            row()
                .key("quick-edit-error")
                .w_full()
                .h(ERROR_HEIGHT)
                .px(10.0)
                .center_y()
                .fill(red().alpha(0.10))
                .child(
                    text(error.clone())
                        .font(ui(9.2, 470.0))
                        .color(red())
                        .truncate(),
                ),
        );
    }
    if let QuickEditPhase::Ready(proposal) = &state.phase
        && quick_edit_preview_line_count(&proposal.preview) > 0
    {
        surface = surface.child(quick_edit_diff(&proposal.preview, proposal.expanded));
    }
    Some(surface)
}

fn quick_edit_preview_line_count(preview: &ReviewDiff) -> usize {
    preview
        .lines
        .iter()
        .filter(|line| line.kind != DiffLineKind::Hunk)
        .count()
}

fn quick_edit_diff_height(preview: &ReviewDiff, expanded: bool) -> f32 {
    let total = quick_edit_preview_line_count(preview);
    if total == 0 {
        return 0.0;
    }
    if !expanded {
        return COLLAPSED_DIFF_HEIGHT;
    }
    let visible = total.min(EXPANDED_DIFF_LINES);
    (visible as f32 * DIFF_LINE_HEIGHT + DIFF_BOTTOM_PADDING).max(COLLAPSED_DIFF_HEIGHT)
}

fn toggle_quick_edit_proposal(proposal: &mut QuickEditProposal) {
    if quick_edit_preview_line_count(&proposal.preview) > COLLAPSED_DIFF_LINES {
        proposal.expanded = !proposal.expanded;
    }
}

fn quick_edit_diff(preview: &ReviewDiff, expanded: bool) -> El {
    let lines = preview
        .lines
        .iter()
        .filter(|line| line.kind != DiffLineKind::Hunk)
        .collect::<Vec<_>>();
    let total = lines.len();
    let limit = if expanded {
        MAX_EXPANDED_DIFF_LINES
    } else {
        COLLAPSED_DIFF_LINES
    };
    let height = quick_edit_diff_height(preview, expanded);
    let mut diff = col()
        .key("quick-edit-diff")
        .w_full()
        .h(height)
        .px(10.0)
        .pb(DIFF_BOTTOM_PADDING)
        .gap(0.5)
        .clip_rounded(0.0);
    if expanded && total > EXPANDED_DIFF_LINES {
        diff = diff.scroll(rune::ScrollSpec {
            stick_bottom: false,
        });
    }
    for (index, line_item) in lines.into_iter().enumerate() {
        if index >= limit {
            break;
        }
        let (color, background) = match line_item.kind {
            DiffLineKind::Added => (green(), green().alpha(0.11)),
            DiffLineKind::Removed => (red(), red().alpha(0.11)),
            DiffLineKind::Context | DiffLineKind::Hunk => (text_mid(), Color::TRANSPARENT),
        };
        diff = diff.child(
            row()
                .key(format!("quick-edit-diff-line-{index}"))
                .w_full()
                .h(DIFF_LINE_HEIGHT)
                .px(5.0)
                .center_y()
                .radius(2.0)
                .fill(background)
                .child(
                    text(line_item.text.clone())
                        .font(theme::mono(9.0, 450.0))
                        .color(color)
                        .truncate(),
                ),
        );
    }
    if expanded && total > MAX_EXPANDED_DIFF_LINES {
        diff = diff.child(
            row()
                .key("quick-edit-diff-truncated")
                .w_full()
                .h(DIFF_LINE_HEIGHT)
                .px(5.0)
                .center_y()
                .child(
                    text(format!(
                        "仅显示前 {MAX_EXPANDED_DIFF_LINES} 行，共 {total} 行差异"
                    ))
                    .font(ui(8.6, 470.0))
                    .color(text_low()),
                ),
        );
    }
    diff
}

impl App {
    pub(super) fn open_quick_edit(&mut self, tx: &mut Tx) {
        if self.workspace_mode != WorkspaceMode::Editor {
            self.enter_editor_mode(tx);
        }
        let Some(index) = self.active_tab else {
            self.notice = Some("请先打开一个文件，再使用 AI 快速修改".to_owned());
            return;
        };
        let Some(document) = self.documents.get(index) else {
            return;
        };
        if let Some(state) = self.quick_edit.as_ref() {
            if state.target.document_id == document.id {
                if matches!(state.phase, QuickEditPhase::Ready(_)) {
                    self.notice = Some("请先接受或拒绝当前的 AI 修改预览".to_owned());
                } else {
                    tx.focus("quick-edit-input", true);
                }
                return;
            }
            if matches!(state.phase, QuickEditPhase::Ready(_)) {
                self.notice = Some("请先处理当前文件中的 AI 修改预览".to_owned());
                return;
            }
        }
        if document.edit.has_extra_carets() {
            self.notice = Some("AI 快速修改目前仅支持单光标或单个选区".to_owned());
            return;
        }
        let text = &document.edit.text;
        let range = quick_edit_target_range(text, document.edit.anchor, document.edit.focus);
        let original = text[range.clone()].to_owned();
        if original.len() > MAX_TARGET_BYTES {
            self.notice = Some(format!(
                "待修改内容为 {} KB，超过 {} KB 上限；请缩小选区",
                original.len().div_ceil(1024),
                MAX_TARGET_BYTES / 1024
            ));
            return;
        }
        let (start_line, end_line) = quick_edit_line_span(text, &range);
        let context_before = clipped_context_before(text, range.start);
        let context_after = clipped_context_after(text, range.end);
        let target = QuickEditTarget {
            document_id: document.id.clone(),
            relative_path: document.relative_path.clone(),
            language: document.language.label(),
            range,
            original,
            start_line,
            end_line,
            context_before,
            context_after,
        };
        self.release_quick_edit_session();
        self.cancel_completion_ui();
        self.cancel_hover_ui();
        self.find.open = false;
        self.quick_edit = Some(QuickEditState {
            prompt: TextEdit::new(""),
            target,
            phase: QuickEditPhase::Prompt,
            error: None,
        });
        self.notice = Some("输入修改要求后按 Enter 发送；Esc 可取消".to_owned());
        tx.focus("quick-edit-input", true);
        tx.animated();
    }

    pub(super) fn submit_quick_edit(&mut self, _tx: &mut Tx) {
        let Some(state) = self.quick_edit.as_mut() else {
            return;
        };
        if !matches!(state.phase, QuickEditPhase::Prompt) {
            return;
        }
        let request = match build_quick_edit_prompt(&state.target, &state.prompt.text) {
            Ok(prompt) => prompt,
            Err(message) => {
                state.error = Some(message);
                return;
            }
        };
        let request_id = format!("quick-{}", fresh_message_id());
        state.error = None;
        state.phase = QuickEditPhase::Waiting(QuickEditResponse {
            request_id: request_id.clone(),
            session_id: None,
            active_part: None,
            text: String::new(),
        });
        self.agent
            .start_quick_edit(request_id, AgentPrompt::new(request));
        self.notice = Some("AI 正在生成编辑器内修改…".to_owned());
    }

    pub(super) fn cancel_quick_edit(&mut self, tx: &mut Tx) {
        let had_waiting = self
            .quick_edit
            .as_ref()
            .is_some_and(|state| matches!(state.phase, QuickEditPhase::Waiting(_)));
        self.release_quick_edit_session();
        let was_open = self.quick_edit.take().is_some();
        if was_open {
            self.notice = Some(if had_waiting {
                "已取消 AI 快速修改".to_owned()
            } else {
                "已关闭 AI 快速修改".to_owned()
            });
            tx.animated();
        }
        focus_active_editor(self, tx);
    }

    pub(super) fn reject_quick_edit(&mut self, tx: &mut Tx) {
        let was_ready = self
            .quick_edit
            .as_ref()
            .is_some_and(|state| matches!(state.phase, QuickEditPhase::Ready(_)));
        self.release_quick_edit_session();
        self.quick_edit = None;
        if was_ready {
            self.notice = Some("已拒绝 AI 修改，文件保持不变".to_owned());
        }
        focus_active_editor(self, tx);
        tx.animated();
    }

    pub(super) fn edit_quick_edit_prompt(&mut self, tx: &mut Tx) {
        let Some(state) = self.quick_edit.as_mut() else {
            return;
        };
        if !matches!(state.phase, QuickEditPhase::Ready(_)) {
            return;
        }
        state.phase = QuickEditPhase::Prompt;
        state.error = None;
        tx.focus("quick-edit-input", true);
    }

    pub(super) fn toggle_quick_edit_diff(&mut self) {
        let Some(state) = self.quick_edit.as_mut() else {
            return;
        };
        if let QuickEditPhase::Ready(proposal) = &mut state.phase {
            toggle_quick_edit_proposal(proposal);
        }
    }

    pub(super) fn accept_quick_edit(&mut self, tx: &mut Tx) {
        let Some(state) = self.quick_edit.as_ref() else {
            return;
        };
        let QuickEditPhase::Ready(proposal) = &state.phase else {
            return;
        };
        let target = state.target.clone();
        let candidate = proposal.candidate.clone();
        let Some(index) = self
            .documents
            .iter()
            .position(|document| document.id == target.document_id)
        else {
            self.fail_quick_edit("目标文件已关闭，无法应用修改");
            return;
        };
        let Some(document) = self.documents.get(index) else {
            return;
        };
        if document.edit.text.get(target.range.clone()) != Some(target.original.as_str()) {
            self.fail_quick_edit("待修改内容已经变化，请重新生成以避免覆盖新内容");
            return;
        }
        let prepared = match prepare_quick_edit_replacement(
            &document.edit.text,
            &target,
            &candidate,
            self.editor_settings.auto_indent,
            self.editor_settings.tab_width,
        ) {
            Ok(prepared) => prepared,
            Err(message) => {
                self.fail_quick_edit(message);
                return;
            }
        };
        let operation = replace_selection(
            &document.edit.text,
            target.range.start,
            target.range.end,
            &prepared,
        );
        if !operation.changed {
            self.notice = Some("AI 修改与原内容相同，没有可应用的更改".to_owned());
            return;
        }
        if self.apply_editor_operation(index, operation) {
            self.cancel_completion_ui();
            self.cancel_hover_ui();
            self.quick_edit = None;
            self.notice = Some("已应用 AI 修改，⌘Z 可撤销".to_owned());
            focus_active_editor(self, tx);
            tx.animated();
        }
    }

    pub(super) fn route_quick_edit_update(&mut self, update: &AgentUpdate) -> bool {
        if matches!(update, AgentUpdate::Stopped)
            && self
                .quick_edit
                .as_ref()
                .is_some_and(|state| matches!(state.phase, QuickEditPhase::Waiting(_)))
        {
            self.fail_quick_edit("deveco-code 服务已停止");
            return false;
        }
        let Some(state) = self.quick_edit.as_mut() else {
            return false;
        };
        match observe_quick_edit_update(state, update) {
            QuickEditObservation::Ignored => false,
            QuickEditObservation::Handled => true,
            QuickEditObservation::Completed {
                session_id,
                response,
            } => {
                self.agent.finish_quick_edit(session_id);
                self.finish_quick_edit_response(response);
                true
            }
            QuickEditObservation::Failed {
                session_id,
                message,
            } => {
                if let Some(session_id) = session_id {
                    self.agent.finish_quick_edit(session_id);
                }
                self.fail_quick_edit(message);
                true
            }
        }
    }

    pub(super) fn release_quick_edit_session(&self) {
        if let Some(QuickEditPhase::Waiting(response)) =
            self.quick_edit.as_ref().map(|state| &state.phase)
            && let Some(session_id) = &response.session_id
        {
            self.agent.finish_quick_edit(session_id.clone());
        }
    }

    pub(super) fn discard_quick_edit_for_document(&mut self, document_id: &str) {
        if self
            .quick_edit
            .as_ref()
            .is_some_and(|state| state.target.document_id == document_id)
        {
            self.release_quick_edit_session();
            self.quick_edit = None;
        }
    }

    fn fail_quick_edit(&mut self, message: impl Into<String>) {
        let message = message.into();
        if let Some(state) = self.quick_edit.as_mut() {
            state.phase = QuickEditPhase::Prompt;
            state.error = Some(message.clone());
        }
        self.notice = Some(message);
    }

    fn finish_quick_edit_response(&mut self, response: String) {
        let Some(state) = self.quick_edit.as_ref() else {
            return;
        };
        let target = state.target.clone();
        let Some(index) = self
            .documents
            .iter()
            .position(|document| document.id == target.document_id)
        else {
            self.fail_quick_edit("目标文件已关闭，无法预览修改");
            return;
        };
        let Some(document) = self.documents.get(index) else {
            return;
        };
        if document.edit.text.get(target.range.clone()) != Some(target.original.as_str()) {
            self.fail_quick_edit("待修改内容已经变化，请重新生成");
            return;
        }
        let candidate = match parse_quick_edit_response(&response) {
            Ok(candidate) => candidate,
            Err(message) => {
                self.fail_quick_edit(message);
                return;
            }
        };
        let prepared = match prepare_quick_edit_replacement(
            &document.edit.text,
            &target,
            &candidate,
            self.editor_settings.auto_indent,
            self.editor_settings.tab_width,
        ) {
            Ok(prepared) => prepared,
            Err(message) => {
                self.fail_quick_edit(message);
                return;
            }
        };
        let preview = diff_text(&target.original, &prepared);
        let empty = preview.lines.is_empty();
        if let Some(state) = self.quick_edit.as_mut() {
            state.error = None;
            state.phase = QuickEditPhase::Ready(QuickEditProposal {
                candidate,
                preview,
                expanded: false,
            });
        }
        self.notice = Some(if empty {
            "AI 返回的内容与原文本相同，没有产生修改".to_owned()
        } else {
            "AI 修改已生成，请查看差异并选择接受或拒绝".to_owned()
        });
    }
}

fn observe_quick_edit_update(
    state: &mut QuickEditState,
    update: &AgentUpdate,
) -> QuickEditObservation {
    match update {
        AgentUpdate::QuickEditStarted {
            request_id,
            session_id,
        } => {
            let QuickEditPhase::Waiting(response) = &mut state.phase else {
                return QuickEditObservation::Ignored;
            };
            if response.request_id != *request_id {
                return QuickEditObservation::Ignored;
            }
            response.session_id = Some(session_id.clone());
            QuickEditObservation::Handled
        }
        AgentUpdate::QuickEditAccepted { request_id } => {
            let QuickEditPhase::Waiting(response) = &state.phase else {
                return QuickEditObservation::Ignored;
            };
            if response.request_id == *request_id {
                QuickEditObservation::Handled
            } else {
                QuickEditObservation::Ignored
            }
        }
        AgentUpdate::QuickEditFailed {
            request_id,
            message,
        } => {
            let QuickEditPhase::Waiting(response) = &state.phase else {
                return QuickEditObservation::Ignored;
            };
            if response.request_id != *request_id {
                return QuickEditObservation::Ignored;
            }
            state.phase = QuickEditPhase::Prompt;
            state.error = Some(message.clone());
            QuickEditObservation::Handled
        }
        AgentUpdate::TextDelta {
            session_id,
            part_id,
            delta,
        } => {
            let QuickEditPhase::Waiting(response) = &mut state.phase else {
                return QuickEditObservation::Ignored;
            };
            if response.session_id.as_deref() != Some(session_id.as_str()) {
                return QuickEditObservation::Ignored;
            }
            if response
                .active_part
                .as_deref()
                .is_none_or(|active| active == part_id)
            {
                response.active_part = Some(part_id.clone());
                response.text.push_str(delta);
            }
            QuickEditObservation::Handled
        }
        AgentUpdate::TextPart {
            session_id,
            part_id,
            text,
        } => {
            let QuickEditPhase::Waiting(response) = &mut state.phase else {
                return QuickEditObservation::Ignored;
            };
            if response.session_id.as_deref() != Some(session_id.as_str()) {
                return QuickEditObservation::Ignored;
            }
            if response
                .active_part
                .as_deref()
                .is_none_or(|active| active == part_id)
            {
                response.active_part = Some(part_id.clone());
                response.text = text.clone();
            }
            QuickEditObservation::Handled
        }
        AgentUpdate::SessionIdle { session_id } => {
            let QuickEditPhase::Waiting(response) = &state.phase else {
                return QuickEditObservation::Ignored;
            };
            if response.session_id.as_deref() != Some(session_id.as_str()) {
                return QuickEditObservation::Ignored;
            }
            QuickEditObservation::Completed {
                session_id: session_id.clone(),
                response: response.text.clone(),
            }
        }
        AgentUpdate::SessionError {
            session_id,
            message,
            ..
        } => {
            let QuickEditPhase::Waiting(response) = &state.phase else {
                return QuickEditObservation::Ignored;
            };
            if session_id.as_deref() != response.session_id.as_deref() {
                return QuickEditObservation::Ignored;
            }
            QuickEditObservation::Failed {
                session_id: response.session_id.clone(),
                message: message.clone(),
            }
        }
        AgentUpdate::PermissionAsked { session_id, .. }
        | AgentUpdate::QuestionAsked { session_id, .. } => {
            let QuickEditPhase::Waiting(response) = &state.phase else {
                return QuickEditObservation::Ignored;
            };
            if response.session_id.as_deref() != Some(session_id.as_str()) {
                return QuickEditObservation::Ignored;
            }
            QuickEditObservation::Failed {
                session_id: response.session_id.clone(),
                message: "AI 请求了额外权限或输入，已取消本次快速修改".to_owned(),
            }
        }
        AgentUpdate::SessionBusy { session_id } => {
            let QuickEditPhase::Waiting(response) = &state.phase else {
                return QuickEditObservation::Ignored;
            };
            if response.session_id.as_deref() == Some(session_id.as_str()) {
                QuickEditObservation::Handled
            } else {
                QuickEditObservation::Ignored
            }
        }
        _ => QuickEditObservation::Ignored,
    }
}

fn quick_edit_target_range(text: &str, anchor: usize, focus: usize) -> Range<usize> {
    let anchor = floor_boundary(text, anchor);
    let focus = floor_boundary(text, focus);
    let start = anchor.min(focus);
    let end = anchor.max(focus);
    if start != end {
        return start..end;
    }
    let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
    let raw_end = text[start..]
        .find('\n')
        .map_or(text.len(), |index| start + index);
    let line_end = if raw_end > line_start && text.as_bytes()[raw_end - 1] == b'\r' {
        raw_end - 1
    } else {
        raw_end
    };
    line_start..line_end.max(line_start)
}

fn quick_edit_line_span(text: &str, range: &Range<usize>) -> (usize, usize) {
    let start = floor_boundary(text, range.start);
    let previous = text
        .get(start..floor_boundary(text, range.end))
        .and_then(|selected| {
            selected
                .char_indices()
                .next_back()
                .map(|(offset, _)| start + offset)
        })
        .unwrap_or(start);
    (line_number_at(text, start), line_number_at(text, previous))
}

fn line_number_at(text: &str, offset: usize) -> usize {
    let offset = floor_boundary(text, offset);
    text[..offset].bytes().filter(|byte| *byte == b'\n').count() + 1
}

fn floor_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn clipped_context_before(text: &str, start: usize) -> String {
    let start = floor_boundary(text, start);
    let mut from = floor_boundary(text, start.saturating_sub(MAX_CONTEXT_BYTES));
    if from > 0
        && let Some(newline) = text[from..start].find('\n')
    {
        from += newline + 1;
    }
    let slice = &text[from..start];
    let lines = slice.lines().collect::<Vec<_>>();
    let keep = lines.len().saturating_sub(MAX_CONTEXT_LINES);
    let byte_start = lines[..keep]
        .iter()
        .map(|line| line.len() + 1)
        .sum::<usize>();
    slice.get(byte_start..).unwrap_or(slice).to_owned()
}

fn clipped_context_after(text: &str, end: usize) -> String {
    let end = floor_boundary(text, end);
    let mut to = floor_boundary(text, end.saturating_add(MAX_CONTEXT_BYTES).min(text.len()));
    if to < text.len()
        && let Some(newline) = text[end..to].rfind('\n')
    {
        to = end + newline;
    }
    let slice = &text[end..to];
    let lines = slice.lines().collect::<Vec<_>>();
    let keep = lines.len().min(MAX_CONTEXT_LINES);
    let byte_end = lines[..keep]
        .iter()
        .enumerate()
        .map(|(index, line)| line.len() + usize::from(index + 1 < keep))
        .sum::<usize>();
    slice.get(..byte_end).unwrap_or(slice).to_owned()
}

fn build_quick_edit_prompt(target: &QuickEditTarget, instruction: &str) -> Result<String, String> {
    let instruction = instruction.trim();
    if instruction.is_empty() {
        return Err("请输入要如何修改当前选区或当前行".to_owned());
    }
    let prompt = format!(
        "你正在执行 IDE 编辑器内的定向改写。只替换 <target> 中的内容，不要重复或修改 <before> 和 <after>。\n\
请只返回一个围栏代码块，代码块内仅包含替换后的完整目标文本；不要添加解释、标题或多个候选。\n\
路径：{}\n语言：{}\n目标行：{}–{}\n\n\
用户要求：\n{instruction}\n\n\
<before>\n{}\n</before>\n\
<target>\n{}\n</target>\n\
<after>\n{}\n</after>",
        target.relative_path.display(),
        target.language,
        target.start_line,
        target.end_line,
        target.context_before,
        target.original,
        target.context_after,
    );
    if prompt.len() > MAX_PROMPT_BYTES {
        return Err(format!(
            "请求上下文为 {} KB，超过 {} KB 上限；请缩小选区或缩短要求",
            prompt.len().div_ceil(1024),
            MAX_PROMPT_BYTES / 1024
        ));
    }
    Ok(prompt)
}

fn parse_quick_edit_response(response: &str) -> Result<String, String> {
    if response.trim().is_empty() {
        return Err("AI 返回了空响应，请重试".to_owned());
    }
    let blocks = parse_fenced_code_blocks(response);
    let contains_fence = response.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("```") || line.starts_with("~~~")
    });
    if blocks.is_empty() && contains_fence {
        return Err("AI 返回的代码围栏不完整或为空，请重试".to_owned());
    }
    let candidate = blocks
        .into_iter()
        .next()
        .map(|block| block.code)
        .unwrap_or_else(|| {
            response
                .trim_matches(|character| matches!(character, '\r' | '\n'))
                .to_owned()
        });
    if candidate.trim().is_empty() {
        return Err("AI 返回的代码块为空，请重试".to_owned());
    }
    if candidate.len() > MAX_REPLACEMENT_BYTES {
        return Err(format!(
            "AI 返回了 {} KB 内容，超过 {} KB 应用上限",
            candidate.len().div_ceil(1024),
            MAX_REPLACEMENT_BYTES / 1024
        ));
    }
    Ok(candidate)
}

fn prepare_quick_edit_replacement(
    document: &str,
    target: &QuickEditTarget,
    candidate: &str,
    auto_indent: bool,
    tab_width: usize,
) -> Result<String, String> {
    if document.get(target.range.clone()) != Some(target.original.as_str()) {
        return Err("待修改内容已经变化，请重新生成以避免覆盖新内容".to_owned());
    }
    let eol = if document.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut prepared = prepare_ai_code_block(
        document,
        target.range.start,
        candidate,
        auto_indent,
        tab_width,
    );
    if !target.original.ends_with('\n')
        && let Some(stripped) = prepared
            .strip_suffix(eol)
            .or_else(|| prepared.strip_suffix('\n'))
    {
        prepared = stripped.to_owned();
    }
    Ok(prepared)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(text: &str, range: Range<usize>) -> QuickEditTarget {
        let (start_line, end_line) = quick_edit_line_span(text, &range);
        QuickEditTarget {
            document_id: "doc".to_owned(),
            relative_path: PathBuf::from("src/demo.ts"),
            language: "TypeScript",
            original: text[range.clone()].to_owned(),
            start_line,
            end_line,
            context_before: String::new(),
            context_after: String::new(),
            range,
        }
    }

    #[test]
    fn target_range_uses_selection_or_the_current_line_without_line_ending() {
        let text = "first\r\nsecond line\r\nthird";
        assert_eq!(quick_edit_target_range(text, 2, 2), 0..5);
        assert_eq!(quick_edit_target_range(text, 14, 14), 7..18);
        assert_eq!(quick_edit_target_range(text, 10, 4), 4..10);
        assert_eq!(quick_edit_line_span(text, &(7..18)), (2, 2));
        assert_eq!(quick_edit_line_span(text, &(0..20)), (1, 2));
    }

    #[test]
    fn prompt_contains_target_context_and_output_contract() {
        let text = "const value = 1;\nreturn value;\n";
        let range = text.find("return value").unwrap()..text.rfind(';').unwrap();
        let prompt = build_quick_edit_prompt(&target(text, range), "  改成 2  ").unwrap();
        assert!(prompt.contains("src/demo.ts"));
        assert!(prompt.contains("TypeScript"));
        assert!(prompt.contains("目标行：2–2"));
        assert!(prompt.contains("用户要求：\n改成 2"));
        assert!(prompt.contains("<target>\nreturn value\n</target>"));
        assert!(prompt.contains("只返回一个围栏代码块"));
    }

    #[test]
    fn response_parser_prefers_the_fenced_replacement_and_rejects_empty_output() {
        let parsed =
            parse_quick_edit_response("说明\n```typescript\nconst answer = 42;\n```\n更多说明")
                .unwrap();
        assert_eq!(parsed, "const answer = 42;\n");
        assert_eq!(
            parse_quick_edit_response("const answer = 42;").unwrap(),
            "const answer = 42;"
        );
        assert!(parse_quick_edit_response("").is_err());
        assert!(parse_quick_edit_response("```ts\n\n```").is_err());
    }

    #[test]
    fn replacement_preview_preserves_document_line_endings() {
        let document = "function demo() {\r\n    return 1;\r\n}\r\n";
        let range = 19..27;
        let target = target(document, range);
        let prepared =
            prepare_quick_edit_replacement(document, &target, "```ts\nreturn 2;\n```", true, 4)
                .unwrap();
        assert!(prepared.contains("\r\n"));
        assert!(!prepared.contains("\n\n"));
        assert!(!prepared.ends_with("\r\n"));
        let preview = diff_text(&target.original, &prepared);
        assert!(
            preview
                .lines
                .iter()
                .any(|line| line.kind == DiffLineKind::Added)
        );
        assert!(
            preview
                .lines
                .iter()
                .any(|line| line.kind == DiffLineKind::Removed)
        );
    }

    #[test]
    fn replacement_ignores_a_fence_trailing_newline_when_the_target_has_none() {
        let document = "export function greet(name: string): string {\n    return name;\n}\n";
        let range = 0..document.find('\n').unwrap();
        let target = target(document, range);
        let candidate =
            parse_quick_edit_response("```ts\nexport function greet(name: string): string {\n```")
                .unwrap();
        let prepared =
            prepare_quick_edit_replacement(document, &target, &candidate, true, 4).unwrap();
        assert_eq!(prepared, target.original);
        assert!(diff_text(&target.original, &prepared).lines.is_empty());

        let candidate = parse_quick_edit_response(
            "```ts\nexport function greet(name: string): string {\n\n```",
        )
        .unwrap();
        let changed =
            prepare_quick_edit_replacement(document, &target, &candidate, true, 4).unwrap();
        assert_eq!(changed, "export function greet(name: string): string {\n");
    }

    #[test]
    fn response_events_are_isolated_to_the_quick_edit_session() {
        let text = "return value;";
        let mut state = QuickEditState {
            prompt: TextEdit::new("return 2"),
            target: target(text, 0..text.len()),
            phase: QuickEditPhase::Waiting(QuickEditResponse {
                request_id: "quick-1".to_owned(),
                session_id: None,
                active_part: None,
                text: String::new(),
            }),
            error: None,
        };
        assert!(matches!(
            observe_quick_edit_update(
                &mut state,
                &AgentUpdate::QuickEditStarted {
                    request_id: "quick-1".to_owned(),
                    session_id: "ses_quick".to_owned(),
                }
            ),
            QuickEditObservation::Handled
        ));
        assert!(matches!(
            observe_quick_edit_update(
                &mut state,
                &AgentUpdate::TextDelta {
                    session_id: "ses_chat".to_owned(),
                    part_id: "part_chat".to_owned(),
                    delta: "wrong".to_owned(),
                }
            ),
            QuickEditObservation::Ignored
        ));
        observe_quick_edit_update(
            &mut state,
            &AgentUpdate::TextDelta {
                session_id: "ses_quick".to_owned(),
                part_id: "part_1".to_owned(),
                delta: "return ".to_owned(),
            },
        );
        observe_quick_edit_update(
            &mut state,
            &AgentUpdate::TextPart {
                session_id: "ses_quick".to_owned(),
                part_id: "part_1".to_owned(),
                text: "return 2;\n".to_owned(),
            },
        );
        let observation = observe_quick_edit_update(
            &mut state,
            &AgentUpdate::SessionIdle {
                session_id: "ses_quick".to_owned(),
            },
        );
        assert!(matches!(
            observation,
            QuickEditObservation::Completed { session_id, response }
                if session_id == "ses_quick" && response == "return 2;\n"
        ));
    }

    #[test]
    fn request_failure_returns_to_the_prompt_with_a_retryable_error() {
        let text = "return value;";
        let mut state = QuickEditState {
            prompt: TextEdit::new("return 2"),
            target: target(text, 0..text.len()),
            phase: QuickEditPhase::Waiting(QuickEditResponse {
                request_id: "quick-1".to_owned(),
                session_id: None,
                active_part: None,
                text: String::new(),
            }),
            error: None,
        };
        let observation = observe_quick_edit_update(
            &mut state,
            &AgentUpdate::QuickEditFailed {
                request_id: "quick-1".to_owned(),
                message: "network unavailable".to_owned(),
            },
        );
        assert!(matches!(observation, QuickEditObservation::Handled));
        assert!(matches!(state.phase, QuickEditPhase::Prompt));
        assert_eq!(state.error.as_deref(), Some("network unavailable"));
        assert_eq!(state.prompt.text, "return 2");
    }

    #[test]
    fn diff_preview_height_expands_for_multi_line_changes_and_ignores_hunk_headers() {
        let before = (0..10)
            .map(|index| format!("const value_{index} = {index};\n"))
            .collect::<String>();
        let after = (0..10)
            .map(|index| format!("const value_{index} = {};\n", index + 100))
            .collect::<String>();
        let preview = diff_text(&before, &after);
        let total = quick_edit_preview_line_count(&preview);
        assert!(total > COLLAPSED_DIFF_LINES);
        assert!(total < preview.lines.len());
        assert_eq!(
            quick_edit_diff_height(&preview, false),
            COLLAPSED_DIFF_HEIGHT
        );
        let expanded = quick_edit_diff_height(&preview, true);
        assert!(expanded > COLLAPSED_DIFF_HEIGHT);
        assert!(
            expanded <= EXPANDED_DIFF_LINES as f32 * DIFF_LINE_HEIGHT + DIFF_BOTTOM_PADDING + 0.01
        );
    }

    #[test]
    fn diff_preview_height_stays_collapsed_for_small_or_very_large_changes() {
        let small = diff_text("return 1;", "return 2;");
        assert!(quick_edit_preview_line_count(&small) <= COLLAPSED_DIFF_LINES);
        assert_eq!(quick_edit_diff_height(&small, false), COLLAPSED_DIFF_HEIGHT);
        assert_eq!(quick_edit_diff_height(&small, true), COLLAPSED_DIFF_HEIGHT);

        let huge = ReviewDiff {
            lines: (0..300)
                .map(|index| deveco_core::ReviewDiffLine {
                    kind: DiffLineKind::Added,
                    text: format!("+ line {index}"),
                })
                .collect(),
            hunks: Vec::new(),
            added: 300,
            removed: 0,
            truncated: false,
        };
        assert_eq!(quick_edit_preview_line_count(&huge), 300);
        assert_eq!(
            quick_edit_diff_height(&huge, true),
            EXPANDED_DIFF_LINES as f32 * DIFF_LINE_HEIGHT + DIFF_BOTTOM_PADDING
        );
    }

    #[test]
    fn diff_preview_expands_only_when_more_lines_are_hidden() {
        let before = (0..8)
            .map(|index| format!("const value_{index} = {index};\n"))
            .collect::<String>();
        let after = (0..8)
            .map(|index| format!("const value_{index} = {};\n", index + 50))
            .collect::<String>();
        let large = diff_text(&before, &after);
        assert!(quick_edit_preview_line_count(&large) > COLLAPSED_DIFF_LINES);
        let mut proposal = QuickEditProposal {
            candidate: after,
            preview: large,
            expanded: false,
        };
        toggle_quick_edit_proposal(&mut proposal);
        assert!(proposal.expanded);
        toggle_quick_edit_proposal(&mut proposal);
        assert!(!proposal.expanded);

        let mut small = QuickEditProposal {
            candidate: "return 2;".to_owned(),
            preview: diff_text("return 1;", "return 2;"),
            expanded: false,
        };
        toggle_quick_edit_proposal(&mut small);
        assert!(!small.expanded);
    }
}
