use std::path::PathBuf;

use rune::{Color, Curve, Easing, El, Icon, Tx, col, el, icon, row, text};
use rune_theme_opencode::icons as ic;

use deveco_agent::AgentGoalStatus;

use crate::icons as own;

use super::agent_sessions::revert_boundary_index;
use super::ai_mode::active_revert_boundary;
use super::{
    AgentItem, AgentPhase, AiInspectorTab, App, amber, blue_soft, green, mono, text_low, text_mid,
    theme, ui,
};
#[cfg(debug_assertions)]
use super::{AgentTodo, AgentTodoStatus, WorkspaceMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AiFollowupKind {
    Continue,
    Explain,
    Elaborate,
    AddTests,
    CheckEdges,
    VerifyResult,
    RefinePlan,
    ReviewPlanRisks,
    GoalProgress,
    GoalVerify,
}

impl AiFollowupKind {
    pub(super) const ALL: [Self; 10] = [
        Self::Continue,
        Self::Explain,
        Self::Elaborate,
        Self::AddTests,
        Self::CheckEdges,
        Self::VerifyResult,
        Self::RefinePlan,
        Self::ReviewPlanRisks,
        Self::GoalProgress,
        Self::GoalVerify,
    ];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Explain => "explain",
            Self::Elaborate => "elaborate",
            Self::AddTests => "add-tests",
            Self::CheckEdges => "check-edges",
            Self::VerifyResult => "verify-result",
            Self::RefinePlan => "refine-plan",
            Self::ReviewPlanRisks => "review-plan-risks",
            Self::GoalProgress => "goal-progress",
            Self::GoalVerify => "goal-verify",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Continue => "继续下一步",
            Self::Explain => "解释改动",
            Self::Elaborate => "继续深入",
            Self::AddTests => "补全测试",
            Self::CheckEdges => "检查边界",
            Self::VerifyResult => "复核结果",
            Self::RefinePlan => "完善计划",
            Self::ReviewPlanRisks => "检查计划风险",
            Self::GoalProgress => "汇报进展",
            Self::GoalVerify => "核对验收",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Continue => "把“继续推进下一步并验证结果”填入输入框，不会自动发送",
            Self::Explain => "把“解释刚才的改动与关键取舍”填入输入框，不会自动发送",
            Self::Elaborate => "把“继续展开刚才的回答并补充细节”填入输入框，不会自动发送",
            Self::AddTests => "把“为刚才的改动补充关键测试”填入输入框，不会自动发送",
            Self::CheckEdges => "把“复查边界条件与潜在回归”填入输入框，不会自动发送",
            Self::VerifyResult => "把“复核命令输出和验证结果”填入输入框，不会自动发送",
            Self::RefinePlan => "把“继续完善当前计划并补全验证步骤”填入输入框，不会自动发送",
            Self::ReviewPlanRisks => "把“复查计划风险、依赖与边界条件”填入输入框，不会自动发送",
            Self::GoalProgress => "把“只读汇报目标进展与下一步建议”填入输入框，不会自动发送",
            Self::GoalVerify => "把“只读核对目标验收标准与缺口”填入输入框，不会自动发送",
        }
    }

    pub(super) fn prompt(self) -> &'static str {
        match self {
            Self::Continue => {
                "请基于当前会话继续推进下一步：先确认上一步的结果与剩余工作，再完成最关键且可验证的部分，最后汇总改动与验证结果。"
            }
            Self::Explain => {
                "请解释刚才的改动：说明修改了哪些文件、核心实现思路、关键取舍，以及为什么这样改。"
            }
            Self::Elaborate => {
                "请把刚才的回答继续展开：补充关键细节、相关代码位置、例子和可能的例外情况，只做只读分析，不要修改文件。"
            }
            Self::AddTests => {
                "请为刚才的改动补充关键自动化测试，覆盖正常路径、异常分支与回归点，并运行最相关的测试命令验证。"
            }
            Self::CheckEdges => {
                "请复查刚才改动的边界条件、错误处理、并发与潜在回归风险；发现问题时直接修复并补充验证。"
            }
            Self::VerifyResult => {
                "请复核刚才执行的命令和工具输出，确认结果是否完整、是否存在失败或遗漏，并给出下一步建议。"
            }
            Self::RefinePlan => {
                "请继续完善当前计划：检查目标、约束、实施步骤、依赖与验收标准，补齐遗漏并说明关键取舍；只做只读分析，不要修改文件。"
            }
            Self::ReviewPlanRisks => {
                "请复查当前计划的风险、边界条件、依赖与潜在回归，提出需要补充的验证步骤；只做只读分析，不要修改文件。"
            }
            Self::GoalProgress => {
                "请只读汇报当前目标的进展：列出已完成项、进行中的步骤、剩余工作、阻塞风险与下一步建议，不要修改文件。"
            }
            Self::GoalVerify => {
                "请只读核对当前目标是否满足验收标准：逐条对照目标列出证据、未完成项和补全建议，不要修改文件。"
            }
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Self::Continue => &ic::ARROW_RIGHT,
            Self::Explain => &ic::OUTLINE_QUOTE,
            Self::Elaborate => &ic::MAGNIFYING_GLASS,
            Self::AddTests => &ic::FLASK,
            Self::CheckEdges => &ic::REVIEW,
            Self::VerifyResult => &ic::CHECKLIST,
            Self::RefinePlan => &ic::CHECKLIST,
            Self::ReviewPlanRisks => &ic::REVIEW,
            Self::GoalProgress => &own::GOAL,
            Self::GoalVerify => &ic::CHECKLIST,
        }
    }

    fn color(self) -> Color {
        match self {
            Self::Continue => blue_soft(),
            Self::Explain => theme::brand_cyan(),
            Self::Elaborate => theme::brand_cyan(),
            Self::AddTests => green(),
            Self::CheckEdges => amber(),
            Self::VerifyResult => theme::brand_violet(),
            Self::RefinePlan => amber(),
            Self::ReviewPlanRisks => theme::brand_violet(),
            Self::GoalProgress => green(),
            Self::GoalVerify => theme::brand_cyan(),
        }
    }
}

