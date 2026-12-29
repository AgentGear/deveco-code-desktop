use std::path::PathBuf;
use std::time::Instant;

use rune::{
    Align, Color, Curve, Easing, El, Icon, ScrollFade, ScrollSpec, Sequence, Side, Tx, col, el,
    icon, row, text,
};
use rune_kit::Kit;
use rune_theme_opencode::icons as ic;

use super::agent_changes::ChangeReview;
use super::ai_discover::AI_DISCOVER_TEMPLATES;
use super::ai_mode::{
    COMMAND_POPOVER_ENTRY, agent_mode_color, agent_mode_icon, agent_mode_label,
    ai_copy_flash_active, brand_gradient_stops, brand_logo, context_usage_percent,
    effective_agent_mode_for, format_token_count, goal_status_color, goal_updated_label,
    latest_plan_written_file, model_label, phase_color, phase_label, selected_model_brand_el,
    single_line_preview, todo_counts, todo_current_text, workspace_display_name,
};
use super::background_tasks::{
    BackgroundTaskRow, BackgroundTaskState, background_task_rows, background_task_summary,
};
use super::{
    AgentItem, AiInspectorTab, App, amber, blue_soft, green, line, mono, panel, red, text_hi,
    text_low, text_mid, theme, ui,
};
use crate::icons as own;
use deveco_agent::AgentGoal;

const SUMMARY_OUTPUT_LIMIT: usize = 8;
const SUMMARY_TASK_LIMIT: usize = 4;
const SUMMARY_COMPACTION_PREVIEW_CHARS: usize = 96;

