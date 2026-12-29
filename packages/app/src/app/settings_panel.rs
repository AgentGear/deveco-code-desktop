use deveco_core::{
    MAX_AUTO_SAVE_DELAY_MS, MAX_EDITOR_FONT_SIZE, MAX_EDITOR_TAB_WIDTH, MIN_AUTO_SAVE_DELAY_MS,
    MIN_EDITOR_FONT_SIZE, MIN_EDITOR_TAB_WIDTH,
};
use rune::{
    Beat, Color, Curve, Easing, El, Icon, ScrollFade, ScrollSpec, Sequence, Span, Transition, Tx,
    col, el, icon, row, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit, Switch, TextInput};
use rune_theme_opencode::icons as ic;

use super::agent_notifications::AgentNotificationKind;
use super::ai_mode::brand_logo;
use super::conversation_flow::{BusySendBehavior, ToolDisplayMode};
use super::permission_policy::PermissionPolicy;
use super::settings_search::{self, SettingsSearchEntry};
use super::{App, blue, line, panel, text_hi, text_low, text_mid, theme, ui};

const SETTINGS_DELAY_STEP_MS: u64 = 250;
const SETTINGS_MAIN_MAX_WIDTH: f32 = 840.0;
const SETTINGS_WIDE_MAX_WIDTH: f32 = 1120.0;
const SETTINGS_REVEAL_ENTRY: &[Beat] = &[
    Beat::new(0.0).opacity(0.45).scale(0.985),
    Beat::new(0.32)
        .opacity(1.0)
        .scale(1.0)
        .easing(Easing::EASE_OUT),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum SettingsCategory {
    #[default]
    Ai,
    Models,
    Skills,
    Mcp,
    Shortcuts,
    Editor,
    Editing,
    Save,
}

impl SettingsCategory {
    pub(super) const ALL: [Self; 8] = [
        Self::Ai,
        Self::Models,
        Self::Skills,
        Self::Mcp,
        Self::Shortcuts,
        Self::Editor,
        Self::Editing,
        Self::Save,
    ];

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Ai => "ai",
            Self::Models => "models",
            Self::Skills => "skills",
            Self::Mcp => "mcp",
            Self::Shortcuts => "shortcuts",
            Self::Editor => "editor",
            Self::Editing => "editing",
            Self::Save => "save",
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Ai => "AI 对话",
            Self::Models => "模型",
            Self::Skills => "技能",
            Self::Mcp => "MCP 服务",
            Self::Shortcuts => "快捷键",
            Self::Editor => "文本编辑器",
            Self::Editing => "编辑",
            Self::Save => "保存",
        }
    }

    pub(super) fn description(self) -> &'static str {
        match self {
            Self::Ai => "配置工具展示、回复发送、新对话默认审批、通知与电源偏好",
            Self::Models => "管理模型服务与 API Key；添加的自定义模型会出现在模型选择器中",
            Self::Skills => "管理当前工作区与全局可用的本地技能；启用的技能会随消息提供给 AI",
            Self::Mcp => "管理 MCP 服务连接与工具访问，供 AI 在会话中调用",
            Self::Shortcuts => "查看 DevEco Code Desktop 的常用键盘快捷键与输入提示",
            Self::Editor => "调整编辑器字号、缩进、换行与高亮辅助",
            Self::Editing => "设置输入时的自动缩进与括号补全行为",
            Self::Save => "控制文件写入磁盘的时机以及保存时的格式化行为",
        }
    }

    pub(super) fn icon(self) -> &'static Icon {
        match self {
            Self::Ai => &ic::COMMENT,
            Self::Models => &ic::MODELS,
            Self::Skills => &ic::POST_SKILL,
            Self::Mcp => &ic::MCP,
            Self::Shortcuts => &ic::KEYBOARD,
            Self::Editor => &ic::EDIT,
            Self::Editing => &ic::PENCIL_LINE,
            Self::Save => &ic::OUTLINE_ROTATE_CLOCKWISE,
        }
    }

    fn is_managed_page(self) -> bool {
        matches!(self, Self::Models | Self::Skills | Self::Mcp)
    }

    fn is_reference_page(self) -> bool {
        matches!(self, Self::Shortcuts)
    }
}

pub(super) fn page(s: &App, k: &Kit) -> El {
    row()
        .key("page-settings")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::frame())
        .transition(Transition::opacity().combined(Transition::offset(0.0, 4.0)))
        .child(settings_nav(s, k))
        .child(settings_main(s, k))
}

