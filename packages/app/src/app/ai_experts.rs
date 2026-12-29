use deveco_agent::AgentSubagent;
use rune::{Color, El, Icon, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, TextInput};
use rune_theme_opencode::icons as ic;

use super::pages::{self, PageHeader};
use super::{App, WorkspaceMode, blue_soft, text_hi, text_low, text_mid, theme, ui};

const EXPERT_CARD_PADDING: f32 = 11.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ExpertRole {
    pub(super) name: &'static str,
    pub(super) description: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ExpertTeam {
    pub(super) id: &'static str,
    pub(super) name: &'static str,
    pub(super) description: &'static str,
    pub(super) roles: &'static [ExpertRole],
}

const SOFTWARE_TEAM_ROLES: &[ExpertRole] = &[
    ExpertRole {
        name: "项目经理",
        description: "明确目标、拆解任务、协调成员并汇总交付结果。",
    },
    ExpertRole {
        name: "调研员",
        description: "调研代码与技术方案，分析环境和依赖，提供结论与建议。",
    },
    ExpertRole {
        name: "全栈工程师",
        description: "负责功能开发和问题修复，完成自测并配合验收。",
    },
    ExpertRole {
        name: "测试工程师",
        description: "验证功能和用户流程，发现问题并提供复现步骤与测试结果。",
    },
    ExpertRole {
        name: "代码审查员",
        description: "审查代码质量、安全性和回归风险，给出具体问题与修改建议。",
    },
];

pub(super) const BUILTIN_EXPERT_TEAMS: &[ExpertTeam] = &[ExpertTeam {
    id: "software-team",
    name: "软件开发专家团",
    description: "由项目经理协调调研、全栈开发、质量验证和独立代码审查，完成从需求澄清到验收的软件开发工作。",
    roles: SOFTWARE_TEAM_ROLES,
}];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExpertKind {
    Team,
    Subagent,
}

impl ExpertKind {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Team => "专家团",
            Self::Subagent => "子 Agent",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExpertEntry {
    pub(super) id: String,
    pub(super) kind: ExpertKind,
    pub(super) name: String,
    pub(super) description: String,
    pub(super) roles: Vec<ExpertRole>,
    pub(super) prompt: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ExpertFilter {
    #[default]
    All,
    Team,
    Subagent,
}

impl ExpertFilter {
    pub(super) const ALL: [Self; 3] = [Self::All, Self::Team, Self::Subagent];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Team => "team",
            Self::Subagent => "subagent",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Team => "专家团",
            Self::Subagent => "子 Agent",
        }
    }

    pub(super) fn help(self) -> &'static str {
        match self {
            Self::All => "显示全部专家团与服务端子 Agent",
            Self::Team => "只显示协作专家团",
            Self::Subagent => "只显示 deveco-code 服务提供的子 Agent",
        }
    }

    pub(super) fn matches(self, entry: &ExpertEntry) -> bool {
        match self {
            Self::All => true,
            Self::Team => entry.kind == ExpertKind::Team,
            Self::Subagent => entry.kind == ExpertKind::Subagent,
        }
    }
}

pub(super) fn team_prompt(team: &ExpertTeam) -> String {
    let names = team
        .roles
        .iter()
        .map(|role| role.name)
        .collect::<Vec<_>>()
        .join("、");
    format!(
        "请以「{}」的方式协作完成下面的任务。先明确目标、约束与验收标准，再按需安排{}分工协作，并汇总可验证的结果。\n\n任务：",
        team.name, names
    )
}

pub(super) fn collect_expert_entries(subagents: &[AgentSubagent]) -> Vec<ExpertEntry> {
    let mut entries = Vec::with_capacity(BUILTIN_EXPERT_TEAMS.len() + subagents.len());
    for team in BUILTIN_EXPERT_TEAMS {
        entries.push(ExpertEntry {
            id: format!("team:{}", team.id),
            kind: ExpertKind::Team,
            name: team.name.to_owned(),
            description: team.description.to_owned(),
            roles: team.roles.to_vec(),
            prompt: Some(team_prompt(team)),
        });
    }
    for agent in subagents {
        let name = agent.name.trim();
        if name.is_empty() {
            continue;
        }
        let id = format!("agent:{name}");
        if entries.iter().any(|entry| entry.id == id) {
            continue;
        }
        let description = agent.description.trim();
        entries.push(ExpertEntry {
            id,
            kind: ExpertKind::Subagent,
            name: name.to_owned(),
            description: if description.is_empty() {
                "服务端提供的子 Agent，可在对话中用 @ 委派任务。".to_owned()
            } else {
                description.to_owned()
            },
            roles: Vec::new(),
            prompt: None,
        });
    }
    entries
}