fn is_write_tool(name: &str) -> bool {
    let normalized = name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    matches!(
        normalized.as_str(),
        "write"
            | "edit"
            | "applypatch"
            | "patch"
            | "multiedit"
            | "planwrite"
            | "createfile"
            | "writefile"
    )
}

fn is_command_tool(name: &str) -> bool {
    let normalized = name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    matches!(
        normalized.as_str(),
        "bash" | "shell" | "exec" | "command" | "run" | "terminal"
    )
}

fn turn_start(items: &[AgentItem], end: usize) -> usize {
    items[..end]
        .iter()
        .rposition(|item| matches!(item, AgentItem::User { .. }))
        .map_or(0, |index| index + 1)
}

fn tool_succeeded(status: &str) -> bool {
    status == "completed"
}

fn turn_capabilities(items: &[AgentItem], end: usize) -> (bool, bool) {
    let start = turn_start(items, end);
    let mut has_write = false;
    let mut has_command = false;
    for item in items.get(start..end).unwrap_or_default() {
        if let AgentItem::Tool {
            name,
            status,
            command,
            ..
        } = item
            && tool_succeeded(status)
        {
            has_write |= is_write_tool(name);
            has_command |= command.is_some() || is_command_tool(name);
        }
    }
    (has_write, has_command)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TurnReceipt {
    actions: usize,
    failures: usize,
    cancelled: usize,
    aborted: bool,
    commands: usize,
    subtasks: usize,
    duration_ms: Option<u64>,
}

fn turn_receipt(items: &[AgentItem], end: usize) -> TurnReceipt {
    let start = turn_start(items, end);
    let mut receipt = TurnReceipt::default();
    for item in items.get(start..end).unwrap_or_default() {
        let AgentItem::Tool {
            name,
            status,
            command,
            subtask,
            duration_ms,
            ..
        } = item
        else {
            continue;
        };
        receipt.actions += 1;
        let cancelled = status == "cancelled";
        receipt.cancelled += usize::from(cancelled);
        receipt.failures += usize::from(!tool_succeeded(status) && !cancelled);
        if !cancelled {
            receipt.commands += usize::from(command.is_some() || is_command_tool(name));
            receipt.subtasks += usize::from(subtask.is_some());
        }
        if let Some(duration) = duration_ms {
            receipt.duration_ms = Some(receipt.duration_ms.unwrap_or(0).saturating_add(*duration));
        }
    }
    receipt
}

fn format_turn_duration(duration_ms: u64) -> String {
    if duration_ms < 1_000 {
        format!("{duration_ms}ms")
    } else {
        format!("{:.1}s", duration_ms as f64 / 1_000.0)
    }
}

fn turn_receipt_detail(receipt: TurnReceipt, files: usize) -> String {
    let mut parts = Vec::new();
    if receipt.actions > 0 {
        parts.push(format!("{} 个动作", receipt.actions));
    }
    if receipt.cancelled > 0 {
        parts.push(format!("{} 个已中断", receipt.cancelled));
    }
    if receipt.subtasks > 0 {
        parts.push(format!("{} 个子任务", receipt.subtasks));
    }
    if files > 0 {
        parts.push(format!("更新 {files} 个文件"));
    }
    if receipt.commands > 0 {
        parts.push(format!("运行 {} 条命令", receipt.commands));
    }
    if let Some(duration_ms) = receipt.duration_ms {
        parts.push(format_turn_duration(duration_ms));
    }
    parts.join(" · ")
}

fn turn_receipt_status(receipt: TurnReceipt) -> (String, Color) {
    if receipt.cancelled > 0 || receipt.aborted {
        if receipt.failures == 0 {
            ("已中止".to_owned(), amber())
        } else {
            (
                format!("已中止 · {} 个动作未成功", receipt.failures),
                amber(),
            )
        }
    } else if receipt.failures == 0 {
        ("已完成".to_owned(), green())
    } else {
        (
            format!("已完成 · {} 个动作未成功", receipt.failures),
            amber(),
        )
    }
}

fn turn_receipt_row_detail(receipt: TurnReceipt, files: usize) -> String {
    let detail = turn_receipt_detail(receipt, files);
    if detail.is_empty() {
        return detail;
    }
    if receipt.failures > 0 || receipt.cancelled > 0 || receipt.aborted {
        format!("· {detail}")
    } else {
        detail
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TurnCollaborator {
    item_index: usize,
    name: String,
    description: Option<String>,
}

fn turn_collaborators(items: &[AgentItem], end: usize) -> Vec<TurnCollaborator> {
    let start = turn_start(items, end);
    let mut collaborators = Vec::new();
    for (offset, item) in items.get(start..end).unwrap_or_default().iter().enumerate() {
        let AgentItem::Tool {
            subtask: Some(subtask),
            ..
        } = item
        else {
            continue;
        };
        let name = subtask
            .agent
            .as_deref()
            .or(subtask.description.as_deref())
            .unwrap_or("子任务")
            .trim();
        if name.is_empty()
            || collaborators
                .iter()
                .any(|collaborator: &TurnCollaborator| collaborator.name.eq_ignore_ascii_case(name))
        {
            continue;
        }
        collaborators.push(TurnCollaborator {
            item_index: start + offset,
            name: name.to_owned(),
            description: subtask
                .description
                .as_deref()
                .map(str::trim)
                .filter(|description| !description.is_empty())
                .map(str::to_owned),
        });
        if collaborators.len() >= 4 {
            break;
        }
    }
    collaborators
}

fn truncate_for_artifact_scan(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn turn_write_scans(items: &[AgentItem], end: usize) -> Vec<String> {
    let start = turn_start(items, end);
    items
        .get(start..end)
        .unwrap_or_default()
        .iter()
        .rev()
        .filter_map(|item| {
            let AgentItem::Tool {
                name,
                status,
                title,
                detail,
                command,
                ..
            } = item
            else {
                return None;
            };
            if !tool_succeeded(status) || !is_write_tool(name) {
                return None;
            }
            let command = command.as_deref().unwrap_or("");
            let detail = detail
                .as_deref()
                .map(|detail| truncate_for_artifact_scan(detail, 1800))
                .unwrap_or("");
            Some(format!("{title} {command} {detail}"))
        })
        .collect()
}

fn turn_write_artifacts(s: &App, end: usize) -> Vec<PathBuf> {
    let Some(root) = s.workspace_root() else {
        return Vec::new();
    };
    let Some(snapshot) = s.workspace.as_ref().map(|workspace| workspace.snapshot()) else {
        return Vec::new();
    };
    let mut artifacts = Vec::new();
    for scan in turn_write_scans(&s.agent_items, end) {
        for path in super::ai_tools::workspace_file_references(&scan, root, &snapshot.entries, 3) {
            if !artifacts.contains(&path) {
                artifacts.push(path);
            }
            if artifacts.len() >= 3 {
                return artifacts;
            }
        }
    }
    artifacts
}

fn suggestions_from_capabilities(has_write: bool, has_command: bool) -> Vec<AiFollowupKind> {
    let mut suggestions = vec![AiFollowupKind::Continue, AiFollowupKind::Explain];
    if has_write {
        suggestions.push(AiFollowupKind::AddTests);
        suggestions.push(AiFollowupKind::CheckEdges);
    } else if has_command {
        suggestions.push(AiFollowupKind::VerifyResult);
    } else {
        suggestions.push(AiFollowupKind::CheckEdges);
    }
    suggestions
}

fn followup_tail_blocked(s: &App) -> bool {
    s.agent_phase == AgentPhase::Busy
        || !s.permissions.is_empty()
        || !s.questions.is_empty()
        || s.agent_revert_pending.is_some()
        || s.agent_compaction_pending.is_some()
        || s.agent_command_pending.is_some()
        || s.active_conversation
            .as_deref()
            .is_some_and(|conversation_id| !s.agent_prompt_queue.is_empty_for(conversation_id))
}

pub(super) fn latest_followup_index(s: &App) -> Option<usize> {
    if followup_tail_blocked(s) {
        return None;
    }
    let visible_count = revert_boundary_index(&s.agent_items, active_revert_boundary(s).as_deref());
    let index = visible_count.checked_sub(1)?;
    let AgentItem::Assistant {
        text,
        streaming: false,
    } = s.agent_items.get(index)?
    else {
        return None;
    };
    if text.trim().is_empty() {
        return None;
    }
    Some(index)
}

pub(super) fn suggestions_for(s: &App, assistant_index: usize) -> Vec<AiFollowupKind> {
    let (has_write, has_command) = turn_capabilities(&s.agent_items, assistant_index);
    let agent_mode = super::ai_mode::effective_agent_mode_name(s);
    if agent_mode.eq_ignore_ascii_case("goal")
        && s.agent_goal
            .as_ref()
            .is_some_and(|goal| goal.status == AgentGoalStatus::Complete)
    {
        return goal_complete_followups(has_write, has_command);
    }
    suggestions_for_mode(&agent_mode, has_write, has_command)
}

fn goal_complete_followups(has_write: bool, has_command: bool) -> Vec<AiFollowupKind> {
    let mut suggestions = vec![AiFollowupKind::GoalProgress, AiFollowupKind::GoalVerify];
    if has_write {
        suggestions.push(AiFollowupKind::AddTests);
    } else if has_command {
        suggestions.push(AiFollowupKind::VerifyResult);
    }
    suggestions
}

/// Follow-up quick actions for the current agent mode.
///
/// Ask and Plan are read-only modes, so they must not suggest actions that ask
/// for edits, tests or fixes; Ask offers explanation follow-ups instead, while
/// Plan offers plan refinement and risk review actions.
pub(super) fn suggestions_for_mode(
    agent_mode: &str,
    has_write: bool,
    has_command: bool,
) -> Vec<AiFollowupKind> {
    if agent_mode.eq_ignore_ascii_case("plan") {
        let mut suggestions = vec![
            AiFollowupKind::RefinePlan,
            AiFollowupKind::Elaborate,
            AiFollowupKind::ReviewPlanRisks,
        ];
        if has_command {
            suggestions.push(AiFollowupKind::VerifyResult);
        }
        return suggestions;
    }
    if agent_mode.eq_ignore_ascii_case("ask") {
        let mut suggestions = vec![AiFollowupKind::Elaborate];
        if has_command {
            suggestions.push(AiFollowupKind::VerifyResult);
        }
        return suggestions;
    }
    if agent_mode.eq_ignore_ascii_case("goal") {
        let mut suggestions = vec![
            AiFollowupKind::Continue,
            AiFollowupKind::GoalProgress,
            AiFollowupKind::GoalVerify,
        ];
        if has_write {
            suggestions.push(AiFollowupKind::AddTests);
        } else if has_command {
            suggestions.push(AiFollowupKind::VerifyResult);
        }
        return suggestions;
    }
    suggestions_from_capabilities(has_write, has_command)
}

fn can_adopt_followup_prompt(current: &str) -> bool {
    let current = current.trim();
    current.is_empty()
        || AiFollowupKind::ALL
            .iter()
            .any(|kind| kind.prompt() == current)
}

fn followup_chip(kind: AiFollowupKind) -> El {
    let accent = kind.color();
    row()
        .key(format!("ai-followup-{}", kind.key()))
        .h(28.0)
        .px(7.0)
        .gap(5.0)
        .center_y()
        .radius(6.0)
        .hover_fill(Color::WHITE.alpha(0.065))
        .press_fill(Color::WHITE.alpha(0.11))
        .press_scale(0.97)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(kind.label())
        .help(kind.help())
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.apply_ai_followup(kind, tx);
        })
        .child(icon(kind.icon(), 12.0).color(accent.alpha(0.86)))
        .child(text(kind.label()).font(ui(8.9, 520.0)).color(text_mid()))
}

fn compact_action_row(
    key: String,
    icon_def: &'static Icon,
    label: impl Into<String>,
    help: impl Into<String>,
    label_max_w: Option<f32>,
) -> El {
    let label_text = label.into();
    let mut label = text(label_text.clone())
        .font(ui(8.6, 520.0))
        .color(text_mid());
    if let Some(max_w) = label_max_w {
        label = label.max_w(max_w).truncate();
    }
    row()
        .key(key)
        .h(27.0)
        .px(7.0)
        .gap(5.0)
        .center_y()
        .radius(6.0)
        .hover_fill(Color::WHITE.alpha(0.07))
        .press_fill(Color::WHITE.alpha(0.11))
        .press_scale(0.97)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(label_text)
        .help(help)
        .child(icon(icon_def, 12.0).color(text_low()))
        .child(label)
}

fn open_artifact_chip(path: PathBuf, index: usize) -> El {
    let label = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| path.display().to_string());
    let help = format!("在检查器编辑器中打开 {}", path.display());
    let open_path = path.clone();
    compact_action_row(
        format!("ai-followup-artifact-{index}"),
        &ic::FILE_DOCUMENT,
        label.clone(),
        format!("打开产物 {label} · {help}"),
        Some(150.0),
    )
    .on_press(move |s: &mut App, tx: &mut Tx| {
        s.open_ai_file_in_inspector(open_path.clone(), tx);
    })
}

fn collaborator_chip(collaborator: TurnCollaborator) -> El {
    let initial = collaborator
        .name
        .chars()
        .next()
        .map(|character| character.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "A".to_owned());
    let name = collaborator.name.clone();
    let label = format!("查看 {name} 的子任务");
    let help = collaborator
        .description
        .clone()
        .unwrap_or_else(|| format!("打开 {name} 的子 Agent 会话"));
    let item_index = collaborator.item_index;
    row()
        .key(format!("ai-turn-collaborator-{item_index}"))
        .h(26.0)
        .px(5.0)
        .pr(8.0)
        .gap(5.0)
        .center_y()
        .radius(13.0)
        .fill(Color::WHITE.alpha(0.042))
        .hover_fill(Color::WHITE.alpha(0.075))
        .press_fill(Color::WHITE.alpha(0.11))
        .press_scale(0.97)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(label)
        .help(help)
        .on_press(move |s: &mut App, tx: &mut Tx| s.open_agent_task(item_index, tx))
        .child(
            row()
                .size(16.0, 16.0)
                .center()
                .radius(8.0)
                .linear_gradient(
                    0.75,
                    [
                        (0.0, theme::brand_violet().alpha(0.82)),
                        (0.55, theme::brand_blue().alpha(0.76)),
                        (1.0, theme::brand_cyan().alpha(0.68)),
                    ],
                )
                .child(text(initial).font(mono(6.8)).color(Color::WHITE)),
        )
        .child(text(name).font(ui(8.2, 530.0)).color(text_mid()))
}

pub(super) fn followup_bar(s: &App, index: usize) -> Option<El> {
    if latest_followup_index(s) != Some(index) {
        return None;
    }
    let suggestions = suggestions_for(s, index);
    let receipt = turn_receipt(&s.agent_items, index);
    let collaborators = turn_collaborators(&s.agent_items, index);
    let artifacts = turn_write_artifacts(s, index);
    let summary = turn_receipt_summary(s, index, receipt, artifacts.len());
    let suggestions_row = followup_suggestions_row(index, suggestions);

    let mut card = col()
        .key(format!("ai-followups-{index}"))
        .w_full()
        .min_w(0.0)
        .pt(7.0)
        .gap(5.0)
        .child(el().w_full().h(1.0).linear_gradient(
            0.0,
            [
                (0.0, Color::TRANSPARENT),
                (0.20, theme::brand_violet().alpha(0.24)),
                (0.55, theme::brand_blue().alpha(0.18)),
                (0.84, theme::brand_cyan().alpha(0.14)),
                (1.0, Color::TRANSPARENT),
            ],
        ))
        .child(summary);
    if !collaborators.is_empty() {
        let mut team = row()
            .key(format!("ai-turn-team-{index}"))
            .w_full()
            .gap(4.0)
            .flex_wrap()
            .center_y()
            .pt(1.0)
            .child(text("协作").font(ui(8.0, 560.0)).color(text_low()).pr(4.0));
        for collaborator in collaborators {
            team = team.child(collaborator_chip(collaborator));
        }
        card = card.child(team);
    }
    if !artifacts.is_empty() {
        let mut artifact_row = row()
            .key(format!("ai-followup-artifacts-{index}"))
            .w_full()
            .gap(3.0)
            .flex_wrap()
            .center_y()
            .pt(1.0)
            .child(text("产物").font(ui(8.0, 560.0)).color(text_low()).pr(4.0));
        for (artifact_index, path) in artifacts.into_iter().enumerate() {
            artifact_row = artifact_row.child(open_artifact_chip(path, artifact_index));
        }
        card = card.child(artifact_row);
    }
    Some(card.child(suggestions_row))
}

fn followup_suggestions_row(index: usize, suggestions: Vec<AiFollowupKind>) -> El {
    let mut suggestions_row = row()
        .key(format!("ai-followup-suggestions-{index}"))
        .w_full()
        .gap(2.0)
        .flex_wrap()
        .center_y()
        .help("点击后仅填入输入框，可继续修改再发送")
        .child(
            text("接下来")
                .font(ui(8.2, 570.0))
                .color(text_low())
                .pr(4.0),
        );
    for kind in suggestions {
        suggestions_row = suggestions_row.child(followup_chip(kind));
    }
    suggestions_row
}

fn turn_receipt_summary(
    s: &App,
    key_index: usize,
    receipt: TurnReceipt,
    artifact_count: usize,
) -> El {
    let (receipt_label, receipt_color) = turn_receipt_status(receipt);
    let receipt_detail = turn_receipt_row_detail(receipt, artifact_count);
    let receipt_icon = if receipt.cancelled > 0 || receipt.aborted {
        &ic::CIRCLE_BAN_SIGN
    } else {
        &ic::CHECK
    };
    let mut summary = row()
        .key(format!("ai-turn-receipt-{key_index}"))
        .w_full()
        .min_w(0.0)
        .gap(7.0)
        .center_y()
        .child(
            row()
                .size(17.0, 17.0)
                .center()
                .radius(8.5)
                .fill(receipt_color.alpha(0.13))
                .child(icon(receipt_icon, 10.0).color(receipt_color)),
        )
        .child(
            text(receipt_label)
                .font(ui(8.8, 610.0))
                .color(receipt_color),
        )
        .child(
            text(receipt_detail)
                .font(ui(8.3, 450.0))
                .color(text_low())
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    if !s.active_change_reviews().is_empty() {
        summary = summary.child(
            compact_action_row(
                "ai-followup-open-changes".to_owned(),
                &ic::REVIEW,
                "查看变更",
                "打开右侧变更检查器，逐文件或逐修改块审阅",
                None,
            )
            .on_press(|s: &mut App, tx: &mut Tx| {
                s.open_ai_inspector(AiInspectorTab::Changes, tx);
            }),
        );
    }
    summary
}

/// 被中止回合的收尾回执。
///
/// 正常情况下回执挂在最后一条 Assistant 消息下方；用户中止时有两种尾部没有最终的
/// 助手文本：工具执行到一半留下 `Tool { status: "cancelled" }`，或者模型纯文本 /
/// 思考输出到一半，由 `settle_agent_items_after_abort` 追加的 `AgentItem::Aborted`
/// 标记收尾。这里为两种尾部补上同样的回执、产物入口与后续建议，避免误报「已完成」
/// 或只看到一排「已中断」却不知道整轮结果。
pub(super) fn aborted_turn_bar(s: &App, index: usize, end: usize) -> Option<El> {
    let marked = matches!(s.agent_items.get(index), Some(AgentItem::Aborted));
    let visible_count = revert_boundary_index(&s.agent_items, active_revert_boundary(s).as_deref());
    if marked {
        if index >= visible_count {
            return None;
        }
    } else if end != visible_count {
        // 没有中止标记的历史会话：只有停在对话末尾的“已中断”活动组才补回执。
        return None;
    }
    let cancelled_tool = s
        .agent_items
        .get(index..end)
        .unwrap_or_default()
        .iter()
        .any(|item| matches!(item, AgentItem::Tool { status, .. } if status == "cancelled"));
    if !marked && !cancelled_tool {
        return None;
    }
    let is_tail = end == visible_count;
    if is_tail && followup_tail_blocked(s) {
        return None;
    }
    let mut receipt = turn_receipt(&s.agent_items, end);
    if marked {
        receipt.aborted = true;
    }
    let artifacts = turn_write_artifacts(s, end);
    let summary = turn_receipt_summary(s, end.saturating_sub(1), receipt, artifacts.len());
    let mut card = col()
        .key(format!("ai-turn-aborted-{end}"))
        .w_full()
        .min_w(0.0)
        .pt(7.0)
        .gap(5.0)
        .child(el().w_full().h(1.0).linear_gradient(
            0.0,
            [
                (0.0, Color::TRANSPARENT),
                (0.20, theme::brand_violet().alpha(0.24)),
                (0.55, theme::brand_blue().alpha(0.18)),
                (0.84, theme::brand_cyan().alpha(0.14)),
                (1.0, Color::TRANSPARENT),
            ],
        ))
        .child(summary);
    if !artifacts.is_empty() {
        let mut artifact_row = row()
            .key(format!("ai-followup-artifacts-{end}"))
            .w_full()
            .gap(3.0)
            .flex_wrap()
            .center_y()
            .pt(1.0)
            .child(text("产物").font(ui(8.0, 560.0)).color(text_low()).pr(4.0));
        for (artifact_index, path) in artifacts.into_iter().enumerate() {
            artifact_row = artifact_row.child(open_artifact_chip(path, artifact_index));
        }
        card = card.child(artifact_row);
    }
    if is_tail {
        card = card.child(followup_suggestions_row(
            end.saturating_sub(1),
            suggestions_for(s, end),
        ));
    }
    Some(card)
}

impl App {
    pub(super) fn apply_ai_followup(&mut self, kind: AiFollowupKind, tx: &mut Tx) {
        let current = self.agent_prompt.text.clone();
        if !can_adopt_followup_prompt(&current) {
            self.notice = Some("输入框已有自定义草稿，未覆盖；可清空后重试该快捷动作".to_owned());
            tx.focus("ai-prompt", true);
            tx.animated();
            return;
        }
        self.close_ai_prompt_reference_popovers();
        self.agent_prompt.replace_text(kind.prompt());
        self.composer_undo = None;
        let end = self.agent_prompt.text.len();
        self.agent_prompt.set_selection(end, end);
        self.notice = Some(format!("已填入“{}”，可继续补充后发送", kind.label()));
        tx.focus("ai-prompt", true);
        tx.animated();
    }

    #[cfg(debug_assertions)]
    pub(super) fn install_debug_followup(&mut self, with_draft: bool, tx: &mut Tx) {
        let root = self.workspace_root_string();
        if root.is_empty() {
            self.workspace_mode = WorkspaceMode::Ai;
            return;
        }
        let mut conversation = super::agent_sessions::AgentConversation::create(&root);
        conversation.id = "debug-ai-followup".to_owned();
        conversation.title = "打磨 Agent 回复快捷动作".to_owned();
        conversation.items = vec![
            AgentItem::User {
                text: "补齐资料库搜索的边界处理，并补上测试。".to_owned(),
                context: Vec::new(),
                message_id: Some("msg_debug_followup_user".to_owned()),
                images: Vec::new(),
            },
            AgentItem::Tool {
                name: "read".to_owned(),
                status: "completed".to_owned(),
                title: "读取 packages/app/src/app/ai_library.rs".to_owned(),
                detail: None,
                command: None,
                subtask: None,
                duration_ms: Some(260),
            },
            AgentItem::Tool {
                name: "edit".to_owned(),
                status: "completed".to_owned(),
                title: "更新 packages/app/src/app/ai_library.rs".to_owned(),
                detail: None,
                command: None,
                subtask: None,
                duration_ms: Some(410),
            },
            AgentItem::Tool {
                name: "bash".to_owned(),
                status: "completed".to_owned(),
                title: "运行资料库筛选测试".to_owned(),
                detail: Some("4 passed; 0 failed".to_owned()),
                command: Some("cargo test -p deveco-rune ai_library".to_owned()),
                subtask: None,
                duration_ms: Some(840),
            },
            AgentItem::Tool {
                name: "task".to_owned(),
                status: "completed".to_owned(),
                title: "委派 review 检查筛选边界".to_owned(),
                detail: Some("已确认空查询与多关键词行为一致".to_owned()),
                command: None,
                subtask: Some(deveco_agent::AgentSubtask {
                    agent: Some("review".to_owned()),
                    description: Some("检查空查询与多关键词边界".to_owned()),
                    ..deveco_agent::AgentSubtask::default()
                }),
                duration_ms: Some(230),
            },
            AgentItem::Assistant {
                text: "已完成资料库搜索边界处理：空查询与多个关键词都能稳定匹配，并补充了对应测试。\n\n- 路径、会话标题与操作状态保持 AND 语义\n- 待审阅项仍优先展示\n- 相关测试已通过".to_owned(),
                streaming: false,
            },
        ];
        conversation.todos = vec![
            AgentTodo {
                content: "确认搜索边界与现有调用点".to_owned(),
                status: AgentTodoStatus::Completed,
            },
            AgentTodo {
                content: "补充关键词与待审阅筛选测试".to_owned(),
                status: AgentTodoStatus::Completed,
            },
            AgentTodo {
                content: "验证宽窄窗口下的快捷动作".to_owned(),
                status: AgentTodoStatus::InProgress,
            },
        ];
        self.agent_sessions.upsert(conversation.clone());
        let review = super::agent_changes::ChangeReview {
            id: "debug-ai-followup-review".to_owned(),
            conversation_id: Some("debug-ai-followup".to_owned()),
            workspace_root: PathBuf::from(&root),
            files: vec![super::agent_changes::ReviewedFile {
                relative_path: PathBuf::from("packages/app/src/app/ai_library.rs"),
                before: None,
                after: None,
                diff: deveco_core::ReviewDiff {
                    lines: Vec::new(),
                    hunks: Vec::new(),
                    added: 18,
                    removed: 3,
                    truncated: false,
                },
                decision: super::agent_changes::ReviewDecision::Pending,
                hunk_decisions: Vec::new(),
            }],
            complete: true,
            anchor_item_count: conversation.items.len(),
        };
        self.change_reviews
            .retain(|existing| existing.id != review.id);
        self.change_reviews.push_front(review);
        self.restore_agent_conversation(conversation);
        if with_draft {
            self.agent_prompt
                .replace_text("我还想补充一个筛选条件：按最近更新时间排序");
        }
        self.workspace_mode = WorkspaceMode::Ai;
        self.sidebar_visible = true;
        self.ai_sidebar_overlay = false;
        tx.animated();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn_with_tools(tools: Vec<AgentItem>) -> Vec<AgentItem> {
        let mut items = vec![AgentItem::User {
            text: "检查实现".to_owned(),
            context: Vec::new(),
            message_id: None,
            images: Vec::new(),
        }];
        items.extend(tools);
        items.push(AgentItem::Assistant {
            text: "完成".to_owned(),
            streaming: false,
        });
        items
    }

    fn tool(name: &str, status: &str, command: Option<&str>) -> AgentItem {
        AgentItem::Tool {
            name: name.to_owned(),
            status: status.to_owned(),
            title: format!("调用 {name}"),
            detail: None,
            command: command.map(str::to_owned),
            subtask: None,
            duration_ms: None,
        }
    }

    fn timed_tool(name: &str, status: &str, command: Option<&str>, duration_ms: u64) -> AgentItem {
        let mut item = tool(name, status, command);
        if let AgentItem::Tool {
            duration_ms: value, ..
        } = &mut item
        {
            *value = Some(duration_ms);
        }
        item
    }

    #[test]
    fn write_tools_produce_test_and_edge_suggestions() {
        let items = turn_with_tools(vec![tool("edit", "completed", None)]);
        assert_eq!(turn_capabilities(&items, 2), (true, false));
        assert_eq!(
            suggestions_from_capabilities(true, false),
            vec![
                AiFollowupKind::Continue,
                AiFollowupKind::Explain,
                AiFollowupKind::AddTests,
                AiFollowupKind::CheckEdges,
            ]
        );
    }

    #[test]
    fn command_tools_suggest_result_verification() {
        let items = turn_with_tools(vec![tool("bash", "completed", Some("cargo test"))]);
        assert_eq!(turn_capabilities(&items, 2), (false, true));
        assert_eq!(
            suggestions_from_capabilities(false, true),
            vec![
                AiFollowupKind::Continue,
                AiFollowupKind::Explain,
                AiFollowupKind::VerifyResult,
            ]
        );
    }

    #[test]
    fn read_only_turns_suggest_edge_review() {
        let items = turn_with_tools(vec![tool("read", "completed", None)]);
        assert_eq!(turn_capabilities(&items, 2), (false, false));
        assert_eq!(
            suggestions_from_capabilities(false, false),
            vec![
                AiFollowupKind::Continue,
                AiFollowupKind::Explain,
                AiFollowupKind::CheckEdges,
            ]
        );
    }

    #[test]
    fn failed_and_running_tools_do_not_trigger_specialized_suggestions() {
        for status in ["error", "failed", "running"] {
            let items = turn_with_tools(vec![
                tool("edit", status, None),
                tool("bash", status, Some("cargo test")),
            ]);
            assert_eq!(turn_capabilities(&items, 3), (false, false));
        }
    }

    #[test]
    fn turn_receipt_summarizes_actions_files_commands_and_duration() {
        let items = turn_with_tools(vec![
            timed_tool("read", "completed", None, 260),
            timed_tool("edit", "completed", None, 410),
            timed_tool("bash", "completed", Some("cargo test"), 840),
        ]);
        let receipt = turn_receipt(&items, 4);
        assert_eq!(
            receipt,
            TurnReceipt {
                actions: 3,
                failures: 0,
                cancelled: 0,
                aborted: false,
                commands: 1,
                subtasks: 0,
                duration_ms: Some(1_510),
            }
        );
        assert_eq!(
            turn_receipt_detail(receipt, 2),
            "3 个动作 · 更新 2 个文件 · 运行 1 条命令 · 1.5s"
        );
        assert_eq!(
            turn_receipt_row_detail(receipt, 2),
            "3 个动作 · 更新 2 个文件 · 运行 1 条命令 · 1.5s"
        );
        assert_eq!(turn_receipt_status(receipt), ("已完成".to_owned(), green()));
    }

    #[test]
    fn turn_receipt_marks_unsuccessful_actions_without_hiding_progress() {
        let items = turn_with_tools(vec![
            tool("read", "completed", None),
            tool("edit", "failed", None),
        ]);
        let receipt = turn_receipt(&items, 3);
        assert_eq!(receipt.actions, 2);
        assert_eq!(receipt.failures, 1);
        assert_eq!(
            turn_receipt_status(receipt),
            ("已完成 · 1 个动作未成功".to_owned(), amber())
        );
        assert_eq!(turn_receipt_row_detail(receipt, 0), "· 2 个动作");
        assert_eq!(turn_receipt_detail(TurnReceipt::default(), 0), "");
        assert_eq!(turn_receipt_row_detail(TurnReceipt::default(), 0), "");
        assert_eq!(format_turn_duration(140), "140ms");
        assert_eq!(format_turn_duration(2_460), "2.5s");
    }

    #[test]
    fn turn_receipt_reports_aborted_actions_as_cancelled_not_failed() {
        let items = turn_with_tools(vec![
            tool("read", "completed", None),
            tool("edit", "cancelled", None),
        ]);
        let receipt = turn_receipt(&items, 3);
        assert_eq!(receipt.actions, 2);
        assert_eq!(receipt.cancelled, 1);
        assert_eq!(receipt.failures, 0);
        assert_eq!(turn_receipt_status(receipt), ("已中止".to_owned(), amber()));
        assert_eq!(turn_receipt_detail(receipt, 0), "2 个动作 · 1 个已中断");
        assert_eq!(
            turn_receipt_row_detail(receipt, 0),
            "· 2 个动作 · 1 个已中断"
        );

        let mixed = turn_with_tools(vec![
            tool("read", "completed", None),
            tool("edit", "failed", None),
            tool("bash", "cancelled", Some("cargo test")),
        ]);
        let receipt = turn_receipt(&mixed, 4);
        assert_eq!(receipt.cancelled, 1);
        assert_eq!(receipt.failures, 1);
        assert_eq!(receipt.commands, 0);
        assert_eq!(
            turn_receipt_status(receipt),
            ("已中止 · 1 个动作未成功".to_owned(), amber())
        );
    }

    #[test]
    fn aborted_turn_without_tools_reads_as_aborted_without_detail() {
        let receipt = TurnReceipt {
            aborted: true,
            ..TurnReceipt::default()
        };
        assert_eq!(turn_receipt_status(receipt), ("已中止".to_owned(), amber()));
        assert_eq!(turn_receipt_detail(receipt, 0), "");
        assert_eq!(turn_receipt_row_detail(receipt, 0), "");
    }

    #[test]
    fn turn_collaborators_are_deduplicated_and_keep_task_indices() {
        let subtask = |agent: &str, description: &str| {
            Some(deveco_agent::AgentSubtask {
                agent: Some(agent.to_owned()),
                description: Some(description.to_owned()),
                ..deveco_agent::AgentSubtask::default()
            })
        };
        let mut review = tool("task", "completed", None);
        let mut duplicate_review = tool("task", "completed", None);
        let mut explore = tool("task", "completed", None);
        if let AgentItem::Tool { subtask: value, .. } = &mut review {
            *value = subtask("review", "检查边界条件");
        }
        if let AgentItem::Tool { subtask: value, .. } = &mut duplicate_review {
            *value = subtask("Review", "再次检查同一个角色");
        }
        if let AgentItem::Tool { subtask: value, .. } = &mut explore {
            *value = subtask("explore", "扫描工作区依赖");
        }
        let items = turn_with_tools(vec![review, duplicate_review, explore]);
        assert_eq!(turn_receipt(&items, 4).subtasks, 3);
        let collaborators = turn_collaborators(&items, 4);
        assert_eq!(
            collaborators,
            vec![
                TurnCollaborator {
                    item_index: 1,
                    name: "review".to_owned(),
                    description: Some("检查边界条件".to_owned()),
                },
                TurnCollaborator {
                    item_index: 3,
                    name: "explore".to_owned(),
                    description: Some("扫描工作区依赖".to_owned()),
                },
            ]
        );
    }

    #[test]
    fn write_artifact_scan_ignores_failed_tools_and_keeps_latest_first() {
        let items = turn_with_tools(vec![
            tool("write", "completed", None),
            tool("edit", "failed", None),
            tool("apply_patch", "completed", None),
        ]);
        let scans = turn_write_scans(&items, 4);
        assert_eq!(scans.len(), 2);
        assert!(scans[0].contains("apply_patch"));
        assert!(scans[1].contains("write"));
    }

    #[test]
    fn command_tools_are_detected_for_result_verification() {
        assert!(is_command_tool("bash"));
        assert!(is_command_tool("Run"));
        assert!(!is_command_tool("read"));
        assert_eq!(AiFollowupKind::VerifyResult.key(), "verify-result");
        assert!(AiFollowupKind::VerifyResult.prompt().contains("命令"));
    }

    #[test]
    fn followup_prompts_replace_only_empty_or_followup_drafts() {
        assert!(can_adopt_followup_prompt(""));
        assert!(can_adopt_followup_prompt("   "));
        for kind in AiFollowupKind::ALL {
            assert!(can_adopt_followup_prompt(kind.prompt()));
        }
        assert!(!can_adopt_followup_prompt("我的自定义草稿"));
    }

    #[test]
    fn ask_mode_suggests_only_read_only_followups() {
        assert_eq!(
            suggestions_for_mode("ask", true, true),
            vec![AiFollowupKind::Elaborate, AiFollowupKind::VerifyResult]
        );
        assert_eq!(
            suggestions_for_mode("ask", false, true),
            vec![AiFollowupKind::Elaborate, AiFollowupKind::VerifyResult]
        );
        assert_eq!(
            suggestions_for_mode("ask", true, false),
            vec![AiFollowupKind::Elaborate]
        );
        assert!(
            !suggestions_for_mode("ask", true, true)
                .iter()
                .any(|kind| matches!(
                    kind,
                    AiFollowupKind::AddTests
                        | AiFollowupKind::CheckEdges
                        | AiFollowupKind::Continue
                ))
        );
        assert_eq!(
            suggestions_for_mode("build", true, true),
            suggestions_from_capabilities(true, true)
        );
    }

    #[test]
    fn plan_mode_suggests_only_read_only_plan_refinement() {
        assert_eq!(
            suggestions_for_mode("plan", true, false),
            vec![
                AiFollowupKind::RefinePlan,
                AiFollowupKind::Elaborate,
                AiFollowupKind::ReviewPlanRisks,
            ]
        );
        assert_eq!(
            suggestions_for_mode("PLAN", true, true),
            vec![
                AiFollowupKind::RefinePlan,
                AiFollowupKind::Elaborate,
                AiFollowupKind::ReviewPlanRisks,
                AiFollowupKind::VerifyResult,
            ]
        );
        assert!(
            !suggestions_for_mode("plan", true, true)
                .iter()
                .any(|kind| matches!(
                    kind,
                    AiFollowupKind::AddTests
                        | AiFollowupKind::CheckEdges
                        | AiFollowupKind::Continue
                ))
        );
        for kind in [AiFollowupKind::RefinePlan, AiFollowupKind::ReviewPlanRisks] {
            assert!(kind.prompt().contains("不要修改文件"));
        }
        assert!(AiFollowupKind::Elaborate.prompt().contains("不要修改文件"));
        assert_eq!(AiFollowupKind::RefinePlan.key(), "refine-plan");
        assert_eq!(AiFollowupKind::ReviewPlanRisks.key(), "review-plan-risks");
    }

    #[test]
    fn goal_mode_suggests_progress_and_acceptance_followups() {
        assert_eq!(
            suggestions_for_mode("goal", false, false),
            vec![
                AiFollowupKind::Continue,
                AiFollowupKind::GoalProgress,
                AiFollowupKind::GoalVerify,
            ]
        );
        assert_eq!(
            suggestions_for_mode("GOAL", false, true),
            vec![
                AiFollowupKind::Continue,
                AiFollowupKind::GoalProgress,
                AiFollowupKind::GoalVerify,
                AiFollowupKind::VerifyResult,
            ]
        );
        assert_eq!(
            suggestions_for_mode("goal", true, true),
            vec![
                AiFollowupKind::Continue,
                AiFollowupKind::GoalProgress,
                AiFollowupKind::GoalVerify,
                AiFollowupKind::AddTests,
            ]
        );
        for kind in [AiFollowupKind::GoalProgress, AiFollowupKind::GoalVerify] {
            assert!(kind.prompt().contains("只读"));
            assert!(kind.prompt().contains("不要修改文件"));
        }
        assert_eq!(AiFollowupKind::GoalProgress.key(), "goal-progress");
        assert_eq!(AiFollowupKind::GoalVerify.key(), "goal-verify");
        assert_eq!(AiFollowupKind::GoalProgress.label(), "汇报进展");
        assert_eq!(AiFollowupKind::GoalVerify.label(), "核对验收");
    }

    #[test]
    fn completed_goal_turn_offers_read_only_review_followups() {
        assert_eq!(
            goal_complete_followups(false, false),
            vec![AiFollowupKind::GoalProgress, AiFollowupKind::GoalVerify]
        );
        assert_eq!(
            goal_complete_followups(false, true),
            vec![
                AiFollowupKind::GoalProgress,
                AiFollowupKind::GoalVerify,
                AiFollowupKind::VerifyResult,
            ]
        );
        assert_eq!(
            goal_complete_followups(true, true),
            vec![
                AiFollowupKind::GoalProgress,
                AiFollowupKind::GoalVerify,
                AiFollowupKind::AddTests,
            ]
        );
        assert!(
            !goal_complete_followups(true, true)
                .iter()
                .any(|kind| matches!(kind, AiFollowupKind::Continue))
        );
    }

    #[test]
    fn write_tool_names_cover_patch_variants() {
        assert!(is_write_tool("write"));
        assert!(is_write_tool("edit"));
        assert!(is_write_tool("apply_patch"));
        assert!(is_write_tool("MultiEdit"));
        assert!(!is_write_tool("bash"));
    }
}