fn settings_nav(s: &App, k: &Kit) -> El {
    let mut nav = col()
        .key("settings-nav")
        .w(228.0)
        .h_full()
        .min_h(0.0)
        .px(10.0)
        .pt(14.0)
        .pb(14.0)
        .gap(2.0)
        .fill(panel())
        .border_sides([0.0, 1.0, 0.0, 0.0], line())
        .child(
            row()
                .key("settings-nav-back")
                .w_full()
                .h(32.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(6.0)
                .hover_fill(Color::WHITE.alpha(0.06))
                .press_fill(Color::WHITE.alpha(0.10))
                .press_scale(0.985)
                .press_motion(
                    Curve::tween(0.10, Easing::EASE_OUT),
                    Curve::tween(0.16, Easing::EASE_OUT),
                )
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.08))
                .no_focus_ring()
                .role("button")
                .label("返回应用")
                .help("返回应用（Esc）")
                .on_press(|s: &mut App, tx: &mut Tx| s.close_settings(tx))
                .child(icon(&ic::ARROW_LEFT, 14.0).color(text_low()))
                .child(text("返回应用").font(ui(10.2, 540.0)).color(text_hi())),
        );
    nav = nav.child(settings_search_box(s, k));
    let query = s.settings_find.query.text.trim();
    if query.is_empty() {
        nav = nav.child(
            text("设置")
                .key("settings-nav-heading")
                .font(ui(8.8, 620.0))
                .color(text_low())
                .px(8.0)
                .pt(10.0)
                .pb(4.0),
        );
        for category in SettingsCategory::ALL {
            nav = nav.child(settings_nav_item(category, category == s.settings_category));
        }
        nav = nav.child(el().grow(1.0));
    } else {
        nav = nav.child(settings_search_results(s, query));
    }
    let build_stamp = crate::build_info::build_stamp();
    let mut brand_text = col().grow(1.0).min_w(0.0).gap(1.0).child(
        text(crate::build_info::version_title())
            .font(theme::mono(8.0, 440.0))
            .color(text_low().alpha(0.7)),
    );
    if let Some(stamp) = build_stamp.as_deref() {
        brand_text = brand_text.child(
            text(format!("构建 {stamp}"))
                .font(theme::mono(7.2, 420.0))
                .color(text_low().alpha(0.5))
                .truncate(),
        );
    }
    let mut brand = row()
        .key("settings-brand")
        .w_full()
        .px(8.0)
        .pt(8.0)
        .gap(7.0)
        .center_y()
        .child(brand_logo(s, 18.0))
        .child(brand_text);
    if let Some(stamp) = build_stamp {
        brand = brand.help(format!("{stamp} 构建的 DevEco Code Desktop"));
    }
    nav.child(brand)
}

fn settings_search_box(s: &App, k: &Kit) -> El {
    row().w_full().px(2.0).pt(10.0).pb(4.0).child(
        TextInput::new(&s.settings_find.query)
            .label("搜索设置")
            .placeholder("搜索设置…")
            .leading_icon(&ic::MAGNIFYING_GLASS)
            .leading_icon_size(13.0)
            .width(None)
            .clear_button()
            .clear_button_label("清除设置搜索")
            .on_action(|s: &mut App, tx: &mut Tx| {
                s.clear_settings_search(tx);
                let ring = tx.focus_visible();
                tx.focus("settings-search-input", ring);
                tx.animated();
            })
            .on_edit(|s: &mut App| &mut s.settings_find.query)
            .on_change(|s: &mut App, tx: &mut Tx| s.settings_search_query_changed(tx))
            .build(k)
            .key("settings-search-input")
            .on_key_preview(|s: &mut App, event, tx| s.handle_settings_search_key(event, tx)),
    )
}