pub(super) fn sidebar_header(s: &App) -> El {
    let has_active = s.active_conversation.is_some();
    let transcript_ready = !s.agent_items.is_empty() || !s.agent_todos.is_empty();
    let summary_active = s.ai_summary_open && has_active;
    let more_active = s.ai_sidebar_more_open;
    let unread = s.agent_notifications.unread_count();

    let export_color = if transcript_ready {
        text_low()
    } else {
        text_low().alpha(0.35)
    };
    let mut export_button = row()
        .key("ai-session-export")
        .size(24.0, 24.0)
        .center()
        .radius(12.0)
        .hover_fill(if transcript_ready {
            Color::WHITE.alpha(0.07)
        } else {
            Color::TRANSPARENT
        })
        .press_fill(if transcript_ready {
            Color::WHITE.alpha(0.11)
        } else {
            Color::TRANSPARENT
        })
        .focus_fill(Color::WHITE.alpha(0.09))
        .no_focus_ring()
        .focusable(transcript_ready)
        .disabled(!transcript_ready)
        .role("button")
        .label("导出当前会话为 Markdown")
        .help(if transcript_ready {
            "把当前对话写入工作区 .deveco/exports，并在编辑器 Markdown 实时预览中打开"
        } else {
            "当前会话还没有可导出的消息"
        })
        .on_press(|s: &mut App, tx: &mut Tx| {
            s.export_active_conversation_markdown(tx);
        })
        .child(icon(&ic::OUTLINE_SHARE, 14.0).color(export_color));
    if transcript_ready {
        export_button = export_button.press_scale(0.92).press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        );
    }

    let summary_color = if !has_active {
        text_low().alpha(0.35)
    } else if summary_active {
        text_hi()
    } else {
        text_low()
    };
    let mut summary_button = row()
        .key("ai-session-summary")
        .size(24.0, 24.0)
        .center()
        .radius(12.0)
        .fill(if summary_active {
            Color::WHITE.alpha(0.11)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(Color::WHITE.alpha(if summary_active { 0.15 } else { 0.07 }))
        .press_fill(Color::WHITE.alpha(0.16))
        .focus_fill(Color::WHITE.alpha(0.09))
        .no_focus_ring()
        .focusable(has_active)
        .disabled(!has_active)
        .role("button")
        .label("摘要")
        .help(if !has_active {
            "先打开或新建一个对话，再查看摘要"
        } else if summary_active {
            "收起摘要，回到会话列表（Esc）"
        } else {
            "查看当前对话摘要：输出内容、计划、后台进程与来源"
        })
        .expanded(summary_active)
        .on_press(|s: &mut App, tx: &mut Tx| s.toggle_ai_summary(tx))
        .child(icon(&ic::CHECKLIST, 14.0).color(summary_color));
    if has_active {
        summary_button = summary_button.press_scale(0.92).press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        );
    }

    let more_button = row()
        .key("ai-sidebar-more-button")
        .size(24.0, 24.0)
        .center()
        .radius(12.0)
        .fill(if more_active {
            Color::WHITE.alpha(0.11)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(Color::WHITE.alpha(0.07))
        .press_fill(Color::WHITE.alpha(0.15))
        .focus_fill(Color::WHITE.alpha(0.09))
        .no_focus_ring()
        .press_scale(0.92)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .focusable(true)
        .role("button")
        .label(if unread > 0 {
            format!("更多功能，{unread} 条未读通知")
        } else {
            "更多功能".to_owned()
        })
        .help("本地技能库、资料库、发现、定时任务、工作区记忆、MCP 服务、通知中心与返回编辑器")
        .expanded(more_active)
        .on_press(|s: &mut App, tx: &mut Tx| s.toggle_ai_sidebar_more_popover(tx))
        .child(
            icon(&ic::OUTLINE_DOTS, 15.0).color(if more_active || unread > 0 {
                if more_active { text_hi() } else { blue_soft() }
            } else {
                text_low()
            }),
        );

    row()
        .key("ai-sidebar-header")
        .w_full()
        .h(44.0)
        .px(9.0)
        .gap(1.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], line())
        .child(
            row()
                .key("ai-sidebar-brand")
                .label("DevEco Code Desktop")
                .grow(1.0)
                .min_w(0.0)
                .pl(4.0)
                .gap(5.0)
                .center_y()
                .child(brand_logo(s, 20.0))
                .child(
                    col()
                        .min_w(0.0)
                        .child(
                            text("DevEco Code")
                                .font(ui(9.6, 640.0))
                                .color(text_hi())
                                .truncate(),
                        )
                        .child(
                            text("Desktop")
                                .font(ui(7.8, 520.0))
                                .color(text_low())
                                .truncate(),
                        ),
                ),
        )
        .child(export_button)
        .child(summary_button)
        .child(more_button)
}

pub(super) fn push_overlay(s: &App, _k: &Kit, layer: &mut Vec<El>) {
    if !s.ai_sidebar_more_open {
        return;
    }
    layer.push(rune_kit::headless::scrim_tx(
        "ai-sidebar-more-scrim",
        |s: &mut App, tx: &mut Tx| {
            s.close_ai_sidebar_more_popover_state();
            s.focus_ai_composer_or_recovery(tx);
            tx.animated();
        },
    ));
    layer.push(
        more_popover(s)
            .anchored_fit("ai-sidebar-more-button", Side::Bottom, Align::End, 8.0)
            .anchored_margin(10.0),
    );
}

fn more_menu_row(
    key: &'static str,
    icon_def: &'static Icon,
    icon_color: Color,
    title: &'static str,
    help: &'static str,
    badge: Option<(String, Color)>,
    on_press: fn(&mut App, &mut Tx),
) -> El {
    let mut entry = row()
        .key(key)
        .w_full()
        .h(36.0)
        .px(9.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .hover_fill(Color::WHITE.alpha(0.06))
        .press_fill(Color::WHITE.alpha(0.10))
        .focus_fill(Color::WHITE.alpha(0.08))
        .no_focus_ring()
        .press_scale(0.99)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .focusable(true)
        .role("button")
        .label(title)
        .help(help)
        .on_press(on_press)
        .child(icon(icon_def, 14.0).color(icon_color))
        .child(
            text(title)
                .font(ui(10.2, 540.0))
                .color(text_hi())
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    if let Some((label, color)) = badge {
        entry = entry.child(badge_el(label, color));
    }
    entry
}

fn badge_el(label: impl rune::IntoTextStr, color: Color) -> El {
    text(label)
        .font(ui(8.0, 560.0))
        .color(color)
        .px(5.0)
        .py(1.5)
        .radius(4.0)
        .fill(color.alpha(0.12))
}

fn open_ai_skills_from_more(s: &mut App, tx: &mut Tx) {
    s.close_ai_sidebar_more_popover_state();
    s.open_ai_skills_popover(tx);
}

fn open_ai_library_from_more(s: &mut App, tx: &mut Tx) {
    s.close_ai_sidebar_more_popover_state();
    s.open_ai_library_page(tx);
}

fn open_ai_discover_from_more(s: &mut App, tx: &mut Tx) {
    s.close_ai_sidebar_more_popover_state();
    s.open_ai_discover_page(tx);
}

fn open_ai_automations_from_more(s: &mut App, tx: &mut Tx) {
    s.close_ai_sidebar_more_popover_state();
    s.open_ai_automations_popover(tx);
}

fn open_ai_memory_from_more(s: &mut App, tx: &mut Tx) {
    s.close_ai_sidebar_more_popover_state();
    s.open_ai_memory_popover(tx);
}

fn open_ai_mcp_from_more(s: &mut App, tx: &mut Tx) {
    s.close_ai_sidebar_more_popover_state();
    s.open_ai_mcp_page(tx);
}

fn open_ai_notifications_from_more(s: &mut App, tx: &mut Tx) {
    s.close_ai_sidebar_more_popover_state();
    s.open_ai_notifications_center(tx);
}

fn leave_ai_mode_from_more(s: &mut App, tx: &mut Tx) {
    s.close_ai_sidebar_more_popover_state();
    s.leave_ai_mode(tx);
}

fn more_popover(s: &App) -> El {
    let root = s.workspace_root_string();
    let skills_enabled = s.local_skills.enabled_count_for(&root);
    let skills_total = s.local_skills.count_for(&root);
    let automations_enabled = s.automations.enabled_count_for(&root);
    let automations_total = s.automations.count_for(&root);
    let memory_enabled = s.workspace_memory.enabled_count_for(&root);
    let memory_total = s.workspace_memory.count_for(&root);
    let mcp_connected = s.ai_mcp.connected_count();
    let mcp_total = s.ai_mcp.servers.len();
    let mcp_attention = s.ai_mcp.attention_count();
    let unread = s.agent_notifications.unread_count();
    let library_items = super::ai_library::collect_ai_library_items(s);
    let library_total = library_items.len();
    let library_pending = library_items
        .iter()
        .filter(|item| item.pending_review)
        .count();

    let skills_badge = if skills_enabled > 0 {
        Some((format!("{skills_enabled} 启用"), amber()))
    } else if skills_total > 0 {
        Some((format!("{skills_total} 个"), text_low()))
    } else {
        None
    };
    let automations_badge = if automations_enabled > 0 {
        Some((format!("{automations_enabled} 启用"), blue_soft()))
    } else if automations_total > 0 {
        Some((format!("{automations_total} 条"), text_low()))
    } else {
        None
    };
    let memory_badge = if memory_enabled > 0 {
        Some((format!("{memory_enabled} 启用"), blue_soft()))
    } else if memory_total > 0 {
        Some((format!("{memory_total} 条"), text_low()))
    } else {
        None
    };
    let mcp_badge = if mcp_attention > 0 {
        Some((format!("{mcp_attention} 需处理"), amber()))
    } else if mcp_connected > 0 {
        Some((format!("{mcp_connected} 已连接"), green()))
    } else if mcp_total > 0 {
        Some((format!("{mcp_total} 个"), text_low()))
    } else {
        None
    };
    let notifications_badge = (unread > 0).then(|| (format!("{unread} 未读"), blue_soft()));
    let library_badge = if library_pending > 0 {
        Some((format!("{library_pending} 待审阅"), amber()))
    } else if library_total > 0 {
        Some((format!("{library_total} 项"), blue_soft()))
    } else {
        None
    };

    col()
        .key("ai-sidebar-more-popover")
        .w(228.0)
        .padding(4.0)
        .gap(1.0)
        .radius(14.0)
        .fill(Color::srgb(0x242526))
        .border(1.0, Color::WHITE.alpha(0.08))
        .shadow(10.0, 24.0, Color::BLACK.alpha(0.42))
        .sequence(Sequence::new(COMMAND_POPOVER_ENTRY))
        .child(
            el().w_full()
                .h(2.0)
                .radius(1.0)
                .linear_gradient(std::f32::consts::FRAC_PI_2, brand_gradient_stops(0.78)),
        )
        .child(
            row()
                .key("ai-sidebar-more-heading")
                .w_full()
                .px(9.0)
                .pt(5.0)
                .pb(3.0)
                .child(text("更多").font(ui(8.4, 600.0)).color(text_low())),
        )
        .child(more_menu_row(
            "ai-skills-button",
            &ic::POST_SKILL,
            if skills_enabled > 0 {
                amber()
            } else {
                text_low()
            },
            "本地技能库",
            "管理当前工作区的本地技能；启用的技能会随消息提供给 AI",
            skills_badge,
            open_ai_skills_from_more,
        ))
        .child(more_menu_row(
            "ai-library-button",
            &ic::ARCHIVE,
            if library_pending > 0 {
                amber()
            } else if library_total > 0 {
                blue_soft()
            } else {
                text_low()
            },
            "资料库",
            "汇总并打开 DevEco Code 写入、修改与审阅过的文件",
            library_badge,
            open_ai_library_from_more,
        ))
        .child(more_menu_row(
            "ai-discover-button",
            &ic::OUTLINE_BRAIN,
            theme::brand_violet(),
            "发现",
            "浏览可即用的 Agent 工作流模板；点击后只填入输入框，不会自动发送",
            Some((
                format!("{} 个", AI_DISCOVER_TEMPLATES.len()),
                theme::brand_cyan(),
            )),
            open_ai_discover_from_more,
        ))
        .child(more_menu_row(
            "ai-automations-button",
            &ic::OUTLINE_ROTATE_CLOCKWISE,
            if automations_enabled > 0 {
                blue_soft()
            } else {
                text_low()
            },
            "定时任务",
            "创建定时 AI 任务，让当前工作区在客户端运行时按计划自动执行",
            automations_badge,
            open_ai_automations_from_more,
        ))
        .child(more_menu_row(
            "ai-memory-button",
            &ic::BRAIN,
            if memory_enabled > 0 {
                blue_soft()
            } else {
                text_low()
            },
            "工作区记忆",
            "管理工作区长期记忆：发送消息时自动附带已启用的记忆",
            memory_badge,
            open_ai_memory_from_more,
        ))
        .child(more_menu_row(
            "ai-mcp-button",
            &ic::MCP,
            if mcp_attention > 0 {
                amber()
            } else if mcp_connected > 0 {
                green()
            } else {
                text_low()
            },
            "MCP 服务",
            "查看当前工作区的 MCP 服务，连接、断开、认证或添加新的 MCP 服务",
            mcp_badge,
            open_ai_mcp_from_more,
        ))
        .child(more_menu_row(
            "ai-notifications-bell",
            &ic::NOTIFICATIONS,
            if unread > 0 { blue_soft() } else { text_low() },
            "通知中心",
            "查看回复完成、失败、授权与提问通知，以及提醒设置",
            notifications_badge,
            open_ai_notifications_from_more,
        ))
        .child(
            row()
                .key("ai-sidebar-more-divider")
                .w_full()
                .px(8.0)
                .py(4.0)
                .child(el().w_full().h(1.0).fill(line())),
        )
        .child(more_menu_row(
            "ai-back-editor",
            &ic::EDIT,
            text_low(),
            "返回编辑器",
            "回到代码编辑器工作区（⌘1）",
            Some(("⌘1".to_owned(), text_low())),
            leave_ai_mode_from_more,
        ))
}

pub(super) fn summary_sidebar(s: &App, k: &Kit) -> El {
    col()
        .key("ai-sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(0.0)
        .fill(panel())
        .clip_rounded(0.0)
        .child(sidebar_header(s))
        .child(summary_panel(s, k))
        .child(super::ai_mode::sidebar_footer(s))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SummaryOutput {
    pub(super) review_id: String,
    pub(super) relative_path: PathBuf,
    pub(super) name: String,
    pub(super) directory: String,
    pub(super) added: usize,
    pub(super) removed: usize,
    pub(super) created: bool,
}

pub(super) fn collect_summary_outputs(active: &[(usize, &ChangeReview)]) -> Vec<SummaryOutput> {
    let mut outputs: Vec<SummaryOutput> = Vec::new();
    for (_, review) in active {
        for file in &review.files {
            if outputs
                .iter()
                .any(|existing| existing.relative_path == file.relative_path)
            {
                continue;
            }
            let name = file
                .relative_path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
                .unwrap_or_else(|| file.relative_path.display().to_string());
            let directory = file
                .relative_path
                .parent()
                .and_then(|parent| parent.to_str())
                .filter(|parent| !parent.is_empty())
                .map(str::to_owned)
                .unwrap_or_default();
            outputs.push(SummaryOutput {
                review_id: review.id.clone(),
                relative_path: file.relative_path.clone(),
                name,
                directory,
                added: file.diff.added,
                removed: file.diff.removed,
                created: file.before.is_none() && file.after.is_some(),
            });
        }
    }
    outputs
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SummarySourceCounts {
    pub(super) context: usize,
    pub(super) quotes: usize,
    pub(super) memory: usize,
    pub(super) rules: usize,
    pub(super) skills: usize,
}

impl SummarySourceCounts {
    pub(super) fn total(&self) -> usize {
        self.context + self.quotes + self.memory + self.rules + self.skills
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SummarySourceKind {
    Context,
    Quotes,
    Memory,
    Rules,
    Skills,
}

impl SummarySourceKind {
    fn key(self) -> &'static str {
        match self {
            Self::Context => "context",
            Self::Quotes => "quotes",
            Self::Memory => "memory",
            Self::Rules => "rules",
            Self::Skills => "skills",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Context => "上下文附件",
            Self::Quotes => "引用消息",
            Self::Memory => "工作区记忆",
            Self::Rules => "项目规则",
            Self::Skills => "本地技能",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Self::Context => &ic::OUTLINE_BRAIN,
            Self::Quotes => &ic::OUTLINE_QUOTE,
            Self::Memory => &ic::BRAIN,
            Self::Rules => &ic::FILE_DOCUMENT,
            Self::Skills => &ic::POST_SKILL,
        }
    }

    fn accent(self) -> Color {
        match self {
            Self::Skills => amber(),
            _ => blue_soft(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SummarySourceRow {
    pub(super) kind: SummarySourceKind,
    pub(super) label: &'static str,
    pub(super) count: usize,
}

pub(super) fn summary_source_rows(counts: &SummarySourceCounts) -> [SummarySourceRow; 5] {
    [
        SummarySourceRow {
            kind: SummarySourceKind::Context,
            label: SummarySourceKind::Context.label(),
            count: counts.context,
        },
        SummarySourceRow {
            kind: SummarySourceKind::Quotes,
            label: SummarySourceKind::Quotes.label(),
            count: counts.quotes,
        },
        SummarySourceRow {
            kind: SummarySourceKind::Memory,
            label: SummarySourceKind::Memory.label(),
            count: counts.memory,
        },
        SummarySourceRow {
            kind: SummarySourceKind::Rules,
            label: SummarySourceKind::Rules.label(),
            count: counts.rules,
        },
        SummarySourceRow {
            kind: SummarySourceKind::Skills,
            label: SummarySourceKind::Skills.label(),
            count: counts.skills,
        },
    ]
}

pub(super) fn format_summary_usage(
    tokens: u64,
    percent: Option<u32>,
    limit: Option<u64>,
) -> String {
    match (percent, limit) {
        (Some(percent), Some(limit)) => format!(
            "上下文 {} · {}% / {}",
            format_token_count(tokens),
            percent,
            format_token_count(limit)
        ),
        _ => format!("上下文 {}", format_token_count(tokens)),
    }
}

fn summary_usage_line(s: &App) -> Option<String> {
    let usage = s.agent_usage.as_ref().filter(|usage| !usage.is_empty())?;
    let limit = s
        .selected_model
        .as_ref()
        .and_then(|model| model.context_limit);
    Some(format_summary_usage(
        usage.context_tokens(),
        context_usage_percent(usage, limit),
        limit,
    ))
}

fn latest_compaction(s: &App) -> Option<(usize, String, bool)> {
    s.agent_items
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, item)| match item {
            AgentItem::Compaction {
                summary, status, ..
            } if !summary.trim().is_empty() => Some((index, summary.clone(), status == "running")),
            _ => None,
        })
}

fn summary_panel(s: &App, _k: &Kit) -> El {
    let conversation = s
        .active_conversation
        .as_deref()
        .and_then(|id| s.agent_sessions.find(id));
    let title = conversation.map_or_else(
        || "新对话".to_owned(),
        |conversation| conversation.title.clone(),
    );
    let stored_mode = conversation
        .map(|conversation| conversation.mode.clone())
        .unwrap_or_default();
    let goal = summary_goal(s);
    let mode = summary_overview_mode(&stored_mode, &s.selected_agent_mode, goal.is_some());
    let current_root = s.workspace_root_string();
    let conversation_root = conversation
        .map(|conversation| conversation.workspace_root.trim())
        .filter(|root| !root.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| current_root.clone());
    let workspace_name = if conversation_root == current_root {
        s.workspace.as_ref().map_or_else(
            || "未打开工作区".to_owned(),
            |workspace| workspace.snapshot().name.clone(),
        )
    } else {
        workspace_display_name(&conversation_root, None, false)
    };

    let outputs = collect_summary_outputs(&s.active_change_reviews());
    let (done, total) = todo_counts(&s.agent_todos);
    let tasks = background_task_rows(&s.agent_items, &s.agent_task_views);
    let source_root = s.workspace_root_string();
    let counts = SummarySourceCounts {
        context: s.ai_context.len(),
        quotes: s.ai_quotes.len(),
        memory: s.workspace_memory.enabled_count_for(&source_root),
        rules: if s.project_rules_store.auto_load() {
            s.project_rules.count()
        } else {
            0
        },
        skills: s.local_skills.enabled_count_for(&source_root),
    };
    let compaction = latest_compaction(s);

    let has_plan = total > 0 || latest_plan_written_file(s).is_some();
    let mut content = col()
        .key("ai-summary-content")
        .w_full()
        .px(10.0)
        .pb(10.0)
        .gap(10.0)
        .child(overview_card(s, &title, &workspace_name, &mode));
    let mut populated = false;
    if let Some(goal) = goal {
        content = content.child(goal_section(goal));
        populated = true;
    }
    if !outputs.is_empty() {
        content = content.child(outputs_section(s, &outputs));
        populated = true;
    }
    if has_plan {
        content = content.child(plan_section(s, done, total));
        populated = true;
    }
    if !tasks.is_empty() {
        content = content.child(tasks_section(s, &tasks));
        populated = true;
    }
    if counts.total() > 0 {
        content = content.child(sources_section(s, &counts));
        populated = true;
    }
    if let Some((index, summary, running)) = compaction {
        content = content.child(compaction_section(index, &summary, running));
        populated = true;
    }
    if !populated {
        let activity = collect_summary_activity(&s.agent_items);
        if activity.total() > 0 {
            content = content.child(activity_section(activity));
            populated = true;
        }
    }
    if !populated {
        content = content.child(summary_empty_hint());
    }

    col()
        .key("ai-summary-panel")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(0.0)
        .child(
            row()
                .key("ai-summary-heading")
                .w_full()
                .px(14.0)
                .pt(10.0)
                .pb(6.0)
                .gap(6.0)
                .center_y()
                .child(icon(&ic::CHECKLIST, 13.0).color(blue_soft()))
                .child(text("摘要").font(ui(10.2, 600.0)).color(text_hi()))
                .child(text("·").font(ui(9.0, 430.0)).color(text_low()))
                .child(
                    text(title)
                        .font(ui(9.0, 480.0))
                        .color(text_low())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    row()
                        .key("ai-summary-close")
                        .size(22.0, 22.0)
                        .center()
                        .radius(11.0)
                        .hover_fill(Color::WHITE.alpha(0.08))
                        .press_fill(Color::WHITE.alpha(0.12))
                        .press_scale(0.92)
                        .focusable(true)
                        .focus_fill(Color::WHITE.alpha(0.08))
                        .no_focus_ring()
                        .role("button")
                        .label("关闭摘要")
                        .help("收起摘要，回到会话列表（Esc）")
                        .on_press(|s: &mut App, tx: &mut Tx| s.close_ai_summary(tx))
                        .child(icon(&ic::CLOSE, 11.0).color(text_low())),
                ),
        )
        .child(
            col()
                .key("ai-summary-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_fade(ScrollFade::strength(12.0))
                .scroll_margin(8.0)
                .child(content),
        )
        .child(summary_actions(s))
}

fn summary_empty_hint() -> El {
    col()
        .key("ai-summary-empty")
        .w_full()
        .padding(12.0)
        .gap(4.0)
        .radius(8.0)
        .fill(Color::WHITE.alpha(0.022))
        .border(0.75, line())
        .child(
            text("当前会话还没有产出")
                .font(ui(9.2, 560.0))
                .color(text_mid()),
        )
        .child(
            text("AI 写入文件、提交计划、启动后台进程或添加上下文来源后，会在这里汇总。")
                .font(ui(8.4, 430.0))
                .color(text_low())
                .wrap(),
        )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SummaryActivity {
    pub(super) replies: usize,
    pub(super) thoughts: usize,
    pub(super) tools: usize,
    pub(super) duration_ms: u64,
}

impl SummaryActivity {
    pub(super) fn total(&self) -> usize {
        self.replies + self.thoughts + self.tools
    }
}

pub(super) fn collect_summary_activity(items: &[AgentItem]) -> SummaryActivity {
    let mut activity = SummaryActivity::default();
    for item in items {
        match item {
            AgentItem::Assistant { .. } => activity.replies += 1,
            AgentItem::Reasoning { .. } => activity.thoughts += 1,
            AgentItem::Tool { duration_ms, .. } => {
                activity.tools += 1;
                activity.duration_ms += duration_ms.unwrap_or(0);
            }
            _ => {}
        }
    }
    activity
}

fn format_activity_duration(duration_ms: u64) -> String {
    if duration_ms == 0 {
        "—".to_owned()
    } else if duration_ms < 1000 {
        format!("{duration_ms}ms")
    } else {
        format!("{:.1}s", duration_ms as f64 / 1000.0)
    }
}

fn activity_value_label(count: usize, extra: Option<&str>) -> String {
    match extra {
        Some(extra) => format!("{count} 次 · {extra}"),
        None => count.to_string(),
    }
}

fn activity_section(activity: SummaryActivity) -> El {
    let rows: [(&str, &str, &Icon, usize, Option<String>); 3] = [
        (
            "ai-summary-activity-replies",
            "回复",
            &ic::COMMENT,
            activity.replies,
            None,
        ),
        (
            "ai-summary-activity-thoughts",
            "思考",
            &ic::OUTLINE_BRAIN,
            activity.thoughts,
            None,
        ),
        (
            "ai-summary-activity-tools",
            "工具调用",
            &ic::TERMINAL,
            activity.tools,
            (activity.duration_ms > 0).then(|| format_activity_duration(activity.duration_ms)),
        ),
    ];
    let mut body = summary_card_body("ai-summary-activity-body");
    for (key, label, icon_def, count, extra) in rows {
        let entry = row()
            .key(key)
            .w_full()
            .min_h(28.0)
            .px(6.0)
            .py(2.0)
            .gap(6.0)
            .center_y()
            .child(icon(icon_def, 12.0).color(if count > 0 {
                text_mid()
            } else {
                text_low().alpha(0.5)
            }))
            .child(
                text(label)
                    .font(ui(8.8, 500.0))
                    .color(if count > 0 { text_hi() } else { text_mid() })
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            );
        let value = activity_value_label(count, extra.as_deref());
        body = body.child(entry.child(text(value).font(mono(7.8)).color(if count > 0 {
            text_mid()
        } else {
            text_low().alpha(0.6)
        })));
    }
    col()
        .key("ai-summary-activity")
        .w_full()
        .gap(4.0)
        .child(
            row()
                .key("ai-summary-activity-heading")
                .w_full()
                .h(24.0)
                .px(4.0)
                .gap(5.0)
                .center_y()
                .child(
                    text("对话活动")
                        .font(ui(8.8, 600.0))
                        .color(text_low())
                        .grow(1.0),
                )
                .child(section_count_badge(activity.total())),
        )
        .child(body)
}

fn summary_goal_visible(goal: &AgentGoal) -> bool {
    !goal.objective.trim().is_empty()
}

fn summary_goal(s: &App) -> Option<&AgentGoal> {
    if super::ai_mode::goal_clear_pending_for_active(s) {
        return None;
    }
    s.agent_goal
        .as_ref()
        .filter(|goal| summary_goal_visible(goal))
}

fn summary_overview_mode(
    conversation_mode: &str,
    selected_mode: &str,
    goal_active: bool,
) -> String {
    let stored = if conversation_mode.trim().is_empty() {
        selected_mode
    } else {
        conversation_mode
    };
    effective_agent_mode_for(stored, goal_active)
}

fn mode_badge(name: &str) -> El {
    let color = agent_mode_color(name);
    row()
        .gap(3.0)
        .center_y()
        .px(5.0)
        .py(1.5)
        .radius(4.0)
        .fill(color.alpha(0.12))
        .child(icon(agent_mode_icon(name), 9.5).color(color))
        .child(
            text(agent_mode_label(name))
                .font(ui(8.0, 560.0))
                .color(color),
        )
}

fn goal_section(goal: &AgentGoal) -> El {
    let status = goal.status;
    let accent = goal_status_color(status);
    let mut body = summary_card_body("ai-summary-goal-body")
        .padding(8.0)
        .gap(6.0)
        .child(
            row()
                .key("ai-summary-goal-status")
                .w_full()
                .min_w(0.0)
                .gap(5.0)
                .center_y()
                .child(icon(&own::GOAL, 10.5).color(accent))
                .child(badge_el(status.label(), accent))
                .child(el().grow(1.0))
                .child(
                    text(goal_updated_label(goal).unwrap_or_default())
                        .font(ui(7.8, 440.0))
                        .color(text_low()),
                ),
        )
        .child(
            text(goal.objective.trim().to_owned())
                .key("ai-summary-goal-objective")
                .font(ui(8.8, 500.0))
                .color(text_hi())
                .wrap(),
        );
    if let Some(reason) = goal
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
    {
        body = body.child(
            row()
                .key("ai-summary-goal-reason")
                .w_full()
                .min_w(0.0)
                .gap(5.0)
                .child(icon(&ic::INFO, 10.5).color(accent))
                .child(
                    text(reason.to_owned())
                        .font(ui(8.2, 440.0))
                        .color(text_mid())
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                ),
        );
    }
    summary_section(
        SummarySection {
            key: "ai-summary-goal",
            title: "目标",
            open_key: "ai-summary-goal-open",
            open_label: "查看目标",
            open_help: "收起摘要并展开会话里的目标面板",
            on_open: open_summary_goal,
        },
        1,
        None,
        body,
    )
}

fn open_summary_goal(s: &mut App, tx: &mut Tx) {
    s.agent_goal_dock_open = true;
    s.close_ai_summary(tx);
}

fn overview_card(s: &App, title: &str, workspace_name: &str, mode: &str) -> El {
    let phase_accent = phase_color(&s.agent_phase);
    let phase = phase_label(&s.agent_phase);
    let model = model_label(s);
    let mut card = col()
        .key("ai-summary-overview")
        .w_full()
        .padding(9.0)
        .gap(5.0)
        .radius(8.0)
        .fill(Color::WHITE.alpha(0.035))
        .border(0.75, line())
        .child(text(title).font(ui(10.4, 600.0)).color(text_hi()).wrap())
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(workspace_name)
                        .font(ui(8.4, 450.0))
                        .color(text_low())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(mode_badge(mode)),
        )
        .child({
            let mut row = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(el().size(6.0, 6.0).radius(3.0).fill(phase_accent))
                .child(text(phase).font(ui(8.4, 480.0)).color(text_low()))
                .child(text("·").font(ui(8.4, 430.0)).color(text_low()));
            if let Some(brand) = selected_model_brand_el(s, 11.0, text_low()) {
                row = row.child(brand);
            }
            row.child(
                text(model)
                    .font(ui(8.4, 450.0))
                    .color(text_low())
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
        });
    if let Some(line) = summary_usage_line(s) {
        card = card.child(text(line).font(mono(7.8)).color(text_low()).truncate());
    }
    card
}

fn section_count_badge(count: usize) -> El {
    text(count.to_string())
        .font(mono(7.4))
        .color(text_low())
        .px(4.0)
        .py(1.0)
        .radius(4.0)
        .fill(Color::WHITE.alpha(0.055))
}

struct SummarySection {
    key: &'static str,
    title: &'static str,
    open_key: &'static str,
    open_label: &'static str,
    open_help: &'static str,
    on_open: fn(&mut App, &mut Tx),
}

fn summary_section(section: SummarySection, count: usize, extra: Option<String>, body: El) -> El {
    let SummarySection {
        key,
        title,
        open_key,
        open_label,
        open_help,
        on_open,
    } = section;
    let mut header = row()
        .key(open_key)
        .w_full()
        .h(24.0)
        .px(4.0)
        .gap(5.0)
        .center_y()
        .radius(4.0)
        .hover_fill(Color::WHITE.alpha(0.055))
        .press_fill(Color::WHITE.alpha(0.085))
        .press_scale(0.99)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(open_label)
        .help(open_help)
        .on_press(on_open)
        .child(text(title).font(ui(8.8, 600.0)).color(text_low()))
        .child(section_count_badge(count));
    if let Some(extra) = extra {
        header = header.child(
            text(extra)
                .font(mono(7.2))
                .color(text_low())
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    }
    header = header
        .child(el().grow(1.0))
        .child(icon(&ic::CHEVRON_RIGHT, 10.0).color(text_low().alpha(0.8)));
    col().key(key).w_full().gap(4.0).child(header).child(body)
}

fn summary_card_body(key: &'static str) -> El {
    col()
        .key(key)
        .w_full()
        .padding(4.0)
        .gap(1.0)
        .radius(8.0)
        .fill(Color::WHITE.alpha(0.035))
        .border(0.75, line())
}

fn summary_hint(text_value: &'static str, key: &'static str) -> El {
    text(text_value)
        .key(key)
        .font(ui(8.6, 440.0))
        .color(text_low())
        .px(5.0)
        .py(6.0)
        .wrap()
}

fn open_summary_changes(s: &mut App, tx: &mut Tx) {
    s.open_ai_inspector(AiInspectorTab::Changes, tx);
}

fn open_summary_plan(s: &mut App, tx: &mut Tx) {
    s.open_ai_inspector(AiInspectorTab::Plan, tx);
}

fn open_summary_tasks(s: &mut App, tx: &mut Tx) {
    s.open_ai_inspector(AiInspectorTab::Tasks, tx);
}

fn open_summary_context(s: &mut App, tx: &mut Tx) {
    s.open_ai_inspector(AiInspectorTab::Context, tx);
}

fn outputs_section(_s: &App, outputs: &[SummaryOutput]) -> El {
    let added: usize = outputs.iter().map(|output| output.added).sum();
    let removed: usize = outputs.iter().map(|output| output.removed).sum();
    let extra = (!outputs.is_empty()).then(|| format!("+{added} −{removed}"));
    let mut body = summary_card_body("ai-summary-outputs-body");
    if outputs.is_empty() {
        body = body.child(summary_hint(
            "还没有文件产出，AI 修改工作区文件后会显示在这里。",
            "ai-summary-outputs-empty",
        ));
    } else {
        for (index, output) in outputs.iter().take(SUMMARY_OUTPUT_LIMIT).enumerate() {
            let review_id = output.review_id.clone();
            let relative_path = output.relative_path.clone();
            let detail = if output.directory.is_empty() {
                if output.created {
                    "新建文件".to_owned()
                } else {
                    "工作区文件".to_owned()
                }
            } else {
                output.directory.clone()
            };
            let help = format!("在检查器“变更”中查看 {}", output.relative_path.display());
            body = body.child(
                row()
                    .key(format!("ai-summary-output-{index}"))
                    .w_full()
                    .min_h(30.0)
                    .px(6.0)
                    .py(2.0)
                    .gap(6.0)
                    .center_y()
                    .radius(5.0)
                    .hover_fill(Color::WHITE.alpha(0.055))
                    .press_fill(Color::WHITE.alpha(0.085))
                    .press_scale(0.99)
                    .focusable(true)
                    .focus_fill(Color::WHITE.alpha(0.06))
                    .no_focus_ring()
                    .role("button")
                    .label(format!("查看变更 {}", output.name))
                    .help(help)
                    .on_press(move |s: &mut App, tx: &mut Tx| {
                        s.select_change_review_file(review_id.clone(), relative_path.clone(), tx);
                    })
                    .child(icon(&ic::FILE_DOCUMENT, 12.0).color(if output.created {
                        green()
                    } else {
                        text_low()
                    }))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(0.0)
                            .child(
                                text(output.name.clone())
                                    .font(ui(8.8, 520.0))
                                    .color(text_hi())
                                    .truncate(),
                            )
                            .child(text(detail).font(mono(7.0)).color(text_low()).truncate()),
                    )
                    .child(
                        text(format!("+{}", output.added))
                            .font(mono(7.4))
                            .color(green()),
                    )
                    .child(
                        text(format!("−{}", output.removed))
                            .font(mono(7.4))
                            .color(red()),
                    ),
            );
        }
        if outputs.len() > SUMMARY_OUTPUT_LIMIT {
            body = body.child(
                text(format!(
                    "还有 {} 个文件，在检查器“变更”中查看全部",
                    outputs.len() - SUMMARY_OUTPUT_LIMIT
                ))
                .font(ui(8.2, 440.0))
                .color(text_low())
                .px(6.0)
                .py(4.0)
                .wrap(),
            );
        }
    }
    summary_section(
        SummarySection {
            key: "ai-summary-outputs",
            title: "输出内容",
            open_key: "ai-summary-outputs-open",
            open_label: "查看输出内容",
            open_help: "在检查器“变更”中审阅 AI 修改过的文件",
            on_open: open_summary_changes,
        },
        outputs.len(),
        extra,
        body,
    )
}

fn plan_section(s: &App, done: usize, total: usize) -> El {
    let plan_file = latest_plan_written_file(s);
    let mut body = summary_card_body("ai-summary-plan-body")
        .padding(8.0)
        .gap(6.0);
    if total > 0 {
        let mut bar = row()
            .key("ai-summary-plan-progress")
            .w_full()
            .h(5.0)
            .radius(2.5)
            .gap(2.0)
            .fill(Color::WHITE.alpha(0.06));
        if done > 0 {
            bar = bar.child(el().h(5.0).radius(2.5).fill(green()).grow(done as f32));
        }
        if total > done {
            bar = bar.child(
                el().h(5.0)
                    .radius(2.5)
                    .fill(Color::WHITE.alpha(0.06))
                    .grow((total - done) as f32),
            );
        }
        body = body
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(
                        text(format!("{done} / {total} 完成"))
                            .font(mono(7.8))
                            .color(if done >= total { green() } else { text_mid() }),
                    )
                    .child(el().grow(1.0)),
            )
            .child(bar)
            .child(
                text(todo_current_text(&s.agent_todos))
                    .font(ui(8.8, 520.0))
                    .color(text_hi())
                    .wrap(),
            );
    } else if let Some(path) = plan_file {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| path.display().to_string());
        body = body
            .child(
                text(format!("计划文件 · {name}"))
                    .font(ui(8.8, 520.0))
                    .color(text_hi())
                    .truncate(),
            )
            .child(
                text("服务端尚未提交 todowrite 任务列表")
                    .font(ui(8.2, 430.0))
                    .color(text_low())
                    .wrap(),
            );
    } else {
        body = body.child(summary_hint(
            "还没有任务计划。AI 通过 todowrite 提交计划后会显示在这里。",
            "ai-summary-plan-empty",
        ));
    }
    summary_section(
        SummarySection {
            key: "ai-summary-plan",
            title: "计划",
            open_key: "ai-summary-plan-open",
            open_label: "查看任务计划",
            open_help: "在检查器“计划”中查看完整任务列表",
            on_open: open_summary_plan,
        },
        total,
        (total > 0).then(|| format!("{done}/{total} 完成")),
        body,
    )
}

fn task_state_color(state: &BackgroundTaskState) -> Color {
    match state {
        BackgroundTaskState::Running | BackgroundTaskState::Pending => blue_soft(),
        BackgroundTaskState::Attention | BackgroundTaskState::Cancelling => amber(),
        BackgroundTaskState::Completed => green(),
        BackgroundTaskState::Failed => red(),
        BackgroundTaskState::Cancelled => text_low(),
    }
}

fn tasks_section(_s: &App, tasks: &[BackgroundTaskRow]) -> El {
    let summary = background_task_summary(tasks);
    let mut body = summary_card_body("ai-summary-tasks-body");
    if tasks.is_empty() {
        body = body.child(summary_hint(
            "没有后台进程。AI 启动后台子任务后会显示在这里。",
            "ai-summary-tasks-empty",
        ));
    } else {
        for task in tasks.iter().take(SUMMARY_TASK_LIMIT) {
            let color = task_state_color(&task.state);
            let item_index = task.item_index;
            body = body.child(
                row()
                    .key(format!("ai-summary-task-{item_index}"))
                    .w_full()
                    .min_h(28.0)
                    .px(6.0)
                    .py(2.0)
                    .gap(6.0)
                    .center_y()
                    .radius(5.0)
                    .hover_fill(Color::WHITE.alpha(0.055))
                    .press_fill(Color::WHITE.alpha(0.085))
                    .press_scale(0.99)
                    .focusable(true)
                    .focus_fill(Color::WHITE.alpha(0.06))
                    .no_focus_ring()
                    .role("button")
                    .label(format!("查看后台任务 {}", task.label))
                    .help("在检查器“任务”中查看这个后台子任务")
                    .on_press(move |s: &mut App, tx: &mut Tx| s.open_agent_task(item_index, tx))
                    .child(el().size(6.0, 6.0).radius(3.0).fill(color))
                    .child(
                        text(task.label.clone())
                            .font(ui(8.8, 500.0))
                            .color(text_hi())
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate(),
                    )
                    .child(text(task.state.label()).font(ui(8.0, 480.0)).color(color)),
            );
        }
        if tasks.len() > SUMMARY_TASK_LIMIT {
            body = body.child(
                text(format!(
                    "还有 {} 个后台进程，在检查器“任务”中查看全部",
                    tasks.len() - SUMMARY_TASK_LIMIT
                ))
                .font(ui(8.2, 440.0))
                .color(text_low())
                .px(6.0)
                .py(4.0)
                .wrap(),
            );
        }
    }
    summary_section(
        SummarySection {
            key: "ai-summary-tasks",
            title: "后台进程",
            open_key: "ai-summary-tasks-open",
            open_label: "查看后台进程",
            open_help: "在检查器“任务”中查看后台子任务与输出",
            on_open: open_summary_tasks,
        },
        tasks.len(),
        (!tasks.is_empty()).then(|| summary.compact_status_text()),
        body,
    )
}

fn open_summary_source(s: &mut App, kind: SummarySourceKind, tx: &mut Tx) {
    match kind {
        SummarySourceKind::Context | SummarySourceKind::Quotes => {
            s.open_ai_inspector(AiInspectorTab::Context, tx)
        }
        SummarySourceKind::Memory => s.open_ai_memory_popover(tx),
        SummarySourceKind::Rules => s.open_ai_project_rules_popover(tx),
        SummarySourceKind::Skills => s.open_ai_skills_popover(tx),
    }
}

fn sources_section(_s: &App, counts: &SummarySourceCounts) -> El {
    let rows = summary_source_rows(counts);
    let mut body = summary_card_body("ai-summary-sources-body");
    for source in rows {
        let count = source.count;
        let kind = source.kind;
        let accent = kind.accent();
        body = body.child(
            row()
                .key(format!("ai-summary-source-{}", kind.key()))
                .w_full()
                .min_h(28.0)
                .px(6.0)
                .py(2.0)
                .gap(6.0)
                .center_y()
                .radius(5.0)
                .hover_fill(Color::WHITE.alpha(0.055))
                .press_fill(Color::WHITE.alpha(0.085))
                .press_scale(0.99)
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.06))
                .no_focus_ring()
                .role("button")
                .label(format!("{} {count}", source.label))
                .help("查看或管理这一项来源")
                .on_press(move |s: &mut App, tx: &mut Tx| open_summary_source(s, kind, tx))
                .child(icon(kind.icon(), 12.0).color(if count > 0 {
                    accent
                } else {
                    text_low().alpha(0.6)
                }))
                .child(
                    text(source.label)
                        .font(ui(8.8, 500.0))
                        .color(if count > 0 { text_hi() } else { text_mid() })
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(text(count.to_string()).font(mono(7.8)).color(if count > 0 {
                    text_mid()
                } else {
                    text_low().alpha(0.6)
                })),
        );
    }
    summary_section(
        SummarySection {
            key: "ai-summary-sources",
            title: "来源",
            open_key: "ai-summary-sources-open",
            open_label: "查看上下文来源",
            open_help: "在检查器“上下文”中查看随消息发送的文件、引用与规则",
            on_open: open_summary_context,
        },
        counts.total(),
        None,
        body,
    )
}

fn compaction_section(index: usize, summary: &str, running: bool) -> El {
    let preview = single_line_preview(summary, SUMMARY_COMPACTION_PREVIEW_CHARS);
    let accent = if running { blue_soft() } else { text_low() };
    col()
        .key("ai-summary-compaction")
        .w_full()
        .gap(4.0)
        .child(
            row()
                .key("ai-summary-compaction-heading")
                .w_full()
                .h(24.0)
                .px(4.0)
                .gap(5.0)
                .center_y()
                .child(
                    text("会话压缩摘要")
                        .font(ui(8.8, 600.0))
                        .color(text_low())
                        .grow(1.0),
                )
                .child(badge_el(if running { "压缩中" } else { "已保留" }, accent)),
        )
        .child(
            row()
                .key("ai-summary-compaction-open")
                .w_full()
                .padding(8.0)
                .gap(7.0)
                .radius(8.0)
                .fill(Color::WHITE.alpha(0.035))
                .border(0.75, line())
                .hover_fill(Color::WHITE.alpha(0.06))
                .press_fill(Color::WHITE.alpha(0.09))
                .press_scale(0.995)
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.06))
                .no_focus_ring()
                .role("button")
                .label("在对话中查看完整摘要")
                .help("展开对话中的压缩摘要并滚动定位")
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    if let Some(AgentItem::Compaction { expanded, .. }) =
                        s.agent_items.get_mut(index)
                    {
                        *expanded = true;
                        s.sync_active_conversation(true);
                    }
                    tx.scroll_into_view_in("ai-messages", format!("ai-item-{index}"));
                    tx.animated();
                })
                .child(icon(&ic::COLLAPSE, 12.0).color(accent))
                .child(text(preview).font(ui(8.6, 450.0)).color(text_mid()).wrap()),
        )
}

fn summary_action_button(
    key: &'static str,
    icon_def: &'static Icon,
    label: &'static str,
    visible_label: &'static str,
    help: &'static str,
    ready: bool,
    on_press: fn(&mut App, &mut Tx),
) -> El {
    let color = if ready {
        text_mid()
    } else {
        text_low().alpha(0.45)
    };
    let mut button = row()
        .key(key)
        .h(26.0)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .justify_center()
        .radius(6.0)
        .fill(Color::WHITE.alpha(0.045))
        .hover_fill(if ready {
            Color::WHITE.alpha(0.085)
        } else {
            Color::WHITE.alpha(0.045)
        })
        .press_fill(if ready {
            Color::WHITE.alpha(0.12)
        } else {
            Color::WHITE.alpha(0.045)
        })
        .focusable(ready)
        .disabled(!ready)
        .role("button")
        .label(label)
        .help(help)
        .on_press(on_press)
        .child(icon(icon_def, 12.0).color(color));
    if ready {
        button = button.press_scale(0.97).press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        );
    }
    button.child(text(visible_label).font(ui(8.4, 520.0)).color(color))
}

fn summary_actions(s: &App) -> El {
    let ready = !s.agent_items.is_empty() || !s.agent_todos.is_empty();
    let copied = ai_copy_flash_active(
        s.ai_copy_flash.as_ref(),
        "ai-summary-copy-md",
        Instant::now(),
    );
    row()
        .key("ai-summary-actions")
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(6.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], line())
        .child(summary_action_button(
            "ai-summary-export",
            &ic::FILE_DOCUMENT,
            "导出 Markdown",
            "导出",
            "把当前对话写入工作区 .deveco/exports，并在编辑器 Markdown 实时预览中打开",
            ready,
            App::export_active_conversation_markdown,
        ))
        .child(summary_action_button(
            "ai-summary-copy-md",
            if copied { &ic::CHECK } else { &ic::COPY },
            if copied {
                "已复制 Markdown"
            } else {
                "复制 Markdown"
            },
            if copied { "已复制" } else { "复制" },
            if copied {
                "已把当前对话的消息、工具记录与计划复制为 Markdown"
            } else {
                "把当前对话的消息、工具记录与计划复制为 Markdown"
            },
            ready,
            App::copy_active_conversation_markdown,
        ))
}

#[cfg(test)]
mod tests {
    use super::super::agent_changes::ReviewDecision;
    use super::super::agent_changes::ReviewedFile;
    use super::*;
    use deveco_agent::AgentGoalStatus;
    use deveco_core::ReviewDiff;

    fn reviewed_file(path: &str, added: usize, removed: usize, created: bool) -> ReviewedFile {
        ReviewedFile {
            relative_path: PathBuf::from(path),
            before: (!created).then(|| "before".to_owned()),
            after: Some("after".to_owned()),
            diff: ReviewDiff {
                added,
                removed,
                ..ReviewDiff::default()
            },
            decision: ReviewDecision::Pending,
            hunk_decisions: Vec::new(),
        }
    }

    fn review(id: &str, files: Vec<ReviewedFile>) -> ChangeReview {
        ChangeReview {
            id: id.to_owned(),
            conversation_id: Some("conv-1".to_owned()),
            workspace_root: PathBuf::from("/tmp/workspace"),
            files,
            complete: true,
            anchor_item_count: 0,
        }
    }

    #[test]
    fn summary_outputs_keep_newest_review_entry_per_path() {
        let newest = review(
            "r2",
            vec![
                reviewed_file("src/main.rs", 4, 1, false),
                reviewed_file("src/new.rs", 9, 0, true),
            ],
        );
        let older = review(
            "r1",
            vec![
                reviewed_file("src/main.rs", 30, 30, false),
                reviewed_file("README.md", 2, 0, false),
            ],
        );
        let active = vec![(0usize, &newest), (1usize, &older)];
        let outputs = collect_summary_outputs(&active);
        assert_eq!(
            outputs
                .iter()
                .map(|output| (
                    output.review_id.as_str(),
                    output.name.as_str(),
                    output.directory.as_str(),
                    output.added,
                    output.removed,
                    output.created,
                ))
                .collect::<Vec<_>>(),
            vec![
                ("r2", "main.rs", "src", 4, 1, false),
                ("r2", "new.rs", "src", 9, 0, true),
                ("r1", "README.md", "", 2, 0, false),
            ]
        );
    }

    #[test]
    fn summary_outputs_tolerate_root_level_files() {
        let root_level = review("r1", vec![reviewed_file("main.rs", 1, 0, true)]);
        let outputs = collect_summary_outputs(&[(0, &root_level)]);
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].name, "main.rs");
        assert!(outputs[0].directory.is_empty());
        assert!(outputs[0].created);
        assert!(collect_summary_outputs(&[]).is_empty());
    }

    #[test]
    fn summary_source_rows_report_each_source_count() {
        let counts = SummarySourceCounts {
            context: 2,
            quotes: 1,
            memory: 3,
            rules: 1,
            skills: 0,
        };
        assert_eq!(counts.total(), 7);
        let rows = summary_source_rows(&counts);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].label, "上下文附件");
        assert_eq!(rows[0].count, 2);
        assert_eq!(rows[1].label, "引用消息");
        assert_eq!(rows[1].count, 1);
        assert_eq!(rows[2].label, "工作区记忆");
        assert_eq!(rows[2].count, 3);
        assert_eq!(rows[3].label, "项目规则");
        assert_eq!(rows[3].count, 1);
        assert_eq!(rows[4].label, "本地技能");
        assert_eq!(rows[4].count, 0);
        assert_eq!(SummarySourceKind::Context.key(), "context");
        assert_eq!(SummarySourceKind::Skills.key(), "skills");
    }

    #[test]
    fn summary_usage_line_includes_percent_and_limit_when_known() {
        assert_eq!(
            format_summary_usage(12_400, Some(12), Some(100_000)),
            "上下文 12.4k · 12% / 100k"
        );
        assert_eq!(format_summary_usage(12_400, None, None), "上下文 12.4k");
        assert_eq!(
            format_summary_usage(0, Some(0), Some(100_000)),
            "上下文 0 · 0% / 100k"
        );
    }

    #[test]
    fn summary_activity_counts_messages_reasoning_tools_and_duration() {
        let items = vec![
            AgentItem::User {
                text: "检查构建配置".to_owned(),
                context: Vec::new(),
                message_id: None,
                images: Vec::new(),
            },
            AgentItem::Reasoning {
                text: "先看 workspace".to_owned(),
                streaming: false,
            },
            AgentItem::Tool {
                name: "read".to_owned(),
                status: "completed".to_owned(),
                title: "读取 src/index.ts".to_owned(),
                detail: None,
                command: None,
                subtask: None,
                duration_ms: Some(1200),
            },
            AgentItem::Tool {
                name: "grep".to_owned(),
                status: "completed".to_owned(),
                title: "搜索 SettingsToolbar".to_owned(),
                detail: None,
                command: None,
                subtask: None,
                duration_ms: None,
            },
            AgentItem::Assistant {
                text: "已经检查完毕。".to_owned(),
                streaming: false,
            },
        ];
        let activity = collect_summary_activity(&items);
        assert_eq!(activity.replies, 1);
        assert_eq!(activity.thoughts, 1);
        assert_eq!(activity.tools, 2);
        assert_eq!(activity.duration_ms, 1200);
        assert_eq!(activity.total(), 4);
        assert_eq!(format_activity_duration(0), "—");
        assert_eq!(format_activity_duration(420), "420ms");
        assert_eq!(format_activity_duration(1250), "1.2s");
        assert_eq!(activity_value_label(3, None), "3");
        assert_eq!(
            activity_value_label(6, Some(&format_activity_duration(175))),
            "6 次 · 175ms"
        );
        assert_eq!(collect_summary_activity(&[]).total(), 0);
    }

    #[test]
    fn summary_overview_mode_follows_active_goal_and_selected_mode() {
        assert_eq!(summary_overview_mode("build", "plan", true), "goal");
        assert_eq!(summary_overview_mode("", "build", true), "goal");
        assert_eq!(summary_overview_mode("plan", "build", true), "plan");
        assert_eq!(summary_overview_mode("ask", "build", true), "ask");
        assert_eq!(summary_overview_mode("", "plan", false), "plan");
        assert_eq!(summary_overview_mode("build", "plan", false), "build");
        assert_eq!(summary_overview_mode("ask", "build", false), "ask");
        assert_eq!(summary_overview_mode("", "build", false), "build");
        assert_eq!(summary_overview_mode("goal", "build", false), "goal");
    }

    #[test]
    fn summary_goal_section_requires_a_non_empty_objective() {
        let mut goal = AgentGoal {
            objective: "   ".to_owned(),
            status: AgentGoalStatus::Active,
            reason: None,
            command: None,
            created_at: 0,
            updated_at: 0,
        };
        assert!(!summary_goal_visible(&goal));
        goal.objective = "补齐回归测试并全部通过".to_owned();
        assert!(summary_goal_visible(&goal));
    }
}