fn expert_matches_query(entry: &ExpertEntry, query: &str) -> bool {
    let tokens = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>();
    if tokens.is_empty() {
        return true;
    }
    let mut haystack = format!("{} {}", entry.name, entry.description).to_lowercase();
    for role in &entry.roles {
        haystack.push(' ');
        haystack.push_str(role.name);
        haystack.push(' ');
        haystack.push_str(role.description);
    }
    tokens.iter().all(|token| haystack.contains(token))
}

pub(super) fn filtered_expert_entries<'a>(
    entries: &'a [ExpertEntry],
    filter: ExpertFilter,
    query: &str,
) -> Vec<&'a ExpertEntry> {
    entries
        .iter()
        .filter(|entry| filter.matches(entry) && expert_matches_query(entry, query))
        .collect()
}

fn expert_accent(entry: &ExpertEntry) -> Color {
    match entry.kind {
        ExpertKind::Team => theme::brand_violet(),
        ExpertKind::Subagent => blue_soft(),
    }
}

fn expert_secondary_accent(entry: &ExpertEntry) -> Color {
    match entry.kind {
        ExpertKind::Team => theme::brand_cyan(),
        ExpertKind::Subagent => theme::brand_mint(),
    }
}

fn expert_kind_color(kind: ExpertKind) -> Color {
    match kind {
        ExpertKind::Team => theme::brand_violet(),
        ExpertKind::Subagent => blue_soft(),
    }
}

fn expert_icon(kind: ExpertKind) -> &'static Icon {
    match kind {
        ExpertKind::Team => &ic::OUTLINE_BRAIN,
        ExpertKind::Subagent => &ic::CUBE,
    }
}

fn expert_card_key(entry: &ExpertEntry) -> String {
    let mut key = String::new();
    for ch in entry.id.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            key.push(ch);
        } else {
            key.push('-');
        }
    }
    key
}

pub(super) fn append_mention_to_composer(edit: &mut TextEdit, name: &str) -> bool {
    let mention = format!("@{name}");
    if has_mention(&edit.text, &mention) {
        return false;
    }
    let trimmed = edit.text.trim_end();
    let next = if trimmed.is_empty() {
        format!("{mention} ")
    } else {
        format!("{trimmed} {mention} ")
    };
    edit.replace_text(&next);
    true
}

pub(super) fn append_prompt_to_composer(edit: &mut TextEdit, prompt: &str) -> bool {
    if edit.text.contains(prompt.trim()) {
        return false;
    }
    let trimmed = edit.text.trim_end();
    let next = if trimmed.is_empty() {
        prompt.to_owned()
    } else {
        format!("{trimmed}\n\n{prompt}")
    };
    edit.replace_text(&next);
    true
}

fn has_mention(text: &str, mention: &str) -> bool {
    text.match_indices(mention).any(|(index, _)| {
        let before = text[..index].chars().next_back();
        let after = text[index + mention.len()..].chars().next();
        let start_ok = before.is_none_or(|ch| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '(' | '[' | '{' | '"' | '\'' | ':' | '：' | '，' | '、' | '（' | '【'
                )
        });
        let end_ok = after.is_none_or(|ch| !ch.is_alphanumeric() && !matches!(ch, '_' | '-'));
        start_ok && end_ok
    })
}

impl App {
    pub(super) fn open_ai_experts_page(&mut self, tx: &mut Tx) {
        if self.ai_prompt_history.is_search_open() {
            self.cancel_ai_prompt_history_search(tx);
        }
        self.close_ai_prompt_reference_popovers();
        self.close_feature_pages();
        self.settings_open = false;
        self.ai_experts_search.replace_text("");
        self.ai_experts_filter = ExpertFilter::All;
        self.ai_experts_open = true;
        tx.animated();
    }

    pub(super) fn close_ai_experts_page_state(&mut self) {
        self.ai_experts_open = false;
        self.ai_experts_search.replace_text("");
        self.ai_experts_filter = ExpertFilter::All;
    }

    pub(super) fn set_ai_experts_filter(&mut self, filter: ExpertFilter) {
        self.ai_experts_filter = filter;
    }