fn settings_search_results(s: &App, query: &str) -> El {
    let groups = settings_search::grouped(query);
    let total: usize = groups.iter().map(|group| group.items.len()).sum();
    let heading = row()
        .key(format!("settings-search-heading-{total}"))
        .w_full()
        .px(8.0)
        .pt(8.0)
        .pb(4.0)
        .gap(6.0)
        .center_y()
        .child(
            text("搜索结果")
                .font(ui(8.8, 620.0))
                .color(text_low())
                .grow(1.0),
        )
        .child(
            text(if total == 0 {
                "无匹配".to_owned()
            } else {
                format!("{total} 项")
            })
            .font(ui(8.2, 480.0))
            .color(text_low()),
        );
    if total == 0 {
        return col()
            .key("settings-search-pane")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(heading)
            .child(
                col()
                    .key("settings-search-empty")
                    .w_full()
                    .grow(1.0)
                    .pt(26.0)
                    .px(14.0)
                    .gap(6.0)
                    .items_center()
                    .child(icon(&ic::MAGNIFYING_GLASS, 20.0).color(text_low().alpha(0.5)))
                    .child(
                        text("没有匹配的设置")
                            .font(ui(9.6, 540.0))
                            .color(text_mid()),
                    )
                    .child(
                        text("试试「字号」「缩进」「保存」")
                            .font(ui(8.4, 430.0))
                            .color(text_low())
                            .wrap(),
                    ),
            );
    }
    let selected = s.settings_find.selected.min(total - 1);
    let mut results = col()
        .key("settings-search-results")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(2.0)
        .pb(8.0);
    for group in groups {
        results = results.child(
            row()
                .key(format!("settings-search-group-{}", group.category.key()))
                .w_full()
                .px(8.0)
                .pt(8.0)
                .pb(3.0)
                .gap(5.0)
                .center_y()
                .child(
                    text(group.category.label())
                        .font(ui(8.4, 620.0))
                        .color(text_low())
                        .grow(1.0),
                )
                .child(
                    text(group.items.len().to_string())
                        .font(theme::mono(7.4, 520.0))
                        .color(text_low().alpha(0.7)),
                ),
        );
        for (index, entry) in group.items {
            results = results.child(settings_search_result_row(entry, index == selected, query));
        }
    }
    col()
        .key("settings-search-pane")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(heading)
        .child(results)
}

fn settings_search_result_row(
    entry: &'static SettingsSearchEntry,
    selected: bool,
    query: &str,
) -> El {
    let id = entry.id;
    let mut title = text(entry.title)
        .font(ui(9.8, if selected { 600.0 } else { 500.0 }))
        .color(if selected { text_hi() } else { text_mid() })
        .truncate();
    let ranges = settings_search::highlight_ranges(entry.title, query);
    if !ranges.is_empty() {
        let spans = ranges
            .into_iter()
            .map(|range| {
                Span::new(range.start, range.end)
                    .color(Color::WHITE)
                    .weight(640.0)
                    .bg(blue().alpha(0.32), 1.0)
            })
            .collect::<Vec<_>>();
        title = title.spans(spans);
    }
    let subtitle = if entry.target.is_some() {
        entry.detail
    } else {
        "查看该分类的全部设置"
    };
    row()
        .key(format!("settings-search-result-{id}"))
        .w_full()
        .min_h(40.0)
        .px(8.0)
        .py(5.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .fill(if selected {
            Color::WHITE.alpha(0.085)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(if selected {
            Color::WHITE.alpha(0.11)
        } else {
            Color::WHITE.alpha(0.055)
        })
        .press_fill(if selected {
            Color::WHITE.alpha(0.14)
        } else {
            Color::WHITE.alpha(0.09)
        })
        .press_scale(0.985)
        .press_motion(
            Curve::tween(0.10, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .role("button")
        .label(entry.title)
        .help(entry.detail)
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.activate_settings_search_result(id, tx);
        })
        .child(icon(entry.category.icon(), 13.0).color(if selected {
            text_hi()
        } else {
            text_low()
        }))
        .child(
            col().grow(1.0).min_w(0.0).gap(1.0).child(title).child(
                text(subtitle)
                    .font(ui(8.2, 430.0))
                    .color(text_low())
                    .truncate(),
            ),
        )
}

fn settings_nav_item(category: SettingsCategory, selected: bool) -> El {
    row()
        .key(format!("settings-nav-{}", category.key()))
        .w_full()
        .h(34.0)
        .px(9.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .fill(if selected {
            Color::WHITE.alpha(0.085)
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(if selected {
            Color::WHITE.alpha(0.11)
        } else {
            Color::WHITE.alpha(0.055)
        })
        .press_fill(if selected {
            Color::WHITE.alpha(0.14)
        } else {
            Color::WHITE.alpha(0.09)
        })
        .press_scale(0.985)
        .press_motion(
            Curve::tween(0.10, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .focusable(true)
        .focus_fill(if selected {
            Color::WHITE.alpha(0.11)
        } else {
            Color::WHITE.alpha(0.06)
        })
        .no_focus_ring()
        .role("button")
        .label(format!(
            "{}设置{}",
            category.label(),
            if selected { "，当前分类" } else { "" }
        ))
        .help(category.description())
        .on_press(move |s: &mut App, tx: &mut Tx| {
            if s.settings_category != category {
                s.set_settings_category(category);
                tx.animated();
            }
        })
        .child(icon(category.icon(), 14.0).color(if selected { text_hi() } else { text_low() }))
        .child(
            text(category.label())
                .font(ui(10.2, if selected { 600.0 } else { 480.0 }))
                .color(if selected { text_hi() } else { text_mid() }),
        )
}

fn settings_main(s: &App, k: &Kit) -> El {
    let category = s.settings_category;
    let wide = category.is_managed_page();
    let mut intro = row()
        .key("settings-intro")
        .w_full()
        .gap(16.0)
        .center_y()
        .pb(22.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(category.label())
                        .font(theme::ui(19.0, 650.0))
                        .color(text_hi()),
                )
                .child(
                    text(category.description())
                        .font(ui(10.0, 440.0))
                        .color(text_low())
                        .pt(6.0),
                ),
        );
    if wide {
        for action in category_actions(s, k, category) {
            intro = intro.child(action);
        }
    }
    let content = if wide {
        category_rows(s, k, category)
    } else {
        col()
            .w_full()
            .radius(10.0)
            .fill(Color::WHITE.alpha(0.022))
            .border(0.75, line().alpha(0.8))
            .clip_rounded(10.0)
            .child(category_rows(s, k, category))
    };
    col()
        .key("settings-main")
        .h_full()
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(
            col()
                .key("settings-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .scroll_fade(ScrollFade::strength(12.0))
                .scroll_margin(8.0)
                .child(
                    row().w_full().justify_center().child(
                        col()
                            .key("settings-scroll-content")
                            .w_full()
                            .max_w(if wide {
                                SETTINGS_WIDE_MAX_WIDTH
                            } else {
                                SETTINGS_MAIN_MAX_WIDTH
                            })
                            .px(40.0)
                            .pt(36.0)
                            .pb(32.0)
                            .gap(0.0)
                            .child(intro)
                            .child(content),
                    ),
                ),
        )
        .child(settings_footer(k, category))
}

fn category_actions(s: &App, k: &Kit, category: SettingsCategory) -> Vec<El> {
    match category {
        SettingsCategory::Models => super::model_settings::page_actions(s, k),
        SettingsCategory::Skills => super::ai_mode::skills_page_actions(s, k),
        SettingsCategory::Mcp => super::mcp_servers::page_actions(s, k),
        _ => Vec::new(),
    }
}

fn category_rows(s: &App, k: &Kit, category: SettingsCategory) -> El {
    let settings = &s.editor_settings;
    let tool_display = s.agent_sessions.tool_display;
    let busy_send = s.agent_sessions.busy_send;
    let keep_awake = s.agent_sessions.keep_awake;
    let default_policy = s.agent_sessions.permission_policy;
    let notifications = s.agent_notifications.prefs();
    let mut rows = col().key("settings-rows").w_full().min_w(0.0).gap(0.0);
    match category {
        SettingsCategory::Ai => {
            rows = rows
                .child(settings_section_label("对话"))
                .child(setting_row(
                    s,
                    "tool-display",
                    "工具显示方式",
                    tool_display.description(),
                    segmented_control(vec![
                        SegmentOption {
                            label: "详细",
                            key: "settings-tool-display-detailed",
                            help: "每条工具调用单独显示，可逐条展开输出",
                            selected: tool_display == ToolDisplayMode::Detailed,
                            action: |s: &mut App| {
                                s.set_tool_display_mode(ToolDisplayMode::Detailed)
                            },
                        },
                        SegmentOption {
                            label: "精简",
                            key: "settings-tool-display-compact",
                            help: "连续完成的工具合并为一条摘要，失败与运行中的工具保持可见",
                            selected: tool_display == ToolDisplayMode::Compact,
                            action: |s: &mut App| s.set_tool_display_mode(ToolDisplayMode::Compact),
                        },
                    ]),
                ))
                .child(setting_row(
                    s,
                    "busy-send",
                    "回复中发送消息",
                    busy_send.description(),
                    segmented_control(vec![
                        SegmentOption {
                            label: "排队发送",
                            key: "settings-busy-send-queue",
                            help: "回复生成期间发送的消息会在当前任务完成后自动发出",
                            selected: busy_send == BusySendBehavior::Queue,
                            action: |s: &mut App| s.set_busy_send_behavior(BusySendBehavior::Queue),
                        },
                        SegmentOption {
                            label: "立即发送",
                            key: "settings-busy-send-immediate",
                            help: "回复生成期间发送的消息会先中止当前任务，再立即发出",
                            selected: busy_send == BusySendBehavior::Immediate,
                            action: |s: &mut App| {
                                s.set_busy_send_behavior(BusySendBehavior::Immediate)
                            },
                        },
                    ]),
                ))
                .child(settings_section_label("审批权限"))
                .child(setting_row(
                    s,
                    "default-permission",
                    "新对话默认权限",
                    "只影响之后创建的会话；已有会话可在输入区单独调整",
                    segmented_control(vec![
                        SegmentOption {
                            label: "请求批准",
                            key: "settings-default-permission-request",
                            help: "新对话执行命令、编辑文件或访问网络时始终询问",
                            selected: default_policy == PermissionPolicy::RequestApproval,
                            action: |s: &mut App| {
                                set_default_agent_permission(s, PermissionPolicy::RequestApproval)
                            },
                        },
                        SegmentOption {
                            label: "帮我批准",
                            key: "settings-default-permission-smart",
                            help: "新对话只对检测到的风险操作请求批准",
                            selected: default_policy == PermissionPolicy::SmartApproval,
                            action: |s: &mut App| {
                                set_default_agent_permission(s, PermissionPolicy::SmartApproval)
                            },
                        },
                        SegmentOption {
                            label: "完全访问",
                            key: "settings-default-permission-full",
                            help: "新对话可不受限制地访问互联网和你电脑上的任何文件",
                            selected: default_policy == PermissionPolicy::FullAccess,
                            action: |s: &mut App| {
                                set_default_agent_permission(s, PermissionPolicy::FullAccess)
                            },
                        },
                    ]),
                ))
                .child(settings_section_label("通知"))
                .child(setting_toggle_row(
                    s,
                    "桌面通知",
                    "应用在后台时通过系统通知中心提醒（打包后的 .app 生效）",
                    notifications.desktop,
                    "settings-desktop-notifications",
                    toggle_desktop_notifications,
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "回复完成",
                    "AI 完成一轮回复时记录通知",
                    notifications.completed,
                    "settings-completed-notifications",
                    toggle_completed_notifications,
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "运行失败",
                    "请求失败或服务报错时记录通知",
                    notifications.failed,
                    "settings-failed-notifications",
                    toggle_failed_notifications,
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "授权请求",
                    "AI 等待工具执行授权时提醒",
                    notifications.permission,
                    "settings-permission-notifications",
                    toggle_permission_notifications,
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "等待回答",
                    "AI 等待你回答问题或补充信息时提醒",
                    notifications.question,
                    "settings-question-notifications",
                    toggle_question_notifications,
                    k,
                ))
                .child(settings_section_label("电源"))
                .child(setting_toggle_row(
                    s,
                    "运行时防止系统休眠",
                    "Agent 正在回复、压缩上下文或等待你批准时，阻止系统进入空闲休眠",
                    keep_awake,
                    "settings-keep-awake",
                    toggle_keep_awake,
                    k,
                ));
        }
        SettingsCategory::Editor => {
            rows = rows
                .child(setting_row(
                    s,
                    "font-size",
                    "字号",
                    "控制编辑器代码文字大小",
                    stepper(
                        format!("{:.1}", settings.font_size),
                        "settings-font-decrease",
                        "settings-font-increase",
                        settings.font_size <= MIN_EDITOR_FONT_SIZE,
                        settings.font_size >= MAX_EDITOR_FONT_SIZE,
                        |s: &mut App| {
                            s.update_editor_settings(|settings| settings.font_size -= 0.5);
                        },
                        |s: &mut App| {
                            s.update_editor_settings(|settings| settings.font_size += 0.5);
                        },
                    ),
                ))
                .child(setting_row(
                    s,
                    "tab-width",
                    "Tab 宽度",
                    "制表符与缩进占用的列数",
                    stepper(
                        settings.tab_width.to_string(),
                        "settings-tab-width-decrease",
                        "settings-tab-width-increase",
                        settings.tab_width <= MIN_EDITOR_TAB_WIDTH,
                        settings.tab_width >= MAX_EDITOR_TAB_WIDTH,
                        |s: &mut App| {
                            s.update_editor_settings(|settings| settings.tab_width -= 1);
                        },
                        |s: &mut App| {
                            s.update_editor_settings(|settings| settings.tab_width += 1);
                        },
                    ),
                ))
                .child(setting_toggle_row(
                    s,
                    "使用制表符缩进",
                    "关闭时使用空格插入缩进",
                    settings.use_tabs,
                    "settings-use-tabs",
                    |s: &mut App| {
                        s.update_editor_settings(|settings| settings.use_tabs = !settings.use_tabs);
                    },
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "自动换行",
                    "将超出视口的代码行折到下一行显示",
                    settings.word_wrap,
                    "settings-word-wrap",
                    |s: &mut App| {
                        s.update_editor_settings(|settings| {
                            settings.word_wrap = !settings.word_wrap
                        });
                    },
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "显示行号",
                    "在编辑器左侧显示行号栏",
                    settings.show_line_numbers,
                    "settings-line-numbers",
                    |s: &mut App| {
                        s.update_editor_settings(|settings| {
                            settings.show_line_numbers = !settings.show_line_numbers
                        });
                    },
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "高亮当前行",
                    "突出显示光标所在的编辑行",
                    settings.highlight_active_line,
                    "settings-active-line",
                    |s: &mut App| {
                        s.update_editor_settings(|settings| {
                            settings.highlight_active_line = !settings.highlight_active_line
                        });
                    },
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "高亮匹配括号",
                    "光标位于括号旁时标记配对位置",
                    settings.highlight_matching_brackets,
                    "settings-matching-brackets",
                    |s: &mut App| {
                        s.update_editor_settings(|settings| {
                            settings.highlight_matching_brackets =
                                !settings.highlight_matching_brackets
                        });
                    },
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "高亮匹配项",
                    "选择文本或将光标放在单词上时，标出文档中的其他相同匹配",
                    settings.highlight_occurrences,
                    "settings-occurrences",
                    |s: &mut App| {
                        s.update_editor_settings(|settings| {
                            settings.highlight_occurrences = !settings.highlight_occurrences
                        });
                    },
                    k,
                ));
        }
        SettingsCategory::Editing => {
            rows = rows
                .child(setting_toggle_row(
                    s,
                    "自动缩进",
                    "换行时延续当前代码块的缩进层级",
                    settings.auto_indent,
                    "settings-auto-indent",
                    |s: &mut App| {
                        s.update_editor_settings(|settings| {
                            settings.auto_indent = !settings.auto_indent
                        });
                    },
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "自动闭合括号与引号",
                    "输入左括号或引号时补全右侧字符",
                    settings.auto_close_pairs,
                    "settings-auto-close-pairs",
                    |s: &mut App| {
                        s.update_editor_settings(|settings| {
                            settings.auto_close_pairs = !settings.auto_close_pairs
                        });
                    },
                    k,
                ));
        }
        SettingsCategory::Save => {
            rows = rows
                .child(setting_toggle_row(
                    s,
                    "自动保存",
                    "停止输入一段时间后写入磁盘",
                    settings.auto_save,
                    "settings-auto-save",
                    |s: &mut App| {
                        s.update_editor_settings(|settings| {
                            settings.auto_save = !settings.auto_save
                        });
                    },
                    k,
                ))
                .child(setting_toggle_row(
                    s,
                    "保存时格式化",
                    "保存 TypeScript 或 JavaScript 时使用内置格式化器",
                    settings.format_on_save,
                    "settings-format-on-save",
                    |s: &mut App| {
                        s.update_editor_settings(|settings| {
                            settings.format_on_save = !settings.format_on_save
                        });
                    },
                    k,
                ))
                .child(setting_row(
                    s,
                    "auto-save-delay",
                    "自动保存延迟",
                    "最后一次编辑到写入磁盘之间的等待时间",
                    stepper(
                        format!("{} ms", settings.auto_save_delay_ms),
                        "settings-auto-save-delay-decrease",
                        "settings-auto-save-delay-increase",
                        settings.auto_save_delay_ms <= MIN_AUTO_SAVE_DELAY_MS,
                        settings.auto_save_delay_ms >= MAX_AUTO_SAVE_DELAY_MS,
                        |s: &mut App| {
                            s.update_editor_settings(|settings| {
                                settings.auto_save_delay_ms = settings
                                    .auto_save_delay_ms
                                    .saturating_sub(SETTINGS_DELAY_STEP_MS)
                            });
                        },
                        |s: &mut App| {
                            s.update_editor_settings(|settings| {
                                settings.auto_save_delay_ms = settings
                                    .auto_save_delay_ms
                                    .saturating_add(SETTINGS_DELAY_STEP_MS)
                            });
                        },
                    ),
                ));
        }
        SettingsCategory::Skills => {
            return super::ai_mode::skills_page_content(s, k);
        }
        SettingsCategory::Models => {
            return super::model_settings::page_content(s, k);
        }
        SettingsCategory::Mcp => {
            return super::mcp_servers::page_content(s, k);
        }
        SettingsCategory::Shortcuts => {
            return super::shortcuts::settings_content(s);
        }
    }
    rows
}

fn settings_footer(k: &Kit, category: SettingsCategory) -> El {
    let managed = category.is_managed_page();
    let reference = category.is_reference_page();
    let message = if category == SettingsCategory::Models {
        "模型与凭证保存在本机，由内置 deveco-code 服务读取，修改会立即生效"
    } else if managed {
        "技能与 MCP 服务由当前工作区和 deveco-code 服务管理，修改会立即生效"
    } else if reference {
        "快捷键仅供查阅，可在命令面板（⇧⌘P）中搜索全部命令"
    } else {
        "设置会自动保存，修改立即生效"
    };
    let mut footer = row()
        .key("settings-footer")
        .w_full()
        .h(54.0)
        .px(28.0)
        .gap(8.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], line())
        .child(icon(&ic::INFO, 13.0).color(text_low()))
        .child(
            text(message)
                .font(ui(9.2, 440.0))
                .color(text_low())
                .grow(1.0),
        );
    if !managed && !reference {
        footer = footer.child(
            Button::new("恢复默认")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut App| {
                    s.update_editor_settings(|settings| {
                        *settings = deveco_core::EditorSettings::default();
                    });
                    let flow_changed = s.agent_sessions.tool_display != ToolDisplayMode::Detailed
                        || s.agent_sessions.busy_send != BusySendBehavior::Queue
                        || s.agent_sessions.permission_policy != PermissionPolicy::default();
                    if flow_changed {
                        s.agent_sessions.tool_display = ToolDisplayMode::Detailed;
                        s.agent_sessions.busy_send = BusySendBehavior::Queue;
                        s.agent_sessions.permission_policy = PermissionPolicy::default();
                        s.persist_agent_sessions();
                    }
                    s.agent_notifications.reset_prefs();
                    s.persist_agent_notifications();
                    s.notice = Some("已恢复全部默认设置".to_owned());
                })
                .build(k)
                .key("settings-reset"),
        );
    }
    footer.child(
        Button::new("完成")
            .variant(ButtonVariant::Submit)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut App, tx: &mut Tx| s.close_settings(tx))
            .build(k)
            .key("settings-done"),
    )
}

impl App {
    pub(super) fn set_settings_category(&mut self, category: SettingsCategory) {
        let changed = self.settings_category != category;
        if changed && self.settings_category == SettingsCategory::Models {
            self.close_model_settings_add_form();
        }
        self.settings_category = category;
        if changed {
            self.ensure_settings_category_loaded();
        }
    }

    pub(super) fn ensure_settings_category_loaded(&mut self) {
        if self.settings_category == SettingsCategory::Mcp && !self.ai_mcp.loading {
            self.refresh_ai_mcp_servers();
        }
        if self.settings_category == SettingsCategory::Models {
            self.refresh_model_settings();
        }
    }
}

fn setting_row(
    s: &App,
    id: &'static str,
    title: &'static str,
    detail: &'static str,
    control: El,
) -> El {
    let target = format!("settings-row-{id}");
    let reveal = s
        .settings_find
        .reveal
        .as_ref()
        .filter(|reveal| reveal.target == target);
    let content = row()
        .key(target)
        .w_full()
        .min_h(62.0)
        .px(18.0)
        .py(9.0)
        .gap(16.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], line().alpha(0.55))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(title).font(ui(10.4, 560.0)).color(text_hi()))
                .child(text(detail).font(ui(9.0, 430.0)).color(text_low()).wrap()),
        )
        .child(control);
    match reveal {
        Some(reveal) => row()
            .key(format!("settings-row-{id}-reveal-{}", reveal.sequence))
            .w_full()
            .fill(blue().alpha(0.085))
            .border_sides([0.0, 0.0, 1.0, 0.0], blue().alpha(0.45))
            .sequence(Sequence::new(SETTINGS_REVEAL_ENTRY))
            .child(content),
        None => content,
    }
}

fn settings_section_label(title: &'static str) -> El {
    row()
        .w_full()
        .h(32.0)
        .px(18.0)
        .center_y()
        .fill(Color::WHITE.alpha(0.018))
        .border_sides([0.0, 0.0, 1.0, 0.0], line().alpha(0.5))
        .child(text(title).font(ui(8.8, 620.0)).color(text_low()))
}

fn setting_toggle_row(
    s: &App,
    title: &'static str,
    detail: &'static str,
    checked: bool,
    key: &'static str,
    action: fn(&mut App),
    k: &Kit,
) -> El {
    setting_row(
        s,
        key.strip_prefix("settings-").unwrap_or(key),
        title,
        detail,
        Switch::new(checked)
            .label(title)
            .hide_label()
            .flat()
            .control_size(ControlSize::Small)
            .on_toggle(action)
            .build(k)
            .key(key),
    )
}

struct SegmentOption {
    label: &'static str,
    key: &'static str,
    help: &'static str,
    selected: bool,
    action: fn(&mut App),
}

fn segmented_control(options: Vec<SegmentOption>) -> El {
    let mut control = row()
        .gap(2.0)
        .padding(2.0)
        .radius(6.0)
        .fill(Color::WHITE.alpha(0.035))
        .border(1.0, line());
    for option in options {
        let selected = option.selected;
        let (selected_fill, selected_hover, selected_press, selected_label) = (
            blue().alpha(0.22),
            blue().alpha(0.26),
            blue().alpha(0.30),
            text_hi(),
        );
        let hover_fill = if selected {
            selected_hover
        } else {
            Color::WHITE.alpha(0.065)
        };
        let press_fill = if selected {
            selected_press
        } else {
            Color::WHITE.alpha(0.10)
        };
        let label_color = if selected { selected_label } else { text_low() };
        control = control.child(
            row()
                .key(option.key)
                .h(24.0)
                .px(10.0)
                .center()
                .radius(4.0)
                .fill(if selected {
                    selected_fill
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(hover_fill)
                .press_fill(press_fill)
                .press_scale(0.97)
                .press_motion(
                    Curve::tween(0.09, Easing::EASE_OUT),
                    Curve::tween(0.16, Easing::EASE_OUT),
                )
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.06))
                .no_focus_ring()
                .role("button")
                .label(format!(
                    "{}，{}",
                    option.label,
                    if selected { "已选中" } else { "未选中" }
                ))
                .help(option.help)
                .on_press(option.action)
                .child(
                    text(option.label)
                        .font(ui(9.0, if selected { 600.0 } else { 460.0 }))
                        .color(label_color),
                ),
        );
    }
    control
}

fn set_default_agent_permission(s: &mut App, policy: PermissionPolicy) {
    if s.agent_sessions.permission_policy == policy {
        return;
    }
    s.agent_sessions.permission_policy = policy;
    if s.active_conversation.is_none() {
        s.permission_policy = policy;
        s.sync_agent_permission_rules();
    }
    s.persist_agent_sessions();
    s.notice = Some(format!("新对话默认权限已设为「{}」", policy.label()));
}

fn toggle_desktop_notifications(s: &mut App) {
    let next = !s.agent_notifications.prefs().desktop;
    s.set_desktop_notifications_enabled(next);
}

fn toggle_completed_notifications(s: &mut App) {
    let next = !s.agent_notifications.prefs().completed;
    s.set_agent_notification_pref(AgentNotificationKind::Completed, next);
}

fn toggle_failed_notifications(s: &mut App) {
    let next = !s.agent_notifications.prefs().failed;
    s.set_agent_notification_pref(AgentNotificationKind::Failed, next);
}

fn toggle_permission_notifications(s: &mut App) {
    let next = !s.agent_notifications.prefs().permission;
    s.set_agent_notification_pref(AgentNotificationKind::Permission, next);
}

fn toggle_question_notifications(s: &mut App) {
    let next = !s.agent_notifications.prefs().question;
    s.set_agent_notification_pref(AgentNotificationKind::Question, next);
}

fn toggle_keep_awake(s: &mut App) {
    let next = !s.agent_sessions.keep_awake;
    s.set_keep_awake_enabled(next);
}

fn stepper(
    value: String,
    decrease_key: &'static str,
    increase_key: &'static str,
    decrease_disabled: bool,
    increase_disabled: bool,
    decrease: fn(&mut App),
    increase: fn(&mut App),
) -> El {
    row()
        .gap(4.0)
        .center_y()
        .child(step_button("−", decrease_key, decrease_disabled, decrease))
        .child(
            text(value)
                .font(theme::mono(9.6, 540.0))
                .color(text_mid())
                .w(66.0)
                .center(),
        )
        .child(step_button("+", increase_key, increase_disabled, increase))
}

fn step_button(glyph: &'static str, key: &'static str, disabled: bool, action: fn(&mut App)) -> El {
    let button = row()
        .key(key)
        .size(27.0, 27.0)
        .center()
        .radius(5.0)
        .fill(Color::WHITE.alpha(0.035))
        .focusable(!disabled)
        .role("button")
        .label(glyph)
        .child(text(glyph).font(ui(12.0, 600.0)).color(if disabled {
            text_low()
        } else {
            text_mid()
        }));
    if disabled {
        button.opacity(0.42)
    } else {
        button
            .hover_fill(Color::WHITE.alpha(0.075))
            .on_press(action)
    }
}