    pub(super) fn summon_expert(&mut self, id: &str, tx: &mut Tx) {
        let entries = collect_expert_entries(&self.agent_subagents);
        let Some(entry) = entries.into_iter().find(|entry| entry.id == id) else {
            return;
        };
        self.close_ai_experts_page_state();
        if self.workspace_mode != WorkspaceMode::Ai {
            self.enter_ai_mode(tx);
        } else {
            self.close_feature_pages();
            self.settings_open = false;
            self.workspace_mode = WorkspaceMode::Ai;
        }
        let message = match (entry.kind, entry.prompt.as_deref()) {
            (ExpertKind::Subagent, _) => {
                if append_mention_to_composer(&mut self.agent_prompt, &entry.name) {
                    format!("已召唤专家「{}」，补充任务描述后发送", entry.name)
                } else {
                    format!("输入框中已有专家「{}」，可直接补充任务描述", entry.name)
                }
            }
            (ExpertKind::Team, Some(prompt)) => {
                if append_prompt_to_composer(&mut self.agent_prompt, prompt) {
                    format!("已召唤专家团「{}」，在“任务：”后补充内容后发送", entry.name)
                } else {
                    format!("输入框中已有专家团「{}」的协作提示词", entry.name)
                }
            }
            (ExpertKind::Team, None) => return,
        };
        self.composer_undo = None;
        let end = self.agent_prompt.text.len();
        self.agent_prompt.set_selection(end, end);
        self.notice = Some(message);
        tx.focus("ai-prompt", true);
        tx.animated();
    }

    #[cfg(debug_assertions)]
    pub(super) fn install_debug_experts(&mut self, tx: &mut Tx) {
        self.agent_subagents = vec![
            AgentSubagent {
                name: "researcher".to_owned(),
                description: "调研代码与技术方案，分析环境和依赖，提供结论与建议。".to_owned(),
            },
            AgentSubagent {
                name: "frontend-engineer".to_owned(),
                description: "实现前端界面与交互细节，保持与设计稿一致并完成自测。".to_owned(),
            },
            AgentSubagent {
                name: "tester".to_owned(),
                description: "验证功能和用户流程，发现问题并提供复现步骤与测试结果。".to_owned(),
            },
            AgentSubagent {
                name: "reviewer".to_owned(),
                description: "审查代码质量、安全性和回归风险，给出具体问题与修改建议。".to_owned(),
            },
        ];
        self.workspace_mode = WorkspaceMode::Ai;
        self.sidebar_visible = true;
        self.open_ai_experts_page(tx);
    }
}

pub(super) fn experts_page(s: &App, k: &Kit) -> El {
    let entries = collect_expert_entries(&s.agent_subagents);
    let query = s.ai_experts_search.text.trim();
    let filtered = filtered_expert_entries(&entries, s.ai_experts_filter, query);
    let total = entries.len();
    let team_total = entries
        .iter()
        .filter(|entry| entry.kind == ExpertKind::Team)
        .count();
    let subagent_total = total.saturating_sub(team_total);
    let searching = !query.is_empty() || s.ai_experts_filter != ExpertFilter::All;
    let connected = s.agent_endpoint.is_some();
    let workspace_name = s.workspace.as_ref().map_or_else(
        || "未打开工作区".to_owned(),
        |workspace| workspace.snapshot().name.clone(),
    );
    let mut actions = Vec::new();
    if subagent_total == 0 && !connected {
        actions.push(
            Button::new("连接服务")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut App, _tx: &mut Tx| s.connect_agent())
                .build(k)
                .key("ai-experts-reconnect"),
        );
    }
    let header = PageHeader {
        key: "experts",
        icon: &ic::GRADUATION_CAP,
        accent: theme::brand_violet(),
        title: "专家".to_owned(),
        subtitle: format!("{workspace_name} · 把任务交给专家团或子 Agent，召唤后只填入输入框"),
        badge: Some((
            if subagent_total == 0 {
                format!("{team_total} 个专家团")
            } else {
                format!("{total} 个可选")
            },
            theme::brand_cyan(),
        )),
        back_key: "ai-experts-back",
        back_help: "返回对话（Esc）",
        on_back: |s: &mut App, tx: &mut Tx| {
            s.close_ai_experts_page_state();
            tx.focus("ai-prompt", true);
            tx.animated();
        },
        actions,
    };
    let search_bar = row().w_full().child(
        TextInput::new(&s.ai_experts_search)
            .label("搜索专家")
            .placeholder("搜索专家、专家团或角色，例如：调研、测试、审查…")
            .leading_icon(&ic::MAGNIFYING_GLASS)
            .leading_icon_size(13.0)
            .width(None)
            .clear_button()
            .clear_button_label("清除专家搜索")
            .on_action(|s: &mut App, tx: &mut Tx| {
                s.ai_experts_search.replace_text("");
                tx.focus("ai-experts-search-input", true);
                tx.animated();
            })
            .on_edit(|s: &mut App| &mut s.ai_experts_search)
            .on_change(|_s: &mut App, tx: &mut Tx| {
                tx.animated();
            })
            .build(k)
            .key("ai-experts-search-input"),
    );
    let filter_bar = row()
        .w_full()
        .gap(4.0)
        .center_y()
        .children(ExpertFilter::ALL.iter().map(|&filter| {
            let count = entries.iter().filter(|entry| filter.matches(entry)).count();
            expert_filter_chip(
                format!("{} {count}", filter.label()),
                s.ai_experts_filter == filter,
                filter,
            )
        }))
        .child(el().grow(1.0))
        .child(
            text(if searching {
                format!("显示 {} / {} 个专家选项", filtered.len(), total)
            } else {
                format!("{total} 个专家选项 · 点击立即召唤，不会自动发送")
            })
            .font(ui(8.8, 500.0))
            .color(text_low()),
        );
    let hint_card = pages::content_card().key("ai-experts-hint").child(
        row()
            .w_full()
            .min_w(0.0)
            .gap(9.0)
            .center_y()
            .child(
                el().size(26.0, 26.0)
                    .center()
                    .radius(8.0)
                    .fill(blue_soft().alpha(0.14))
                    .child(icon(&ic::OUTLINE_BRAIN, 13.0).color(blue_soft())),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(1.0)
                    .child(
                        text("专家团由多个角色协作，子 Agent 通过 @ 委派")
                            .font(ui(8.9, 560.0))
                            .color(text_hi()),
                    )
                    .child(
                        text("召唤内容只填入输入框，不会自动发送；在对话里输入 @ 也可以随时召唤子 Agent。")
                            .font(ui(8.2, 430.0))
                            .color(text_low())
                            .wrap(),
                    ),
            ),
    );
    let mut content = col()
        .key("ai-experts-content-column")
        .w_full()
        .min_w(0.0)
        .gap(10.0)
        .child(search_bar)
        .child(filter_bar)
        .child(hint_card);
    if entries.is_empty() {
        content = content.child(pages::empty_card(experts_empty_state()));
    } else if filtered.is_empty() {
        content = content.child(
            pages::content_card()
                .key("ai-experts-empty-card")
                .child(experts_no_matches_state(s.ai_experts_filter, query)),
        );
    } else {
        let mut grid = col().key("ai-experts-grid").w_full().min_w(0.0).gap(10.0);
        for (row_index, chunk) in filtered.chunks(2).enumerate() {
            let mut grid_row = row().w_full().min_w(0.0).gap(10.0).items_stretch();
            for (column_index, entry) in chunk.iter().enumerate() {
                grid_row = grid_row.child(expert_card(row_index * 2 + column_index, entry));
            }
            if chunk.len() == 1 {
                grid_row = grid_row.child(
                    el().grow(1.0)
                        .flex_basis(0.0)
                        .min_w(0.0)
                        .padding(EXPERT_CARD_PADDING),
                );
            }
            grid = grid.child(grid_row);
        }
        content = content.child(grid);
    }
    if subagent_total == 0 {
        content = content.child(subagents_empty_hint(connected));
    }
    pages::page_frame(header, content)
}

fn experts_empty_state() -> El {
    col()
        .key("ai-experts-empty")
        .w_full()
        .py(34.0)
        .gap(8.0)
        .items_center()
        .child(
            el().size(38.0, 38.0)
                .center()
                .radius(10.0)
                .fill(theme::brand_violet().alpha(0.12))
                .child(icon(&ic::GRADUATION_CAP, 18.0).color(theme::brand_violet())),
        )
        .child(
            text("暂无可召唤的专家")
                .font(ui(10.4, 600.0))
                .color(text_hi()),
        )
        .child(
            text("连接 deveco-code 服务后，会自动加载可委派的子 Agent。")
                .font(ui(8.8, 440.0))
                .color(text_low())
                .max_w(480.0)
                .wrap(),
        )
}

fn experts_no_matches_state(filter: ExpertFilter, query: &str) -> El {
    let hint = if query.is_empty() {
        match filter {
            ExpertFilter::Team => "当前还没有匹配的专家团".to_owned(),
            ExpertFilter::Subagent => {
                "还没有匹配的子 Agent；连接 deveco-code 服务后会自动加载".to_owned()
            }
            ExpertFilter::All => "没有匹配的专家".to_owned(),
        }
    } else {
        format!("没有找到与「{query}」匹配的专家，试试更短的关键词或切换到“全部”。")
    };
    row()
        .key("ai-experts-no-matches")
        .w_full()
        .min_h(48.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .child(icon(&ic::MAGNIFYING_GLASS, 14.0).color(text_low()))
        .child(text(hint).font(ui(9.0, 460.0)).color(text_low()))
}

fn subagents_empty_hint(connected: bool) -> El {
    pages::content_card()
        .key("ai-experts-subagents-empty")
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(9.0)
                .center_y()
                .child(icon(&ic::CUBE, 14.0).color(text_low()))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text("还没有加载到服务端子 Agent")
                                .font(ui(8.9, 550.0))
                                .color(text_hi()),
                        )
                        .child(
                            text(if connected {
                                "当前 deveco-code 服务没有提供子 Agent；你仍然可以使用上面的专家团。"
                            } else {
                                "连接 deveco-code 服务后会自动加载子 Agent；你仍然可以使用上面的专家团。"
                            })
                            .font(ui(8.2, 430.0))
                            .color(text_low()),
                        ),
                ),
        )
}

fn expert_filter_chip(label: String, active: bool, filter: ExpertFilter) -> El {
    row()
        .key(format!("ai-experts-filter-{}", filter.key()))
        .h(24.0)
        .px(7.0)
        .center_y()
        .radius(6.0)
        .fill(if active {
            blue_soft().alpha(0.16)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(Color::WHITE.alpha(0.06))
        .press_fill(Color::WHITE.alpha(0.09))
        .press_scale(0.96)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(label.clone())
        .help(filter.help())
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.set_ai_experts_filter(filter);
            tx.animated();
        })
        .child(
            text(label)
                .font(ui(8.0, if active { 620.0 } else { 480.0 }))
                .color(if active { blue_soft() } else { text_mid() }),
        )
}

fn expert_card(index: usize, entry: &ExpertEntry) -> El {
    let accent = expert_accent(entry);
    let secondary = expert_secondary_accent(entry);
    let kind_color = expert_kind_color(entry.kind);
    let kind_label = entry.kind.label();
    let id = entry.id.clone();
    let action_label = if entry.kind == ExpertKind::Team {
        "立即召唤专家团"
    } else {
        "立即召唤"
    };
    let mut body = col()
        .key(format!("ai-expert-card-{index}-{}", expert_card_key(entry)))
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .min_h(146.0)
        .padding(EXPERT_CARD_PADDING)
        .gap(8.0)
        .radius(14.0)
        .fill(Color::srgb(0x202226))
        .shadow(0.0, 8.0, Color::BLACK.alpha(0.18))
        .hover_fill(Color::srgb(0x252830))
        .press_fill(Color::srgb(0x282b34))
        .press_scale(0.995)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.04))
        .no_focus_ring()
        .role("button")
        .label(format!("召唤{kind_label}：{}", entry.name))
        .help(format!(
            "{}；点击后只填入输入框，不会自动发送",
            entry.description
        ))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.summon_expert(&id, tx);
        })
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .gap(9.0)
                .center_y()
                .child(
                    el().size(34.0, 34.0)
                        .center()
                        .radius(10.0)
                        .fill(accent.alpha(0.16))
                        .linear_gradient(
                            0.72,
                            [(0.0, accent.alpha(0.34)), (1.0, secondary.alpha(0.10))],
                        )
                        .shadow(0.0, 5.0, accent.alpha(0.20))
                        .child(icon(expert_icon(entry.kind), 16.0).color(accent)),
                )
                .child(
                    text(entry.name.clone())
                        .font(ui(10.0, 600.0))
                        .color(text_hi())
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(
                    text(kind_label)
                        .font(ui(7.8, 560.0))
                        .color(kind_color)
                        .px(5.0)
                        .py(1.5)
                        .radius(4.0)
                        .fill(kind_color.alpha(0.12)),
                ),
        )
        .child(
            text(entry.description.clone())
                .font(ui(8.8, 440.0))
                .color(text_mid())
                .max_lines(2)
                .wrap(),
        );
    if !entry.roles.is_empty() {
        let mut roles = row().w_full().min_w(0.0).gap(4.0).flex_wrap();
        for role in &entry.roles {
            roles = roles.child(
                text(role.name)
                    .font(ui(7.5, 520.0))
                    .color(text_mid())
                    .px(5.0)
                    .py(1.5)
                    .radius(4.0)
                    .fill(Color::WHITE.alpha(0.045))
                    .border(0.6, Color::WHITE.alpha(0.07))
                    .help(role.description),
            );
        }
        body = body.child(roles);
    }
    body = body.child(el().grow(1.0)).child(
        row()
            .w_full()
            .gap(5.0)
            .center_y()
            .child(
                text(action_label)
                    .font(ui(8.2, 560.0))
                    .color(accent)
                    .grow(1.0),
            )
            .child(text("仅填入输入框").font(ui(7.6, 430.0)).color(text_low()))
            .child(icon(&ic::ARROW_RIGHT, 11.0).color(accent)),
    );
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subagent(name: &str, description: &str) -> AgentSubagent {
        AgentSubagent {
            name: name.to_owned(),
            description: description.to_owned(),
        }
    }

    #[test]
    fn catalog_puts_builtin_teams_before_subagents_and_skips_duplicates() {
        let entries = collect_expert_entries(&[
            subagent("researcher", "调研代码与技术方案"),
            subagent("reviewer", "审查回归风险"),
            subagent("researcher", "重复条目"),
            subagent("  ", "空名称"),
        ]);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].kind, ExpertKind::Team);
        assert_eq!(entries[0].name, "软件开发专家团");
        assert_eq!(entries[1].kind, ExpertKind::Subagent);
        assert_eq!(entries[1].name, "researcher");
        assert_eq!(entries[2].name, "reviewer");
        assert_eq!(entries[0].roles.len(), 5);
        assert!(entries[1].roles.is_empty());
    }

    #[test]
    fn builtin_team_prompt_names_every_role_and_leaves_task_slot() {
        let team = &BUILTIN_EXPERT_TEAMS[0];
        let prompt = team_prompt(team);
        for role in [
            "项目经理",
            "调研员",
            "全栈工程师",
            "测试工程师",
            "代码审查员",
        ] {
            assert!(prompt.contains(role));
        }
        assert!(prompt.contains("软件开发专家团"));
        assert!(prompt.trim_end().ends_with("任务："));
    }

    #[test]
    fn filter_and_search_cover_name_description_and_roles() {
        let entries = collect_expert_entries(&[
            subagent("researcher", "调研代码与技术方案"),
            subagent("reviewer", "审查代码质量与回归风险"),
        ]);
        assert_eq!(
            filtered_expert_entries(&entries, ExpertFilter::Team, "").len(),
            1
        );
        assert_eq!(
            filtered_expert_entries(&entries, ExpertFilter::Subagent, "").len(),
            2
        );
        assert_eq!(
            filtered_expert_entries(&entries, ExpertFilter::All, "审查")
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            vec!["软件开发专家团", "reviewer"]
        );
        assert_eq!(
            filtered_expert_entries(&entries, ExpertFilter::All, "REVIEWER 回归")
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            vec!["reviewer"]
        );
        assert!(filtered_expert_entries(&entries, ExpertFilter::All, "不存在").is_empty());
    }

    #[test]
    fn summon_helpers_append_mentions_and_prompts_without_duplicates() {
        let mut mention = TextEdit::new("");
        assert!(append_mention_to_composer(&mut mention, "reviewer"));
        assert_eq!(mention.text, "@reviewer ");
        assert!(!append_mention_to_composer(&mut mention, "reviewer"));

        let mut draft = TextEdit::new("修复登录问题");
        assert!(append_mention_to_composer(&mut draft, "reviewer"));
        assert_eq!(draft.text, "修复登录问题 @reviewer ");
        assert!(!has_mention("@reviewers ", "@reviewer"));
        assert!(has_mention("请 @reviewer 检查", "@reviewer"));

        let prompt = "请以「软件开发专家团」的方式协作。";
        let mut empty = TextEdit::new("");
        assert!(append_prompt_to_composer(&mut empty, prompt));
        assert_eq!(empty.text, prompt);
        assert!(!append_prompt_to_composer(&mut empty, prompt));

        let mut existing = TextEdit::new("先分析现有实现");
        assert!(append_prompt_to_composer(&mut existing, prompt));
        assert_eq!(existing.text, format!("先分析现有实现\n\n{prompt}"));
    }
}
