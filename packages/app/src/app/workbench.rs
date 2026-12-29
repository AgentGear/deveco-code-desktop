use std::ops::Range;
use std::path::{Path, PathBuf};

use deveco_core::{CompletionKind, GitChangeKind, SymbolKind, find_text_occurrences};
use rune::{
    ChromeInsets, Color, Curve, Cx, Easing, El, Icon, KeyEvent, LineFill, PopupItem, PopupMenu,
    ScrollSpec, Sequence, TextEdit, TextHighlight, Transition, Tx, col, el, icon, row, text,
};
use rune_kit as runes_kit;
use rune_kit::code_editor::match_bracket;
use rune_kit::shell::{TabItem, TabOrientation, TabOverflow, TabStrip};
use rune_kit::{
    Button, ButtonVariant, CodeEditor, ControlSize, FileNode, FindBar, FindBarAppearance,
    FoldRange, IconButton, IconButtonVariant, Markdown, SplitPane, TextArea, TextInput, Tree,
    TreeItem,
};
use rune_theme_opencode::icons as ic;

use super::lsp_workspace::LspStatus;
use super::pane_layout::PaneLayout;
use super::recent_projects::{RecentProject, RecentProjectMove};
use super::{
    AiSelectionAction, App, BottomPanelTab, EditorGroup, EditorTabDrag, ExternalApp,
    FilePromptKind, HoverPopup, Language, MAX_OCCURRENCE_HIGHLIGHT_BYTES, MAX_OCCURRENCE_MATCHES,
    PaletteMode, SidebarView, SignatureHelpPopup, StatusMenu, TITLEBAR_HEIGHT, TextCase,
    WorkspaceMode, amber, blue, blue_soft, bottom_panel, diagnostic_color, editor_bg,
    editor_should_request_focus, floor_char_boundary, focus_active_editor, green,
    handle_completion_key, ide_kit, line, line_column, menu_shortcut, mono, own, palette_overlay,
    panel, panel_raised, red, search_sidebar, terminal_command_from_selection, text_hi, text_low,
    text_mid, theme, ui, workspace_replace_overlay,
};

const STATUS_HEIGHT: f32 = 28.0;
const UPDATE_BANNER_HEIGHT: f32 = 38.0;
const TOOL_STRIPE_WIDTH: f32 = 48.0;
const TABBAR_HEIGHT: f32 = 38.0;
const BREADCRUMB_HEIGHT: f32 = 25.0;

pub(super) fn view(s: &App, cx: &mut Cx<App>) -> El {
    let k = ide_kit();
    let chrome = cx.chrome_insets();
    let titlebar_height = if chrome.height > 0.0 {
        chrome.height
    } else {
        TITLEBAR_HEIGHT
    };
    let content_height =
        workbench_content_height(cx.window_height(), titlebar_height, s.update_ready());
    let tabbar_width = cx
        .layout_size("editor-tabbar-primary")
        .or_else(|| cx.layout_size("editor-tabbar"))
        .map(|size| size[0]);
    let secondary_tabbar_width = cx
        .layout_size("editor-tabbar-secondary")
        .map(|size| size[0]);

    let mut root = col()
        .key("deveco-rune-root")
        .w_full()
        .h_full()
        .fill(theme::frame())
        .child(titlebar(s, k, chrome, cx.window_width()));
    if s.update_ready() {
        root = root.child(update_ready_banner(k));
    }
    if let Some(page) = s.active_page() {
        root = root.child(super::pages::view(s, k, page));
    } else {
        match s.workspace_mode {
            WorkspaceMode::Ai => {
                root = root.child(super::ai_mode::workspace(
                    s,
                    k,
                    content_height,
                    cx.window_width(),
                ));
            }
            WorkspaceMode::Editor => {
                let mut body = row()
                    .key("workbench-body")
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .transition(Transition::opacity().combined(Transition::offset(0.0, 4.0)))
                    .child(tool_stripe(s, k));
                if s.sidebar_visible {
                    let main = center_workbench(
                        s,
                        k,
                        content_height,
                        [tabbar_width, secondary_tabbar_width],
                    );
                    let split = SplitPane::horizontal(
                        s.pane_layout.editor_sidebar,
                        tool_window(s, k),
                        main,
                    )
                    .key("editor-sidebar-split")
                    .min_sizes(190.0, 460.0)
                    .label("调整主侧栏宽度")
                    .tab_stop(true)
                    .divider_width(1.0)
                    .handle_size(7.0)
                    .divider_color(line())
                    .active_color(blue())
                    .on_change(|s: &mut App, ratio| s.pane_layout.editor_sidebar = ratio)
                    .on_double_press(|s: &mut App| {
                        s.pane_layout.editor_sidebar = PaneLayout::DEFAULT_EDITOR_SIDEBAR;
                    })
                    .build(k);
                    body = body.child(split.grow(1.0).min_w(0.0).min_h(0.0));
                } else {
                    body = body.child(center_workbench(
                        s,
                        k,
                        content_height,
                        [tabbar_width, secondary_tabbar_width],
                    ));
                }
                root = root.child(body);
            }
        }
    }
    if s.active_page().is_none() {
        root = root.child(status_bar(s, cx.window_width()));
    }
    if s.workspace_switcher_open {
        root = root.child(workspace_switcher_overlay(s));
    }
    if s.goto_line.is_some() {
        root = root.child(go_to_line_overlay(s, k, cx.window_height()));
    }
    if s.file_prompt.is_some() {
        root = root.child(file_prompt_overlay(s, k, cx.window_height()));
    }
    if s.ai_line_comment_prompt.is_some() {
        root = root.child(ai_line_comment_overlay(s, k));
    }
    if s.agent_session_prompt.is_some() {
        root = root.child(super::ai_mode::session_prompt_overlay(
            s,
            k,
            cx.window_height(),
        ));
    }
    if s.search_replace_confirm.is_some() {
        root = root.child(workspace_replace_overlay(s, k, cx.window_height()));
    }
    if s.palette.is_some() {
        root = root.child(palette_overlay(s, k, cx.window_height()));
    }
    if s.model_picker.is_some() {
        root = root.child(super::ai_mode::model_picker_overlay(
            s,
            k,
            cx.window_height(),
        ));
    }
    if s.ai_fork_picker.is_some() {
        root = root.child(super::ai_mode::ai_fork_picker_overlay(
            s,
            k,
            cx.window_height(),
        ));
    }
    if s.project_menu.is_some() {
        root = root.child(project_context_menu(s, k, cx));
    }
    if s.status_menu.is_some() {
        root = root.child(status_menu_overlay(s, cx));
    }
    if s.quit_prompt {
        root = root.child(quit_prompt_overlay(s, k, cx.window_height()));
    }
    if s.git_confirm.is_some() {
        root = root.child(super::git_workspace::confirm_overlay(
            s,
            k,
            cx.window_height(),
        ));
    }
    if s.provider_auth.is_some() {
        root = root.child(super::ai_mode::provider_auth_overlay(
            s,
            k,
            cx.window_height(),
        ));
    }
    if let Some(popup) = s.visible_hover_popup() {
        root = root.child(hover_popup(s, popup, cx.window_width(), cx.window_height()));
    }
    if let Some(popup) = s.visible_signature_help() {
        root = root.child(signature_help_popup(
            s,
            popup,
            cx.window_width(),
            cx.window_height(),
        ));
    }
    root
}

fn titlebar_uses_compact_layout(window_width: f32) -> bool {
    window_width.is_finite() && window_width > 0.0 && window_width < 820.0
}

fn titlebar(s: &App, k: &runes_kit::Kit, chrome: ChromeInsets, window_width: f32) -> El {
    let compact = titlebar_uses_compact_layout(window_width);
    let project = s.workspace.as_ref().map_or_else(
        || "未打开工作区".to_owned(),
        |workspace| workspace.snapshot().name.clone(),
    );
    let height = if chrome.height > 0.0 {
        chrome.height
    } else {
        TITLEBAR_HEIGHT
    };
    let mut bar = row()
        .key("titlebar")
        .w_full()
        .h(height)
        .pl(chrome.leading + 12.0)
        .pr(chrome.trailing + 12.0)
        .gap(6.0)
        .center_y()
        .window_drag()
        .child(
            row()
                .key("project-widget")
                .h(28.0)
                .px(4.0)
                .gap(7.0)
                .radius(6.0)
                .no_window_drag()
                .center_y()
                .hover_fill(Color::WHITE.alpha(0.055))
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.07))
                .no_focus_ring()
                .role("button")
                .label("切换项目或打开文件夹")
                .help("切换项目或打开文件夹")
                .press_scale(0.97)
                .press_motion(
                    Curve::tween(0.10, Easing::EASE_OUT),
                    Curve::tween(0.16, Easing::EASE_OUT),
                )
                .on_press(|s: &mut App, tx: &mut Tx| {
                    s.open_workspace_switcher(tx);
                })
                .child(icon(&ic::FOLDER, 15.0).color(text_low()))
                .child(
                    text(project)
                        .font(ui(11.5, 600.0))
                        .color(text_hi())
                        .max_w(190.0)
                        .truncate(),
                )
                .child(icon(&ic::CHEVRON_DOWN, 12.0).color(text_low())),
        );
    bar = bar.child(workspace_activity_button(s, compact));
    if !compact {
        bar = bar.child(
            row()
                .key("navigation-controls")
                .h(28.0)
                .gap(1.0)
                .no_window_drag()
                .center_y()
                .child(
                    IconButton::new(&ic::ARROW_LEFT)
                        .variant(IconButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .label("返回上一个编辑位置")
                        .help("返回上一个编辑位置（⌘[）")
                        .disabled(s.navigation_back.is_empty())
                        .on_press(|s: &mut App, tx: &mut Tx| s.go_back(tx))
                        .build(k)
                        .key("nav-back"),
                )
                .child(
                    IconButton::new(&ic::ARROW_RIGHT)
                        .variant(IconButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .label("前进到下一个编辑位置")
                        .help("前进到下一个编辑位置（⌘]）")
                        .disabled(s.navigation_forward.is_empty())
                        .on_press(|s: &mut App, tx: &mut Tx| s.go_forward(tx))
                        .build(k)
                        .key("nav-forward"),
                ),
        );
    }
    if let Some(status) = s.git_status.as_ref() {
        let branch = if status.detached {
            "HEAD".to_owned()
        } else {
            status.branch.clone().unwrap_or_else(|| "Git".to_owned())
        };
        bar = bar.child(el().w(1.0).h(18.0).fill(line())).child(
            row()
                .h(28.0)
                .px(6.0)
                .gap(6.0)
                .radius(6.0)
                .no_window_drag()
                .center_y()
                .hover_fill(Color::WHITE.alpha(0.055))
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.07))
                .no_focus_ring()
                .role("button")
                .on_press(App::show_source_control)
                .child(icon(&own::GIT, 13.0).color(text_low()))
                .child(
                    text(branch)
                        .font(ui(10.5, 520.0))
                        .color(text_mid())
                        .max_w(140.0)
                        .truncate(),
                ),
        );
    }
    bar = bar
        .child(el().grow(1.0))
        .child(title_icon_action(
            &ic::MAGNIFYING_GLASS,
            "快速打开文件",
            "title-open-file",
            false,
            |s, tx| s.open_palette(PaletteMode::Files, tx),
        ))
        .child(title_icon_action(
            &ic::EDIT,
            "保存当前文件",
            "title-save",
            false,
            |s, _| s.save_active(),
        ))
        .child(title_icon_action(
            &ic::SETTINGS_GEAR,
            "设置",
            "title-settings",
            false,
            |s, tx| s.toggle_settings(tx),
        ))
        .child(el().w(1.0).h(18.0).fill(line()))
        .child(
            row()
                .key("title-view-switcher")
                .role("tablist")
                .label("工作区视图")
                .h(28.0)
                .gap(2.0)
                .no_window_drag()
                .center_y()
                .focus_group()
                .child(title_view_action(
                    &ic::CODE,
                    "编辑器",
                    "⌘1",
                    "title-editor",
                    s.workspace_mode == WorkspaceMode::Editor,
                    |s, tx| s.enter_editor_mode(tx),
                ))
                .child(title_view_action(
                    &ic::COMMENT,
                    "对话",
                    "⌘2",
                    "title-ai",
                    s.workspace_mode == WorkspaceMode::Ai,
                    |s, tx| s.enter_ai_mode(tx),
                )),
        );
    let _ = k;
    bar
}

fn workspace_activity_button(s: &App, compact: bool) -> El {
    let snapshot = super::workspace_activity::snapshot(s);
    let overall = &snapshot.overall;
    let active = s.ai_activity_open;
    let has_activity = overall.has_activity();
    let (label, help) = match overall.compact_badge() {
        Some((summary, _)) => (
            format!("工作区活动，{summary}"),
            "查看所有工作区的待处理请求、运行中任务和未读会话".to_owned(),
        ),
        None => (
            "工作区活动".to_owned(),
            "查看所有工作区的工作活动，目前暂无待处理或未读项".to_owned(),
        ),
    };
    let mut button = row()
        .key("workspace-activity-button")
        .h(28.0)
        .px(if compact { 5.0 } else { 6.0 })
        .gap(if compact { 4.0 } else { 5.0 })
        .radius(6.0)
        .no_window_drag()
        .center_y()
        .focus_fill(Color::WHITE.alpha(0.08))
        .no_focus_ring()
        .focusable(true)
        .role("button")
        .label(label)
        .help(help)
        .expanded(active)
        .press_scale(0.97)
        .press_motion(
            Curve::tween(0.10, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .on_press(|s: &mut App, tx: &mut Tx| {
            if s.ai_activity_open {
                s.close_workspace_activity(tx);
            } else {
                s.open_workspace_activity(tx);
            }
        })
        .child(icon(&ic::CHECKLIST, 14.0).color(if active || has_activity {
            blue_soft()
        } else {
            text_low()
        }));
    if !compact {
        button = button.child(text("活动").font(ui(10.0, 520.0)).color(
            if active || has_activity {
                text_mid()
            } else {
                text_low()
            },
        ));
    }
    if let Some((summary, color)) = overall.compact_badge() {
        button = button.child(
            text(summary)
                .font(mono(7.4))
                .color(color)
                .px(4.0)
                .py(1.0)
                .radius(3.0)
                .fill(color.alpha(0.14)),
        );
    }
    if active {
        button
            .fill(Color::WHITE.alpha(0.075))
            .hover_fill(Color::WHITE.alpha(0.10))
    } else {
        button.hover_fill(Color::WHITE.alpha(0.06))
    }
}

fn title_icon_action(
    glyph: &'static Icon,
    label: &'static str,
    key: &'static str,
    active: bool,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let mut item = row()
        .key(key)
        .size(26.0, 26.0)
        .center()
        .radius(4.0)
        .no_window_drag()
        .focus_fill(Color::WHITE.alpha(0.08))
        .no_focus_ring()
        .focusable(true)
        .role("button")
        .label(label)
        .help(label)
        .press_scale(0.92)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .on_press(action)
        .child(icon(glyph, 15.0).color(if active { blue_soft() } else { text_low() }));
    item = if active {
        item.fill(Color::WHITE.alpha(0.075))
            .hover_fill(Color::WHITE.alpha(0.10))
    } else {
        item.hover_fill(Color::WHITE.alpha(0.07))
    };
    item
}

fn title_view_action(
    glyph: &'static Icon,
    label: &'static str,
    shortcut: &'static str,
    key: &'static str,
    active: bool,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let item = row()
        .key(key)
        .h(26.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .radius(4.0)
        .no_window_drag()
        .focus_fill(Color::WHITE.alpha(0.09))
        .no_focus_ring()
        .focusable(true)
        .role("tab")
        .label(label)
        .help(format!("切换到{label}视图（{shortcut}）"))
        .checked(active)
        .focus_selected(active)
        .press_scale(0.96)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .on_press(action)
        .child(icon(glyph, 13.0).color(if active { blue_soft() } else { text_low() }))
        .child(
            text(label)
                .font(ui(9.4, if active { 560.0 } else { 450.0 }))
                .color(if active { text_hi() } else { text_mid() }),
        );
    if active {
        item.fill(Color::WHITE.alpha(0.075))
            .hover_fill(Color::WHITE.alpha(0.10))
    } else {
        item.hover_fill(Color::WHITE.alpha(0.06))
    }
}

fn tool_stripe(s: &App, _k: &runes_kit::Kit) -> El {
    col()
        .key("left-tool-stripe")
        .w(TOOL_STRIPE_WIDTH)
        .h_full()
        .pt(4.0)
        .gap(3.0)
        .items_center()
        .child(stripe_button(
            &ic::FILETREE,
            "项目",
            s.sidebar_visible && s.sidebar_view == SidebarView::Explorer,
            "stripe-project",
            |s, _| s.toggle_explorer(),
        ))
        .child(stripe_button(
            &ic::MAGNIFYING_GLASS,
            "搜索",
            s.sidebar_visible && s.sidebar_view == SidebarView::Search,
            "stripe-search",
            |s, _| s.show_search(),
        ))
        .child(stripe_button(
            &own::GIT,
            "Git",
            s.sidebar_visible && s.sidebar_view == SidebarView::SourceControl,
            "stripe-git",
            |s, _| s.show_source_control(),
        ))
        .child(stripe_button(
            &ic::TERMINAL,
            "终端",
            s.bottom_open && s.bottom_tab == BottomPanelTab::Terminal,
            "stripe-terminal",
            |s, tx| {
                s.open_terminal_tab();
                s.focus_active_terminal(tx);
            },
        ))
        .child(el().grow(1.0))
        .child(stripe_button(
            &ic::COMMENT,
            "对话",
            s.workspace_mode == WorkspaceMode::Ai,
            "stripe-ai",
            |s, tx| s.enter_ai_mode(tx),
        ))
}

fn stripe_button(
    glyph: &'static Icon,
    label: &'static str,
    active: bool,
    key: &'static str,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let mut item = row()
        .key(key)
        .w(TOOL_STRIPE_WIDTH)
        .h(40.0)
        .center_y()
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(label)
        .help(label)
        .press_scale(0.94)
        .press_motion(
            Curve::tween(0.09, Easing::EASE_OUT),
            Curve::tween(0.16, Easing::EASE_OUT),
        )
        .on_press(action)
        .child(el().w(2.0).h(40.0).fill(if active {
            blue_soft()
        } else {
            Color::WHITE.alpha(0.0)
        }))
        .child(
            row()
                .grow(1.0)
                .h(40.0)
                .center()
                .child(icon(glyph, 17.0).color(if active { text_hi() } else { text_low() })),
        );
    item = if active {
        item.hover_fill(Color::WHITE.alpha(0.06))
    } else {
        item.hover_fill(Color::WHITE.alpha(0.055))
    };
    item
}

fn tool_window(s: &App, k: &runes_kit::Kit) -> El {
    match s.sidebar_view {
        SidebarView::Explorer => project_island(s, k),
        SidebarView::Search => search_sidebar(s, k),
        SidebarView::SourceControl => super::git_workspace::source_control_sidebar(s, k),
    }
}

fn tool_header(title: &'static str, key: &'static str, actions: Vec<El>) -> El {
    let mut header = row()
        .key(key)
        .w_full()
        .h(40.0)
        .pl(12.0)
        .pr(6.0)
        .gap(2.0)
        .center_y()
        .child(text(title).font(ui(11.5, 620.0)).color(text_hi()).grow(1.0));
    for action in actions {
        header = header.child(action);
    }
    header
}

fn panel_icon_action(
    glyph: &'static Icon,
    label: &'static str,
    key: &'static str,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .size(24.0, 24.0)
        .center()
        .radius(4.0)
        .hover_fill(Color::WHITE.alpha(0.065))
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.08))
        .no_focus_ring()
        .role("button")
        .label(label)
        .help(label)
        .on_press(action)
        .child(icon(glyph, 14.0).color(text_low()))
}

fn project_island(s: &App, k: &runes_kit::Kit) -> El {
    let actions = vec![
        panel_icon_action(&ic::PLUS, "新建文件", "project-new-file", |s, tx| {
            s.open_new_file_prompt(tx)
        }),
        panel_icon_action(
            &ic::FOLDER_ADD_LEFT,
            "新建目录",
            "project-new-directory",
            |s, tx| s.open_new_directory_prompt(tx),
        ),
        panel_icon_action(&ic::REFRESH, "刷新项目", "project-refresh", |s, _| {
            s.refresh_workspace()
        }),
    ];
    let mut island = col()
        .key("project-island")
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(0.0)
        .fill(panel())
        .clip_rounded(0.0)
        .child(tool_header("项目", "project-header", actions))
        .child(
            row().w_full().px(8.0).pb(7.0).child(
                TextInput::new(&s.tree_filter)
                    .label("筛选项目文件")
                    .placeholder("筛选文件…")
                    .width(None)
                    .clear_button()
                    .on_action(|s: &mut App, tx: &mut Tx| {
                        s.tree_filter.replace_text("");
                        s.apply_tree_filter();
                        let ring = tx.focus_visible();
                        tx.focus("project-filter", ring);
                        tx.animated();
                    })
                    .on_edit(|s: &mut App| &mut s.tree_filter)
                    .on_change(|s: &mut App, _| s.apply_tree_filter())
                    .build(k)
                    .key("project-filter"),
            ),
        );
    if s.workspace.is_none() {
        island = island.child(
            col().w_full().grow(1.0).padding(14.0).gap(8.0).child(
                text(s.workspace_error.clone().unwrap_or_else(|| {
                    "使用 --workspace <目录> 启动后即可浏览工程文件。".to_owned()
                }))
                .font(ui(10.5, 450.0))
                .color(text_low())
                .wrap(),
            ),
        );
    } else {
        island = island.child(project_tree_widget(s, k));
    }
    island = island
        .child(explorer_open_editors(s))
        .child(explorer_outline(s));
    let footer = s.workspace.as_ref().map_or_else(
        || "没有工作区".to_owned(),
        |workspace| workspace.snapshot().name.clone(),
    );
    island.child(
        row()
            .w_full()
            .h(28.0)
            .px(10.0)
            .gap(6.0)
            .center_y()
            .child(
                text(footer)
                    .font(ui(9.5, 470.0))
                    .color(text_low())
                    .grow(1.0)
                    .truncate(),
            )
            .child(
                text(format!(
                    "{} 项",
                    s.workspace
                        .as_ref()
                        .map_or(0, |workspace| workspace.snapshot().entries.len())
                ))
                .font(mono(8.6))
                .color(text_low()),
            ),
    )
}

fn explorer_section_header(
    title: &'static str,
    count: usize,
    open: bool,
    key: &'static str,
    toggle: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .w_full()
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.06))
        .no_focus_ring()
        .role("button")
        .label(title)
        .help(if open { "折叠分组" } else { "展开分组" })
        .hover_fill(Color::WHITE.alpha(0.045))
        .on_press(toggle)
        .child(
            icon(
                if open {
                    &ic::CHEVRON_DOWN
                } else {
                    &ic::CHEVRON_RIGHT
                },
                10.0,
            )
            .color(text_low()),
        )
        .child(
            text(title)
                .font(ui(8.8, 600.0))
                .color(text_mid())
                .grow(1.0)
                .truncate(),
        )
        .child(text(count.to_string()).font(mono(8.2)).color(text_low()))
}

fn explorer_open_editors(s: &App) -> El {
    let section = col()
        .key("explorer-open-editors")
        .w_full()
        .gap(0.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], line())
        .child(explorer_section_header(
            "打开的编辑器",
            s.documents.len(),
            s.explorer_open_editors_open,
            "explorer-open-editors-toggle",
            |s, _| s.explorer_open_editors_open = !s.explorer_open_editors_open,
        ));
    if !s.explorer_open_editors_open {
        return section;
    }
    if s.documents.is_empty() {
        return section.child(
            row()
                .w_full()
                .px(14.0)
                .pb(8.0)
                .child(text("尚未打开文件").font(ui(9.2, 430.0)).color(text_low())),
        );
    }
    let mut rows = col()
        .key("open-editors-list")
        .w_full()
        .gap(1.0)
        .px(6.0)
        .pb(6.0);
    for (index, document) in s.documents.iter().enumerate() {
        let active = s.active_tab == Some(index);
        let id = document.id.clone();
        let close_id = document.id.clone();
        let mut main = row()
            .key(format!("open-editor-{index}"))
            .grow(1.0)
            .min_w(0.0)
            .h(26.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(4.0)
            .fill(if active {
                blue().alpha(0.14)
            } else {
                Color::TRANSPARENT
            })
            .hover_fill(Color::WHITE.alpha(0.05))
            .focusable(true)
            .focus_fill(if active {
                blue().alpha(0.18)
            } else {
                Color::WHITE.alpha(0.06)
            })
            .no_focus_ring()
            .role("button")
            .label(format!("激活编辑器：{}", document.name))
            .on_press(move |s: &mut App, tx: &mut Tx| {
                s.activate_tab_by_id(&id);
                focus_active_editor(s, tx);
            })
            .child(icon(&ic::FILE_DOCUMENT, 12.0).color(language_color(document.language)))
            .child(
                text(document.name.clone())
                    .font(ui(9.6, if active { 520.0 } else { 430.0 }))
                    .color(if active { text_hi() } else { text_mid() })
                    .grow(1.0)
                    .truncate(),
            );
        if document.dirty() {
            main = main.child(el().size(6.0, 6.0).radius(3.0).fill(theme::warning()));
        }
        rows = rows.child(
            row()
                .key(format!("open-editor-row-{index}"))
                .w_full()
                .h(26.0)
                .gap(2.0)
                .center_y()
                .child(main)
                .child(
                    row()
                        .key(format!("open-editor-close-{index}"))
                        .size(20.0, 20.0)
                        .center()
                        .radius(4.0)
                        .hover_fill(Color::WHITE.alpha(0.08))
                        .focusable(true)
                        .focus_fill(Color::WHITE.alpha(0.08))
                        .no_focus_ring()
                        .role("button")
                        .label(format!("关闭编辑器：{}", document.name))
                        .help("关闭编辑器")
                        .on_press(move |s: &mut App, tx: &mut Tx| {
                            let group = s
                                .editor_group_containing(&close_id)
                                .unwrap_or_else(|| s.focused_editor_group());
                            s.focus_editor_group(group);
                            s.request_close_tab(index, tx);
                        })
                        .child(icon(&ic::CLOSE, 10.0).color(text_low())),
                ),
        );
    }
    section.child(
        col()
            .key("open-editors-scroll")
            .w_full()
            .max_h(150.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(rows),
    )
}

fn outline_kind_badge(kind: SymbolKind) -> (&'static str, Color) {
    match kind {
        SymbolKind::Function => ("F", blue_soft()),
        SymbolKind::Struct => ("S", amber()),
        SymbolKind::Class => ("C", amber()),
        SymbolKind::Interface => ("I", amber()),
        SymbolKind::Enum => ("E", amber()),
        SymbolKind::Type => ("T", amber()),
        SymbolKind::Constant => ("K", green()),
        SymbolKind::Variable => ("V", green()),
        SymbolKind::Namespace => ("N", text_mid()),
        SymbolKind::Heading => ("H", blue_soft()),
        SymbolKind::Section => ("§", blue_soft()),
        SymbolKind::Property => ("P", green()),
    }
}

pub(super) fn symbol_kind_display(kind: SymbolKind, depth: usize) -> String {
    match kind {
        SymbolKind::Struct => "结构体".to_owned(),
        SymbolKind::Class => "类".to_owned(),
        SymbolKind::Interface => "接口".to_owned(),
        SymbolKind::Enum => "枚举".to_owned(),
        SymbolKind::Type => "类型".to_owned(),
        SymbolKind::Function => "函数".to_owned(),
        SymbolKind::Constant => "常量".to_owned(),
        SymbolKind::Variable => "变量".to_owned(),
        SymbolKind::Namespace => "命名空间".to_owned(),
        SymbolKind::Heading => format!("{} 级标题", depth.saturating_add(1)),
        SymbolKind::Section => "节".to_owned(),
        SymbolKind::Property => "属性".to_owned(),
    }
}

pub(super) fn symbol_kind_shortcut(kind: SymbolKind, depth: usize) -> &'static str {
    if kind != SymbolKind::Heading {
        return "";
    }
    match depth {
        0 => "H1",
        1 => "H2",
        2 => "H3",
        3 => "H4",
        4 => "H5",
        _ => "H6",
    }
}

fn explorer_outline(s: &App) -> El {
    let symbols = s.active_outline_symbols();
    let section = col()
        .key("explorer-outline")
        .w_full()
        .gap(0.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], line())
        .child(explorer_section_header(
            "大纲",
            symbols.len(),
            s.explorer_outline_open,
            "explorer-outline-toggle",
            |s, _| s.explorer_outline_open = !s.explorer_outline_open,
        ));
    if !s.explorer_outline_open {
        return section;
    }
    if s.active_document().is_none() {
        return section.child(
            row().w_full().px(14.0).pb(8.0).child(
                text("打开文件后显示符号大纲")
                    .font(ui(9.2, 430.0))
                    .color(text_low()),
            ),
        );
    }
    if symbols.is_empty() {
        return section.child(
            row().w_full().px(14.0).pb(8.0).child(
                text("当前文件没有可显示的符号")
                    .font(ui(9.2, 430.0))
                    .color(text_low()),
            ),
        );
    }
    let mut rows = col().key("outline-list").w_full().gap(1.0).px(6.0).pb(6.0);
    for (index, symbol) in symbols.iter().take(200).enumerate() {
        let (glyph, color) = outline_kind_badge(symbol.kind);
        let relative_path = symbol.path.clone();
        let byte_start = symbol.byte_start;
        let name = symbol.name.clone();
        rows = rows.child(
            row()
                .key(format!("outline-symbol-{index}"))
                .w_full()
                .h(25.0)
                .pl(8.0 + symbol.depth.min(8) as f32 * 10.0)
                .pr(8.0)
                .gap(7.0)
                .center_y()
                .radius(4.0)
                .hover_fill(Color::WHITE.alpha(0.05))
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.06))
                .no_focus_ring()
                .role("button")
                .label(format!("跳转到符号：{}", symbol.name))
                .help(format!(
                    "{} · 第 {} 行",
                    symbol_kind_display(symbol.kind, symbol.depth),
                    symbol.line
                ))
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    if s.open_relative_path(relative_path.clone(), Some(byte_start)) {
                        focus_active_editor(s, tx);
                        s.notice = Some(format!("已跳转到 {name}"));
                    }
                })
                .child(
                    row()
                        .size(15.0, 15.0)
                        .center()
                        .radius(3.0)
                        .fill(color.alpha(0.16))
                        .child(text(glyph).font(ui(7.6, 650.0)).color(color)),
                )
                .child(
                    text(symbol.name.clone())
                        .font(ui(9.6, 440.0))
                        .color(text_mid())
                        .grow(1.0)
                        .truncate(),
                )
                .child(
                    text(symbol.line.to_string())
                        .font(mono(8.2))
                        .color(text_low()),
                ),
        );
    }
    section.child(
        col()
            .key("outline-scroll")
            .w_full()
            .max_h(180.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(rows),
    )
}

pub(super) fn project_tree_widget(s: &App, k: &runes_kit::Kit) -> El {
    let row_height = k.text_size(24.0);
    let tree = Tree::new(
        |s: &App| &s.project_tree,
        |s: &mut App| &mut s.project_tree,
        FileNode::label,
    )
    .name("项目文件")
    .row(|node, row| {
        let mut item = TreeItem::file(node, row);
        if let Some(data) = node.data.as_ref() {
            if let Some(language) = data.language {
                item = item.icon_color(language_color(language));
            }
            if let Some(kind) = data.git {
                let color = git_change_color(kind);
                item = if node.dir {
                    item.dot(color).badge(data.git_count.to_string())
                } else {
                    item.label_color(color).badge(git_change_badge(kind))
                };
            }
        }
        item
    })
    .scroll_bar(true)
    .on_toggle(|s: &mut App, id, open, _| {
        let path = PathBuf::from(id);
        if open {
            s.collapsed_directories.remove(&path);
        } else {
            s.collapsed_directories.insert(path);
        }
    })
    .on_open(|s: &mut App, id, tx| {
        let path = PathBuf::from(id);
        if s.open_relative_path(path, None) {
            focus_active_editor(s, tx);
        }
    })
    .on_menu(|s: &mut App, id, point, _| {
        s.project_tree.select(id);
        s.project_menu = Some((PathBuf::from(id), point));
    })
    .build(s, k)
    .key("project-tree")
    .w_full()
    .grow(1.0)
    .min_h(0.0);
    let mut zone = col()
        .key("project-tree-drop-zone")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .claims_drag_axis(false)
        .drag_threshold(6.0)
        .on_drag(|s: &mut App, drag, tx| s.drag_project_entry(drag, tx))
        .child(tree);
    if let Some(drag) = s.project_tree_drag.as_ref() {
        if let Some(row) = drag.target_row {
            let top = row as f32 * row_height - drag.scroll_offset;
            if top + row_height > 0.0 && top < drag.viewport_height {
                let allowed = drag.target.is_some();
                let accent = if allowed { blue() } else { red() };
                zone = zone.child(
                    el().key("project-tree-drop-indicator")
                        .pin(Some(4.0), Some(top), Some(4.0), None)
                        .h(row_height)
                        .radius(4.0)
                        .fill(accent.alpha(if allowed { 0.16 } else { 0.07 }))
                        .border(1.0, accent.alpha(if allowed { 0.72 } else { 0.42 }))
                        .wheel_passes_below()
                        .a11y_hidden(),
                );
            }
        } else if matches!(drag.target, Some(super::ProjectDropTarget::Root)) {
            let rows_bottom = s.project_tree.visible_len() as f32 * row_height - drag.scroll_offset;
            if rows_bottom >= 0.0 && rows_bottom <= drag.viewport_height {
                let top = rows_bottom.min((drag.viewport_height - 3.0).max(0.0));
                zone = zone.child(
                    el().key("project-tree-root-drop-indicator")
                        .pin(Some(6.0), Some(top), Some(6.0), None)
                        .h(2.0)
                        .radius(1.0)
                        .fill(blue())
                        .wheel_passes_below()
                        .a11y_hidden(),
                );
            }
        }
        zone = zone.child(project_tree_drag_hint(drag));
    }
    zone
}

fn project_tree_drag_hint(drag: &super::ProjectTreeDrag) -> El {
    let allowed = drag.target.is_some();
    row()
        .key("project-tree-drag-hint")
        .pin(None, None, Some(8.0), Some(8.0))
        .max_w(220.0)
        .px(9.0)
        .py(5.0)
        .radius(7.0)
        .fill(panel_raised())
        .border(1.0, if allowed { blue().alpha(0.58) } else { line() })
        .wheel_passes_below()
        .a11y_hidden()
        .child(
            text(drag.message.clone())
                .font(ui(9.4, 520.0))
                .color(if allowed { text_hi() } else { text_mid() })
                .truncate(),
        )
}

fn language_color(language: super::Language) -> Color {
    use super::Language;
    match language {
        Language::TypeScript | Language::JavaScript => Color::srgb(0x6DA8F8),
        Language::Rust => Color::srgb(0xD9A06F),
        Language::Json | Language::Json5 | Language::CMake => Color::srgb(0xD7C76B),
        Language::Markdown => Color::srgb(0x78B5E6),
        Language::C | Language::Cpp => Color::srgb(0x9C9FE8),
        Language::Toml => Color::srgb(0xC78CD9),
        Language::Text => text_low(),
    }
}

fn git_change_badge(kind: GitChangeKind) -> &'static str {
    match kind {
        GitChangeKind::Modified => "M",
        GitChangeKind::Added => "A",
        GitChangeKind::Deleted => "D",
        GitChangeKind::Renamed => "R",
        GitChangeKind::Copied => "C",
        GitChangeKind::TypeChanged => "T",
        GitChangeKind::Unmerged => "!",
        GitChangeKind::Untracked => "U",
        GitChangeKind::Other => "•",
    }
}

fn git_change_color(kind: GitChangeKind) -> Color {
    match kind {
        GitChangeKind::Added | GitChangeKind::Copied | GitChangeKind::Untracked => green(),
        GitChangeKind::Deleted | GitChangeKind::Unmerged => red(),
        GitChangeKind::Renamed => blue(),
        GitChangeKind::Modified | GitChangeKind::TypeChanged | GitChangeKind::Other => amber(),
    }
}

fn center_workbench(
    s: &App,
    k: &runes_kit::Kit,
    content_height: f32,
    tabbar_widths: [Option<f32>; 2],
) -> El {
    let editor_island_height = if s.bottom_open {
        ((content_height - 1.0) * (1.0 - s.pane_layout.editor_bottom)).max(180.0)
    } else {
        content_height
    };
    let editor = if s.git_aux.has_diff() {
        super::git_workspace::diff_island(s, k)
    } else {
        editor_area(s, k, editor_island_height, tabbar_widths)
    };
    let editor = if !s.git_aux.has_diff()
        && s.markdown_preview_active()
        && let Some(preview) = markdown_preview_island(s, k)
    {
        SplitPane::horizontal(s.pane_layout.markdown_preview, editor, preview)
            .key("markdown-preview-split")
            .min_sizes(260.0, 220.0)
            .label("调整 Markdown 预览宽度")
            .tab_stop(true)
            .divider_width(1.0)
            .handle_size(7.0)
            .divider_color(line())
            .active_color(blue())
            .on_change(|s: &mut App, ratio| {
                s.pane_layout.markdown_preview = ratio.clamp(0.26, 0.74);
            })
            .on_double_press(|s: &mut App| {
                s.pane_layout.markdown_preview = PaneLayout::DEFAULT_MARKDOWN_PREVIEW;
            })
            .build(k)
            .grow(1.0)
            .min_w(0.0)
            .min_h(0.0)
    } else {
        editor
    };
    let mut workbench = col()
        .key("center-workbench")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0);
    if s.bottom_open {
        let split = SplitPane::vertical(
            1.0 - s.pane_layout.editor_bottom,
            editor,
            bottom_panel(s, k),
        )
        .key("editor-bottom-split")
        .min_sizes(180.0, 112.0)
        .label("调整底部面板高度")
        .tab_stop(true)
        .divider_width(1.0)
        .handle_size(7.0)
        .divider_color(line())
        .active_color(blue())
        .on_change(|s: &mut App, ratio| {
            s.pane_layout.editor_bottom = (1.0 - ratio).clamp(0.14, 0.62);
        })
        .on_double_press(|s: &mut App| {
            s.pane_layout.editor_bottom = PaneLayout::DEFAULT_EDITOR_BOTTOM;
        })
        .build(k);
        workbench = workbench.child(split.grow(1.0).min_w(0.0).min_h(0.0));
    } else {
        workbench = workbench.child(editor.grow(1.0).min_h(0.0));
    }
    workbench
}

fn markdown_preview_island(s: &App, k: &runes_kit::Kit) -> Option<El> {
    let index = s.active_tab?;
    let document = s.documents.get(index)?;
    if document.language != Language::Markdown {
        return None;
    }
    let markdown_base_dir = s.workspace_root().map(|root| {
        document
            .relative_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map_or_else(|| root.to_path_buf(), |parent| root.join(parent))
    });
    let markdown_images_dir = markdown_base_dir.clone();
    let markdown_links_dir = markdown_base_dir.clone();
    let markdown_frames_dir = markdown_base_dir;
    let header = row()
        .key("markdown-preview-header")
        .w_full()
        .h(38.0)
        .px(10.0)
        .gap(7.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], line())
        .child(icon(&ic::EYE, 13.0).color(blue_soft()))
        .child(
            text("Markdown 实时预览")
                .font(ui(10.0, 600.0))
                .color(text_hi())
                .truncate()
                .grow(1.0),
        )
        .child(
            text("实时")
                .font(ui(8.2, 560.0))
                .color(green())
                .px(6.0)
                .py(2.0)
                .radius(4.0)
                .fill(green().alpha(0.12)),
        )
        .child(
            row()
                .key("markdown-preview-close")
                .size(24.0, 24.0)
                .center()
                .radius(4.0)
                .hover_fill(Color::WHITE.alpha(0.08))
                .press_scale(0.92)
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.08))
                .no_focus_ring()
                .role("button")
                .label("关闭 Markdown 预览")
                .help("关闭 Markdown 预览（⇧⌘V）")
                .on_press(|s: &mut App, _tx: &mut Tx| {
                    s.markdown_preview = false;
                })
                .child(icon(&ic::XMARK_SMALL, 11.0).color(text_low())),
        );
    let body = if document.edit.text.trim().is_empty() {
        col()
            .key("markdown-preview-empty")
            .w_full()
            .grow(1.0)
            .center()
            .gap(8.0)
            .child(icon(&ic::EYE, 24.0).color(text_low()))
            .child(
                text("开始输入 Markdown，预览会实时更新")
                    .font(ui(10.0, 480.0))
                    .color(text_low()),
            )
    } else {
        col()
            .key("markdown-preview-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(col().w_full().padding(18.0).child({
                let markdown = Markdown::new(document.edit.text.clone())
                    .key("markdown-preview-document")
                    .selectable(true)
                    .copy_source(true)
                    .scroll_wide(true)
                    .wrap_anywhere(true)
                    .on_link_tx(move |s: &mut App, url: &str, tx: &mut Tx| {
                        s.open_markdown_link_at(markdown_links_dir.as_deref(), url, tx)
                    })
                    .images(super::markdown_image_resolver(
                        s.image_cache.clone(),
                        s.markdown_images.clone(),
                        markdown_images_dir,
                    ))
                    .missing_image(runes_kit::MissingImage::AltText)
                    .image_frame(move |el, frame| {
                        let destination = frame.src.to_owned();
                        let base_dir = markdown_frames_dir.clone();
                        el.focusable(true)
                            .focus_fill(Color::WHITE.alpha(0.04))
                            .no_focus_ring()
                            .on_press(move |s: &mut App, tx: &mut Tx| {
                                s.open_markdown_link_at(base_dir.as_deref(), &destination, tx);
                            })
                    })
                    .on_task_tx(
                        |s: &mut App, _key: &str, offset: usize, checked: bool, tx: &mut Tx| {
                            s.toggle_markdown_task(offset, checked, tx);
                        },
                    );
                super::markdown_code_frames(markdown, "markdown-preview-document", None)
                    .build(k)
                    .w_full()
            }))
    };
    Some(
        col()
            .key("markdown-preview-island")
            .w_full()
            .h_full()
            .min_h(0.0)
            .radius(0.0)
            .fill(editor_bg())
            .clip_rounded(0.0)
            .child(header)
            .child(body),
    )
}

fn editor_area(
    s: &App,
    k: &runes_kit::Kit,
    island_height: f32,
    tabbar_widths: [Option<f32>; 2],
) -> El {
    if s.editor_split.is_none() {
        return editor_island_for_group(
            s,
            k,
            island_height,
            tabbar_widths[0],
            EditorGroup::Primary,
        );
    }
    let primary =
        editor_island_for_group(s, k, island_height, tabbar_widths[0], EditorGroup::Primary);
    let secondary = editor_island_for_group(
        s,
        k,
        island_height,
        tabbar_widths[1],
        EditorGroup::Secondary,
    );
    SplitPane::horizontal(s.pane_layout.editor_split, primary, secondary)
        .key("editor-groups-split")
        .min_sizes(220.0, 220.0)
        .label("调整两个编辑区的宽度")
        .tab_stop(true)
        .divider_width(1.0)
        .handle_size(7.0)
        .divider_color(line())
        .active_color(blue())
        .on_change(|s: &mut App, ratio| {
            s.pane_layout.editor_split = ratio.clamp(0.28, 0.72);
        })
        .on_double_press(|s: &mut App| {
            s.pane_layout.editor_split = PaneLayout::DEFAULT_EDITOR_SPLIT;
        })
        .build(k)
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .w_full()
}

fn editor_island_for_group(
    s: &App,
    k: &runes_kit::Kit,
    island_height: f32,
    tabbar_width: Option<f32>,
    group: EditorGroup,
) -> El {
    let tab = s.editor_group_tab(group);
    let focused = s.editor_split.is_none() || s.focused_editor_group() == group;
    let breadcrumb_height = if tab.is_some() {
        BREADCRUMB_HEIGHT
    } else {
        0.0
    };
    let find_query_height = if focused && s.find.open { 38.0 } else { 0.0 };
    let find_replace_height = if focused && s.find.open && s.find.replace_open {
        38.0
    } else {
        0.0
    };
    let external_height = if focused
        && tab
            .and_then(|index| s.documents.get(index))
            .is_some_and(|document| document.external_change)
    {
        30.0
    } else {
        0.0
    };
    let quick_edit_height = if focused {
        tab.and_then(|index| super::quick_edit::bar_height(s, index))
            .unwrap_or(0.0)
    } else {
        0.0
    };
    let chrome_height = TABBAR_HEIGHT
        + breadcrumb_height
        + find_query_height
        + find_replace_height
        + external_height
        + quick_edit_height;
    let editor_height = (island_height - chrome_height).max(120.0);

    let mut island = col()
        .key(format!("editor-island-{}", group.key()))
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(0.0)
        .fill(editor_bg())
        .clip_rounded(0.0)
        .child(editor_tabbar(s, k, tabbar_width, group, tab));
    if let Some(index) = tab {
        island = island.child(editor_breadcrumb(s, index, group));
    }
    if focused && s.find.open {
        island = island.child(find_bar(s, k));
        if s.find.replace_open {
            island = island.child(replace_bar(s, k));
        }
    }
    let Some(index) = tab else {
        let empty_key = format!("editor-empty-{}", group.key());
        let focus_key = empty_key.clone();
        let is_secondary = group == EditorGroup::Secondary && s.editor_split.is_some();
        return island.child(
            col()
                .key(empty_key)
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .center()
                .gap(10.0)
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.03))
                .no_focus_ring()
                .role("button")
                .label(if is_secondary {
                    "聚焦右侧空白编辑组"
                } else {
                    "聚焦编辑器"
                })
                .hover_fill(Color::WHITE.alpha(0.025))
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    if s.editor_split.is_some() {
                        s.focus_editor_group(group);
                        tx.focus(focus_key.clone(), true);
                    } else {
                        s.focus_editor(tx);
                    }
                })
                .child(icon(&ic::FILETREE, 26.0).color(text_low()))
                .child(
                    text(if is_secondary {
                        "在此打开文件"
                    } else {
                        "未打开文件"
                    })
                    .font(ui(12.0, 560.0))
                    .color(text_hi()),
                )
                .child(
                    text(if is_secondary {
                        "点击此处聚焦，然后从项目树或 ⌘P 打开文件"
                    } else {
                        "⌘P 快速打开  ·  ⌘N 新建文件  ·  ⇧⌘F 搜索"
                    })
                    .font(ui(9.5, 440.0))
                    .color(text_low()),
                ),
        );
    };
    let Some(document) = s.documents.get(index) else {
        return island;
    };
    if focused && document.external_change {
        island = island.child(
            row()
                .w_full()
                .h(32.0)
                .px(12.0)
                .gap(7.0)
                .center_y()
                .fill(theme::warning().alpha(0.10))
                .child(icon(&ic::WARNING, 13.0).color(theme::warning()))
                .child(
                    text("磁盘文件已被外部修改")
                        .font(ui(10.0, 500.0))
                        .color(theme::warning())
                        .grow(1.0)
                        .truncate(),
                )
                .child(
                    Button::new("保留我的更改")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut App, tx: &mut Tx| {
                            s.keep_buffer_over_external_change(index, tx)
                        })
                        .build(k)
                        .key("external-change-keep"),
                )
                .child(
                    Button::new("重新加载")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut App, tx: &mut Tx| {
                            s.request_revert_document(index, tx)
                        })
                        .build(k)
                        .key("external-change-reload"),
                ),
        );
    }
    if quick_edit_height > 0.0
        && let Some(quick_edit) = super::quick_edit::bar(s, k, index)
    {
        island = island.child(quick_edit);
    }
    let Some(surface) = editor_surface_in_group(s, k, index, editor_height, Some(group), focused)
    else {
        return island;
    };
    island = island.child(surface);
    if focused && s.completion.is_some() {
        island = island.child(completion_popup(
            s,
            chrome_height,
            tabbar_width.unwrap_or(680.0),
        ));
    }
    island
}

pub(super) fn editor_surface(s: &App, k: &runes_kit::Kit, index: usize, height: f32) -> Option<El> {
    editor_surface_in_group(s, k, index, height, None, true)
}

fn editor_surface_in_group(
    s: &App,
    k: &runes_kit::Kit,
    index: usize,
    height: f32,
    group: Option<EditorGroup>,
    focused: bool,
) -> Option<El> {
    let document = s.documents.get(index)?;
    let document_id = document.id.clone();
    let hover_group = group.unwrap_or(EditorGroup::Primary);
    let mut highlights = Vec::new();
    if focused
        && s.editor_settings.highlight_occurrences
        && !s.find.open
        && document.edit.text.len() <= MAX_OCCURRENCE_HIGHLIGHT_BYTES
        && let Some(occurrences) = find_text_occurrences(
            &document.edit.text,
            document.edit.anchor,
            document.edit.focus,
            MAX_OCCURRENCE_MATCHES,
        )
    {
        let selected = document
            .edit
            .carets()
            .into_iter()
            .map(|caret| caret.range())
            .filter(|(start, end)| start < end)
            .collect::<Vec<_>>();
        highlights.extend(occurrences.ranges.into_iter().filter_map(|range| {
            let covered = selected
                .iter()
                .any(|&(start, end)| range.start < end && start < range.end);
            (!covered).then(|| {
                TextHighlight::new(range, blue().alpha(0.13))
                    .pad(0.75)
                    .radius(2.0)
                    .vpad(0.0)
                    .ring(blue().alpha(0.24), 0.5)
            })
        }));
    }
    if focused {
        highlights.extend(
            s.find
                .matches
                .iter()
                .enumerate()
                .map(|(match_index, range)| {
                    k.find_highlight(
                        range.clone(),
                        match_index == s.find.current.min(s.find.matches.len().saturating_sub(1)),
                    )
                }),
        );
    }
    if let Some(popup) = s.visible_hover_popup()
        && popup.group == hover_group
        && popup.path == document.relative_path
        && let Some((start, end)) = popup.range
    {
        highlights.push(TextHighlight::new(start..end, blue().alpha(0.16)));
    }
    let focus_group = group;
    let breakpoint_path = document.relative_path.clone();
    let folds = document
        .folds
        .ranges()
        .iter()
        .map(|range| FoldRange::new(range.start_line, range.end_line, range.collapsed))
        .collect::<Vec<_>>();
    let diagnostic_fills = diagnostic_line_fills(s, document);
    let mut view_edit = document.edit.clone();
    view_edit.focused = editor_should_request_focus(
        view_edit.focused,
        s.editor_split.is_none() || focused,
        s.editor_can_own_focus(),
    );
    let mut editor = CodeEditor::new(&view_edit)
        .language(document.language.editor_id())
        .label(format!("编辑器：{}", document.name))
        .style(mono(s.editor_settings.font_size))
        .line_numbers(s.editor_settings.show_line_numbers)
        .wrap(s.editor_settings.word_wrap)
        .tab_width(s.editor_settings.tab_width)
        .use_tabs(s.editor_settings.use_tabs)
        .highlight_active_line(s.editor_settings.highlight_active_line && focused)
        .highlight_matching_brackets(s.editor_settings.highlight_matching_brackets && focused)
        .gutter_line_selection(true)
        .auto_indent(s.editor_settings.auto_indent)
        .auto_close_pairs(s.editor_settings.auto_close_pairs)
        .reveal_caret_on_focus(true)
        .multi_caret_click(rune::MultiCaretClick::Alt)
        .padding(12.0, 10.0)
        .on_edit(move |s: &mut App| &mut s.documents[index].edit)
        .on_input_press(move |s: &mut App, press, tx| {
            if let Some(offset) =
                definition_click_offset(press.mods(), press.clicks(), press.glyph_offset())
                && s.prepare_definition_click(index, group, offset)
            {
                tx.focus_in(s.editor_focus_key(index), "input", true);
                s.go_to_definition(tx);
                return true;
            }
            s.begin_pointer_cursor_history(index);
            s.cancel_completion_ui();
            s.cancel_hover_ui();
            false
        })
        .on_input_selection(move |s: &mut App, _tx| {
            s.observe_pointer_cursor_history(index);
        })
        .on_input_paste(move |s: &mut App, content, _| s.paste_into_editor(index, content))
        .on_change(move |s: &mut App, _| {
            let keep_completion = s.completion.is_some();
            s.editor_content_changed(index, keep_completion);
        })
        .on_focus_change(move |s: &mut App, focused, _| {
            if focused {
                if let Some(group) = focus_group {
                    s.focus_editor_group(group);
                }
            } else {
                s.cancel_signature_help_ui();
            }
        })
        .on_gutter_press(move |s: &mut App, event, _tx| {
            if event.phase == runes_kit::GutterPhase::Down
                && event.clicks == 1
                && !event.mods.alt
                && !event.mods.shift
                && !event.mods.cmd
                && !event.mods.ctrl
            {
                s.debug_toggle_breakpoint_at(&breakpoint_path, event.line_number() as u64);
            }
            false
        })
        .on_fold_toggle(move |s: &mut App, line, tx| {
            if let Some(document) = s.documents.get_mut(index) {
                document.folds.toggle(line);
            }
            focus_active_editor(s, tx);
        })
        .layout_handle(s.editor_layout_handle(hover_group))
        .field_menu(
            move |s: &mut App, context, menu| {
                let has_selection = context.selection().0 < context.selection().1;
                let can_select_occurrences = s.documents.get(index).is_some_and(|document| {
                    find_text_occurrences(
                        &document.edit.text,
                        document.edit.anchor,
                        document.edit.focus,
                        1,
                    )
                    .is_some()
                });
                let can_comment = s
                    .documents
                    .get(index)
                    .is_some_and(|document| document.language.line_comment().is_some());
                let can_block_comment = s
                    .documents
                    .get(index)
                    .is_some_and(|document| document.language.block_comment().is_some());
                let can_indent = s.documents.get(index).is_some_and(|document| {
                    document
                        .edit
                        .text
                        .lines()
                        .any(|line| !line.trim().is_empty())
                });
                let can_outdent = s.documents.get(index).is_some_and(|document| {
                    document
                        .edit
                        .text
                        .lines()
                        .any(|line| line.starts_with([' ', '\t']))
                });
                let can_join = s
                    .documents
                    .get(index)
                    .is_some_and(|document| document.edit.text.contains(['\n', '\r']));
                let can_expand = s.documents.get(index).is_some_and(|document| {
                    !document.edit.text.is_empty() && !document.edit.has_extra_carets()
                });
                let can_shrink = s.documents.get(index).is_some_and(|document| {
                    !document.edit.has_extra_carets()
                        && (document.edit.anchor != document.edit.focus
                            || !document.smart_selection.previous.is_empty())
                });
                let can_expand_line = s
                    .documents
                    .get(index)
                    .is_some_and(|document| !document.edit.text.is_empty());
                let can_add_cursors_to_line_ends = s.documents.get(index).is_some_and(|document| {
                    document.edit.anchor != document.edit.focus
                        || document
                            .edit
                            .secondary_carets()
                            .any(|(anchor, focus, _)| anchor != focus)
                });
                let can_column_select = s
                    .documents
                    .get(index)
                    .is_some_and(|document| document.edit.text.contains(['\n', '\r']));
                let can_match_bracket = s.documents.get(index).is_some_and(|document| {
                    !document.edit.has_extra_carets()
                        && match_bracket(&document.edit.text, document.edit.focus).is_some()
                });
                let can_format = s.documents.get(index).is_some_and(|document| {
                    matches!(
                        document.language,
                        Language::TypeScript | Language::JavaScript
                    )
                });
                let can_sort = s
                    .documents
                    .get(index)
                    .is_some_and(|document| document.edit.text.lines().count() > 1);
                let can_run_in_terminal = s.documents.get(index).is_some_and(|document| {
                    terminal_command_from_selection(
                        &document.edit.text,
                        document.edit.anchor,
                        document.edit.focus,
                    )
                    .is_some()
                });
                let can_add_ai_line_comment = s
                    .documents
                    .get(index)
                    .is_some_and(|document| !document.edit.text.is_empty());
                extend_editor_context_menu(
                    menu,
                    EditorContextMenuState {
                        word_wrap: s.editor_settings.word_wrap,
                        has_selection,
                        can_select_occurrences,
                        can_comment,
                        can_block_comment,
                        can_indent,
                        can_outdent,
                        can_join,
                        can_expand,
                        can_shrink,
                        can_expand_line,
                        can_add_cursors_to_line_ends,
                        can_column_select,
                        can_match_bracket,
                        can_format,
                        can_sort,
                        can_run_in_terminal,
                        can_add_ai_line_comment,
                    },
                )
            },
            move |s: &mut App, picked, _context, tx| {
                if let Some(group) = focus_group {
                    s.activate_tab_in_editor_group(group, &document_id);
                } else {
                    s.activate_tab_by_id(&document_id);
                }
                match picked {
                    "ide:toggle-comment" => s.toggle_active_line_comment(),
                    "ide:toggle-block-comment" => s.toggle_active_block_comment(),
                    "ide:indent-lines" => s.indent_active_lines(true),
                    "ide:outdent-lines" => s.indent_active_lines(false),
                    "ide:join-lines" => s.join_active_lines(),
                    "ide:expand-selection" => s.update_active_selection(true),
                    "ide:shrink-selection" => s.update_active_selection(false),
                    "ide:expand-line-selection" => s.expand_active_line_selection(),
                    "ide:add-cursors-to-line-ends" => s.add_cursors_to_selected_line_ends(),
                    "ide:column-select-up" => s.step_active_column_selection(-1),
                    "ide:column-select-down" => s.step_active_column_selection(1),
                    "ide:go-to-matching-bracket" => s.go_to_matching_bracket(),
                    "ide:select-all-occurrences" => s.select_all_occurrences(),
                    "ide:format-document" => s.format_active(),
                    "ide:run-selection-terminal" => {
                        s.run_selection_in_terminal(tx);
                        return;
                    }
                    "ide:transform-upper" => s.transform_active_case(TextCase::Upper),
                    "ide:transform-lower" => s.transform_active_case(TextCase::Lower),
                    "ide:transform-title" => s.transform_active_case(TextCase::Title),
                    "ide:sort-lines-asc" => s.sort_active_lines(false),
                    "ide:sort-lines-desc" => s.sort_active_lines(true),
                    "ide:trim-trailing-whitespace" => s.trim_active_trailing_whitespace(),
                    "ide:toggle-wrap" => s.toggle_word_wrap(),
                    "ide:toggle-fold" => s.toggle_fold_at_cursor(),
                    "ide:fold-all" => s.fold_all(),
                    "ide:unfold-all" => s.unfold_all(),
                    "ide:quick-edit-ai" => {
                        s.open_quick_edit(tx);
                        return;
                    }
                    "ide:ask-ai-selection" => {
                        s.ask_ai_about_selection(tx);
                        return;
                    }
                    "ide:ai-review-selection" => {
                        s.ask_ai_about_selection_with(AiSelectionAction::Review, tx);
                        return;
                    }
                    "ide:ai-refactor-selection" => {
                        s.ask_ai_about_selection_with(AiSelectionAction::Refactor, tx);
                        return;
                    }
                    "ide:ai-test-selection" => {
                        s.ask_ai_about_selection_with(AiSelectionAction::Tests, tx);
                        return;
                    }
                    "ide:ai-document-selection" => {
                        s.ask_ai_about_selection_with(AiSelectionAction::Document, tx);
                        return;
                    }
                    "ide:add-selection-context" => s.add_active_selection_to_ai_context(),
                    "ide:add-file-context" => s.add_active_file_to_ai_context(),
                    "ide:add-ai-line-comment" => {
                        s.open_ai_line_comment_prompt(tx);
                        return;
                    }
                    "ide:go-to-definition" => s.go_to_definition(tx),
                    "ide:find-references" => s.find_all_references(tx),
                    "ide:rename-symbol" => s.open_symbol_rename_prompt(tx),
                    "ide:quick-fix" => s.open_code_actions(tx),
                    "ide:toggle-breakpoint" => s.debug_toggle_active_breakpoint(),
                    "ide:start-debug" => s.debug_start_or_continue(),
                    "ide:stop-debug" => s.debug_stop(),
                    _ => return,
                }
                focus_active_editor(s, tx);
            },
        )
        .plain()
        .internal_scroll(true)
        .scroll_bar(true)
        .height(height);
    if !folds.is_empty() {
        editor = editor.folds(&folds);
    }
    if !highlights.is_empty() {
        editor = editor.text_highlights(highlights);
    }
    if !diagnostic_fills.is_empty() {
        editor = editor.line_fills(diagnostic_fills);
    }
    let mut surface = editor
        .build(k)
        .key(
            if s.editor_split.is_some()
                && let Some(group) = group
            {
                format!("code-editor-{}-{index}", group.key())
            } else {
                format!("code-editor-{index}")
            },
        )
        .w_full()
        .min_h(0.0)
        .no_focus_ring();
    surface = surface
        .on_hover_change(move |s: &mut App, inside, tx| {
            if !inside {
                s.update_editor_hover(hover_group, index, None, tx);
            }
        })
        .on_pointer_move_local(move |s: &mut App, event, tx| {
            let offset =
                s.hover_byte_at_pointer(hover_group, index, event.window_x, event.window_y);
            s.update_editor_hover(hover_group, index, offset, tx);
        });
    if focused {
        surface = surface.on_key_preview(|s: &mut App, event: &KeyEvent, _tx: &mut Tx| {
            handle_completion_key(s, event)
        });
    }
    Some(surface)
}

fn definition_click_offset(
    mods: rune::Mods,
    clicks: u32,
    glyph_offset: Option<usize>,
) -> Option<usize> {
    definition_click_offset_on(
        mods,
        clicks,
        glyph_offset,
        cfg!(any(target_os = "macos", target_os = "ios")),
    )
}

fn definition_click_offset_on(
    mods: rune::Mods,
    clicks: u32,
    glyph_offset: Option<usize>,
    apple_platform: bool,
) -> Option<usize> {
    if clicks != 1 || !mods.cmd || mods.alt || mods.shift {
        return None;
    }
    if apple_platform && mods.ctrl {
        return None;
    }
    glyph_offset
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EditorContextMenuState {
    word_wrap: bool,
    has_selection: bool,
    can_select_occurrences: bool,
    can_comment: bool,
    can_block_comment: bool,
    can_indent: bool,
    can_outdent: bool,
    can_join: bool,
    can_expand: bool,
    can_shrink: bool,
    can_expand_line: bool,
    can_add_cursors_to_line_ends: bool,
    can_column_select: bool,
    can_match_bracket: bool,
    can_format: bool,
    can_sort: bool,
    can_run_in_terminal: bool,
    can_add_ai_line_comment: bool,
}

fn extend_editor_context_menu(menu: PopupMenu, state: EditorContextMenuState) -> PopupMenu {
    menu.item(
        PopupItem::new("ide:toggle-comment", "切换行注释")
            .enabled(state.can_comment)
            .key_equivalent(menu_shortcut("mod+/")),
    )
    .item(
        PopupItem::new("ide:toggle-block-comment", "切换块注释")
            .enabled(state.can_block_comment)
            .key_equivalent(menu_shortcut("alt+shift+a")),
    )
    .item(
        PopupItem::new("ide:indent-lines", "增加行缩进")
            .enabled(state.can_indent)
            .key_equivalent(menu_shortcut("ctrl+]")),
    )
    .item(
        PopupItem::new("ide:outdent-lines", "减少行缩进")
            .enabled(state.can_outdent)
            .key_equivalent(menu_shortcut("ctrl+[")),
    )
    .item(
        PopupItem::new("ide:join-lines", "合并行")
            .enabled(state.can_join)
            .key_equivalent(menu_shortcut("ctrl+j")),
    )
    .item(
        PopupItem::new("ide:expand-selection", "扩展选区")
            .enabled(state.can_expand)
            .key_equivalent(menu_shortcut("alt+shift+right")),
    )
    .item(
        PopupItem::new("ide:shrink-selection", "缩小选区")
            .enabled(state.can_shrink)
            .key_equivalent(menu_shortcut("alt+shift+left")),
    )
    .item(
        PopupItem::new("ide:expand-line-selection", "扩展为整行选区")
            .enabled(state.can_expand_line)
            .key_equivalent(menu_shortcut("mod+l")),
    )
    .item(
        PopupItem::new("ide:go-to-matching-bracket", "转到匹配的括号")
            .enabled(state.can_match_bracket)
            .key_equivalent(menu_shortcut("mod+shift+\\")),
    )
    .item(
        PopupItem::new("ide:select-all-occurrences", "选择所有出现项")
            .enabled(state.can_select_occurrences)
            .key_equivalent(menu_shortcut("mod+shift+l")),
    )
    .item(
        PopupItem::new("ide:add-cursors-to-line-ends", "在所选各行的行尾添加光标")
            .enabled(state.can_add_cursors_to_line_ends)
            .key_equivalent(menu_shortcut("alt+shift+i")),
    )
    .item(
        PopupItem::new("ide:column-select-up", "向上扩展列选择")
            .enabled(state.can_column_select)
            .key_equivalent(menu_shortcut("alt+shift+mod+up")),
    )
    .item(
        PopupItem::new("ide:column-select-down", "向下扩展列选择")
            .enabled(state.can_column_select)
            .key_equivalent(menu_shortcut("alt+shift+mod+down")),
    )
    .item(
        PopupItem::new("ide:format-document", "格式化文档")
            .enabled(state.can_format)
            .key_equivalent(menu_shortcut("alt+shift+f")),
    )
    .item(
        PopupItem::new("ide:run-selection-terminal", "在集成终端运行所选内容")
            .enabled(state.can_run_in_terminal),
    )
    .item(PopupItem::new("ide:toggle-wrap", "自动换行").checked(state.word_wrap))
    .separator()
    .item(PopupItem::new("ide:transform-upper", "转换为大写").enabled(state.has_selection))
    .item(PopupItem::new("ide:transform-lower", "转换为小写").enabled(state.has_selection))
    .item(PopupItem::new("ide:transform-title", "转换为标题大小写").enabled(state.has_selection))
    .item(PopupItem::new("ide:sort-lines-asc", "按升序排列行").enabled(state.can_sort))
    .item(PopupItem::new("ide:sort-lines-desc", "按降序排列行").enabled(state.can_sort))
    .item(PopupItem::new(
        "ide:trim-trailing-whitespace",
        "修剪尾随空格",
    ))
    .separator()
    .item(PopupItem::new("ide:toggle-fold", "切换折叠"))
    .item(PopupItem::new("ide:fold-all", "全部折叠"))
    .item(PopupItem::new("ide:unfold-all", "全部展开"))
    .separator()
    .item(
        PopupItem::new("ide:quick-edit-ai", "使用 AI 修改…").key_equivalent(menu_shortcut("mod+i")),
    )
    .submenu_enabled(
        "询问 AI",
        ai_selection_submenu(state.has_selection),
        state.has_selection,
    )
    .item(
        PopupItem::new("ide:add-selection-context", "将所选内容加入 AI 上下文")
            .enabled(state.has_selection),
    )
    .item(
        PopupItem::new("ide:add-ai-line-comment", "添加 AI 行批注…")
            .enabled(state.can_add_ai_line_comment),
    )
    .item(PopupItem::new(
        "ide:add-file-context",
        "将当前文件加入 AI 上下文",
    ))
    .separator()
    .item(PopupItem::new("ide:go-to-definition", "转到定义").key_equivalent(menu_shortcut("f12")))
    .item(
        PopupItem::new("ide:find-references", "查找所有引用")
            .key_equivalent(menu_shortcut("shift+f12")),
    )
    .item(PopupItem::new("ide:rename-symbol", "重命名符号…").key_equivalent(menu_shortcut("f2")))
    .item(PopupItem::new("ide:quick-fix", "显示代码操作…").key_equivalent(menu_shortcut("mod+.")))
    .separator()
    .item(PopupItem::new("ide:toggle-breakpoint", "切换行断点").key_equivalent(menu_shortcut("f9")))
    .item(PopupItem::new("ide:start-debug", "开始或继续调试").key_equivalent(menu_shortcut("f5")))
    .item(PopupItem::new("ide:stop-debug", "停止调试").key_equivalent(menu_shortcut("shift+f5")))
}

fn ai_selection_submenu(has_selection: bool) -> PopupMenu {
    PopupMenu::new()
        .item(PopupItem::new("ide:ask-ai-selection", "解释所选代码").enabled(has_selection))
        .item(
            PopupItem::new("ide:ai-review-selection", "检查并修复所选代码").enabled(has_selection),
        )
        .item(PopupItem::new("ide:ai-refactor-selection", "重构所选代码").enabled(has_selection))
        .item(PopupItem::new("ide:ai-test-selection", "为所选代码补充测试").enabled(has_selection))
        .item(
            PopupItem::new("ide:ai-document-selection", "为所选代码补充文档")
                .enabled(has_selection),
        )
}

fn diagnostic_line_fills(s: &App, document: &super::Document) -> Vec<LineFill> {
    let file_diagnostics = s
        .analysis
        .files
        .iter()
        .find(|file| file.path == document.relative_path)
        .map_or(&[][..], |file| file.diagnostics.as_slice());
    let output_diagnostics = s
        .output_diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.path == document.relative_path);
    let lsp_diagnostics = s.lsp.diagnostics_for_path(&document.relative_path).iter();
    let text = &document.edit.text;
    let mut starts = vec![0usize];
    starts.extend(
        text.bytes()
            .enumerate()
            .filter_map(|(index, byte)| (byte == b'\n').then_some(index + 1)),
    );
    let mut seen_lines = Vec::new();
    let mut fills = super::debug::breakpoint_fills(s, document, &starts, &mut seen_lines);
    for diagnostic in file_diagnostics
        .iter()
        .chain(output_diagnostics)
        .chain(lsp_diagnostics)
    {
        let line = diagnostic.line.saturating_sub(1).min(starts.len() - 1);
        if seen_lines.contains(&line) {
            continue;
        }
        seen_lines.push(line);
        let start = starts[line].min(text.len());
        let mut end = starts.get(line + 1).copied().unwrap_or(text.len());
        while end > start && matches!(text.as_bytes()[end - 1], b'\n' | b'\r') {
            end -= 1;
        }
        let color = diagnostic_color(diagnostic.severity);
        fills.push(
            LineFill::new(start, end)
                .bg(color.alpha(0.045))
                .left_bar(2.0, color)
                .radius(0.0),
        );
    }
    fills
}

fn editor_tabbar(
    s: &App,
    _k: &runes_kit::Kit,
    tabbar_width: Option<f32>,
    group: EditorGroup,
    active_tab: Option<usize>,
) -> El {
    let active_id = active_tab
        .and_then(|index| s.documents.get(index))
        .map(|document| document.id.clone());
    let split_active = s.editor_split.is_some();
    let tabs = s
        .editor_group_tab_indices(group)
        .into_iter()
        .filter_map(|index| s.documents.get(index))
        .map(|document| {
            let id = document.id.clone();
            let relative = document.relative_path.clone();
            let dragging = s
                .editor_tab_drag
                .as_ref()
                .is_some_and(|drag| drag.group == group && drag.id == id);
            let item: TabItem<'static, App> =
                TabItem::new(id.clone(), document.name.clone()).drag_out(split_active);
            let item = item.decorate(move |element, _| {
                let menu_id = id.clone();
                let element = element.on_secondary_press(move |s: &mut App, press, tx| {
                    s.open_tab_context_menu(&menu_id, group, press, tx);
                });
                if split_active {
                    let payload = EditorTabDrag {
                        group,
                        id: id.clone(),
                    };
                    let starting = payload.clone();
                    element
                        .opacity(if dragging { 0.38 } else { 1.0 })
                        .drag_payload(payload)
                        .on_payload_drag_start(move |s: &mut App, _, _| {
                            s.finish_editor_tab_drag();
                            s.editor_tab_drag = Some(starting.clone());
                        })
                        .on_payload_drag_end(|s: &mut App, _, _| s.finish_editor_tab_drag())
                } else {
                    element
                }
            });
            if document.preview {
                item.icon(&ic::EYE)
                    .help(format!("{} · 预览标签，双击固定", relative.display()))
            } else if document.dirty() {
                item.avatar(el().size(8.0, 8.0).radius(4.0).fill(theme::warning()))
            } else {
                item.icon(&ic::FILE_DOCUMENT)
            }
        })
        .collect::<Vec<_>>();
    let strip_key = if s.editor_split.is_some() {
        format!("editor-tabs-{}", group.key())
    } else {
        "editor-tabs".to_owned()
    };
    let strip = TabStrip::new(strip_key, TabOrientation::Horizontal)
        .tabs(tabs)
        .active(active_id.as_deref())
        .viewport_width(tabbar_width)
        .overflow(TabOverflow::Scroll { fade_width: 18.0 })
        .intrinsic_widths(true)
        .tab_min_width(96.0)
        .tab_max_width(210.0)
        .row_height(28.0)
        .gap(3.0)
        .fill(editor_bg())
        .close_icon(&ic::XMARK_SMALL)
        .drag_state(&s.editor_tab_drags[group.index()], move |s: &mut App| {
            &mut s.editor_tab_drags[group.index()]
        })
        .on_select(move |s: &mut App, id, tx| {
            s.activate_tab_in_editor_group(group, id);
            focus_active_editor(s, tx);
        })
        .on_double_click(move |s: &mut App, id, tx| {
            let Some(index) = s.documents.iter().position(|document| document.id == id) else {
                return;
            };
            s.activate_tab_in_editor_group(group, id);
            if s.pin_tab_by_id(id) {
                s.notice = Some(format!(
                    "已固定 {}",
                    s.documents
                        .get(index)
                        .map_or_else(|| id.to_owned(), |document| document.name.clone())
                ));
            }
            focus_active_editor(s, tx);
        })
        .on_close(move |s: &mut App, id, tx| {
            if let Some(index) = s.documents.iter().position(|document| document.id == id) {
                s.focus_editor_group(group);
                s.request_close_tab(index, tx);
            }
        })
        .on_reorder(move |s: &mut App, reorder, _| s.reorder_editor_tabs(group, reorder))
        .build(theme::tab_strip_kit());
    let strip = strip
        .on_payload_hover(move |s: &mut App, hover, _| {
            let Some(source) = hover.downcast_ref::<EditorTabDrag>().cloned() else {
                return;
            };
            let point = hover.point().map(|point| [point.window_x, point.window_y]);
            s.hover_editor_tab_drag(group, source, point);
        })
        .on_payload_drop_as(move |s: &mut App, source: &EditorTabDrag, _, tx| {
            let slot = s.editor_tab_drags[group.index()].incoming_slot();
            s.drop_editor_tab(group, source.clone(), slot, tx);
        });
    row()
        .key(format!("editor-tabbar-{}", group.key()))
        .w_full()
        .h(TABBAR_HEIGHT)
        .pl(8.0)
        .pr(6.0)
        .gap(2.0)
        .center_y()
        .child(row().grow(1.0).min_w(0.0).child(strip))
        .child(panel_icon_action(
            &ic::SPLIT,
            if s.editor_split.is_some() {
                "关闭拆分编辑器 (⌘\\)"
            } else {
                "向右拆分编辑器 (⌘\\)"
            },
            if s.editor_split.is_some() {
                if group == EditorGroup::Primary {
                    "tabbar-close-split-primary"
                } else {
                    "tabbar-close-split-secondary"
                }
            } else {
                if group == EditorGroup::Primary {
                    "tabbar-split-editor-primary"
                } else {
                    "tabbar-split-editor-secondary"
                }
            },
            |s, tx| s.toggle_editor_split(tx),
        ))
        .child(panel_icon_action(
            &ic::PLUS,
            "新建文件",
            if group == EditorGroup::Primary {
                "tabbar-new-file-primary"
            } else {
                "tabbar-new-file-secondary"
            },
            |s, tx| s.open_new_file_prompt(tx),
        ))
}

fn editor_breadcrumb(s: &App, tab: usize, group: EditorGroup) -> El {
    let Some(document) = s.documents.get(tab) else {
        return el();
    };
    let project = s.workspace.as_ref().map_or_else(
        || "工作区".to_owned(),
        |workspace| workspace.snapshot().name.clone(),
    );
    let components = document
        .relative_path
        .iter()
        .map(|component| component.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let mut bar = row()
        .key(format!("editor-breadcrumb-{}", group.key()))
        .w_full()
        .h(BREADCRUMB_HEIGHT)
        .px(12.0)
        .gap(5.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], line())
        .child(
            text(project)
                .font(ui(8.8, 450.0))
                .color(text_low())
                .truncate(),
        );
    let mut relative = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        relative.push(component);
        let last = index + 1 == components.len();
        let target = relative.clone();
        let label = format!("在资源管理器中显示 {}", target.display());
        bar = bar
            .child(text("›").font(ui(8.8, 420.0)).color(text_low().alpha(0.7)))
            .child(
                row()
                    .key(format!("breadcrumb-{}-{index}", group.key()))
                    .h(18.0)
                    .px(4.0)
                    .radius(3.0)
                    .focusable(true)
                    .focus_fill(Color::WHITE.alpha(0.08))
                    .no_focus_ring()
                    .role("button")
                    .label(label.clone())
                    .help(label)
                    .hover_fill(Color::WHITE.alpha(0.065))
                    .on_press(move |s: &mut App, tx: &mut Tx| {
                        s.reveal_in_project_tree(&target, tx);
                    })
                    .child(
                        text(component.clone())
                            .font(ui(8.8, if last { 520.0 } else { 430.0 }))
                            .color(if last { text_mid() } else { text_low() })
                            .truncate(),
                    ),
            );
    }
    let symbols = active_symbol_chain(
        &document.edit.text,
        &s.active_outline_symbols(),
        document.edit.focus,
        document.language,
    );
    for (index, symbol) in symbols.into_iter().enumerate() {
        let (glyph, color) = outline_kind_badge(symbol.kind);
        let relative_path = symbol.path.clone();
        let byte_start = symbol.byte_start;
        let name = symbol.name.clone();
        let help = format!(
            "{} · 第 {} 行",
            symbol_kind_display(symbol.kind, symbol.depth),
            symbol.line
        );
        bar = bar
            .child(text("›").font(ui(8.8, 420.0)).color(text_low().alpha(0.7)))
            .child(
                row()
                    .key(format!("breadcrumb-symbol-{}-{index}", group.key()))
                    .h(18.0)
                    .px(4.0)
                    .gap(4.0)
                    .center_y()
                    .radius(3.0)
                    .focusable(true)
                    .focus_fill(Color::WHITE.alpha(0.08))
                    .no_focus_ring()
                    .role("button")
                    .label(format!("跳转到符号 {}", symbol.name))
                    .help(help)
                    .hover_fill(Color::WHITE.alpha(0.065))
                    .on_press(move |s: &mut App, tx: &mut Tx| {
                        if s.open_relative_path(relative_path.clone(), Some(byte_start)) {
                            focus_active_editor(s, tx);
                            s.notice = Some(format!("已跳转到 {name}"));
                        }
                    })
                    .child(
                        row()
                            .size(14.0, 14.0)
                            .center()
                            .radius(3.0)
                            .fill(color.alpha(0.16))
                            .child(text(glyph).font(ui(6.8, 650.0)).color(color)),
                    )
                    .child(
                        text(symbol.name)
                            .font(ui(8.8, 500.0))
                            .color(text_mid())
                            .truncate(),
                    ),
            );
    }
    bar = bar.child(el().grow(1.0));
    if document.language == Language::Markdown {
        let active = s.markdown_preview_active();
        bar = bar.child(
            row()
                .key(format!("markdown-preview-toggle-{}", group.key()))
                .h(18.0)
                .px(5.0)
                .gap(4.0)
                .center_y()
                .radius(3.0)
                .focusable(true)
                .focus_fill(if active {
                    blue().alpha(0.20)
                } else {
                    Color::WHITE.alpha(0.08)
                })
                .no_focus_ring()
                .role("button")
                .label(if active {
                    "关闭 Markdown 实时预览"
                } else {
                    "打开 Markdown 实时预览"
                })
                .help("切换 Markdown 实时预览（⇧⌘V）")
                .fill(if active {
                    blue().alpha(0.16)
                } else {
                    Color::TRANSPARENT
                })
                .hover_fill(Color::WHITE.alpha(0.07))
                .press_scale(0.96)
                .on_press(|s: &mut App, _tx: &mut Tx| s.toggle_markdown_preview())
                .child(icon(&ic::EYE, 10.0).color(if active { blue_soft() } else { text_low() }))
                .child(text("预览").font(ui(8.2, 520.0)).color(if active {
                    text_hi()
                } else {
                    text_low()
                })),
        );
    }
    bar.child(
        text(document.language_label())
            .font(ui(8.5, 440.0))
            .color(text_low()),
    )
}

fn active_symbol_chain(
    text: &str,
    symbols: &[deveco_core::SourceSymbol],
    cursor: usize,
    language: Language,
) -> Vec<deveco_core::SourceSymbol> {
    if language == Language::Markdown {
        return markdown_symbol_chain(text, symbols, cursor);
    }
    let cursor = cursor.min(text.len());
    let masked = mask_symbol_braces(text, language);
    let mut containing = symbols
        .iter()
        .filter_map(|symbol| {
            let start = symbol.byte_start.min(text.len());
            let name_end = symbol.byte_end.min(text.len()).max(start);
            if cursor >= start && cursor <= name_end {
                return Some((start, name_end, symbol.clone()));
            }
            let (open, close) = braced_scope(&masked, name_end)?;
            (cursor >= open && cursor <= close).then(|| (open, close, symbol.clone()))
        })
        .collect::<Vec<_>>();
    containing
        .sort_by_key(|(start, end, symbol)| (*start, std::cmp::Reverse(*end), symbol.name.clone()));
    containing
        .into_iter()
        .map(|(_, _, symbol)| symbol)
        .collect()
}

fn markdown_symbol_chain(
    text: &str,
    symbols: &[deveco_core::SourceSymbol],
    cursor: usize,
) -> Vec<deveco_core::SourceSymbol> {
    let cursor = cursor.min(text.len());
    let mut chain = Vec::<deveco_core::SourceSymbol>::new();
    for symbol in symbols
        .iter()
        .filter(|symbol| symbol.kind == SymbolKind::Heading)
    {
        let start = symbol.byte_start.min(text.len());
        let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
        if line_start > cursor {
            break;
        }
        while chain
            .last()
            .is_some_and(|previous| previous.depth >= symbol.depth)
        {
            chain.pop();
        }
        chain.push(symbol.clone());
    }
    chain
}

fn braced_scope(masked: &[u8], after: usize) -> Option<(usize, usize)> {
    let mut index = after.min(masked.len());
    let mut parentheses = 0_usize;
    let mut brackets = 0_usize;
    let open = loop {
        let byte = *masked.get(index)?;
        match byte {
            b'(' => parentheses += 1,
            b')' => parentheses = parentheses.saturating_sub(1),
            b'[' => brackets += 1,
            b']' => brackets = brackets.saturating_sub(1),
            b';' if parentheses == 0 && brackets == 0 => return None,
            b'}' if parentheses == 0 && brackets == 0 => return None,
            b'{' if parentheses == 0 && brackets == 0 => break index,
            _ => {}
        }
        index += 1;
    };
    let mut depth = 0_usize;
    for (relative, byte) in masked[open..].iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((open, open + relative));
                }
            }
            _ => {}
        }
    }
    None
}

fn mask_symbol_braces(source: &str, language: Language) -> Vec<u8> {
    #[derive(Clone, Copy)]
    enum State {
        Code,
        LineComment,
        BlockComment,
        Quote(u8),
    }

    let bytes = source.as_bytes();
    let mut masked = vec![b' '; bytes.len()];
    let mut state = State::Code;
    let mut index = 0_usize;
    while index < bytes.len() {
        let byte = bytes[index];
        let next = bytes.get(index + 1).copied();
        match state {
            State::Code => {
                if byte == b'\n' || byte == b'\r' {
                    masked[index] = byte;
                    index += 1;
                } else if byte == b'/' && next == Some(b'/') {
                    state = State::LineComment;
                    index += 2;
                } else if byte == b'/' && next == Some(b'*') {
                    state = State::BlockComment;
                    index += 2;
                } else if matches!(byte, b'"' | b'`')
                    || (byte == b'\''
                        && (language != Language::Rust
                            || has_closing_rust_character_quote(bytes, index)))
                {
                    state = State::Quote(byte);
                    index += 1;
                } else {
                    masked[index] = byte;
                    index += 1;
                }
            }
            State::LineComment => {
                if byte == b'\n' || byte == b'\r' {
                    masked[index] = byte;
                    state = State::Code;
                }
                index += 1;
            }
            State::BlockComment => {
                if byte == b'*' && next == Some(b'/') {
                    state = State::Code;
                    index += 2;
                } else {
                    if byte == b'\n' || byte == b'\r' {
                        masked[index] = byte;
                    }
                    index += 1;
                }
            }
            State::Quote(quote) => {
                if byte == b'\\' {
                    if next == Some(b'\n') || next == Some(b'\r') {
                        masked[index + 1] = next.unwrap();
                    }
                    index += 2;
                } else if byte == quote {
                    state = State::Code;
                    index += 1;
                } else {
                    if byte == b'\n' || byte == b'\r' {
                        masked[index] = byte;
                    }
                    index += 1;
                }
            }
        }
    }
    masked
}

fn has_closing_rust_character_quote(bytes: &[u8], quote: usize) -> bool {
    let mut index = quote + 1;
    let end = (quote + 16).min(bytes.len());
    while index < end {
        match bytes[index] {
            b'\n' | b'\r' => return false,
            b'\\' => index += 2,
            b'\'' => return index > quote + 1,
            _ => index += 1,
        }
    }
    false
}

fn find_bar(s: &App, k: &runes_kit::Kit) -> El {
    let active = (!s.find.matches.is_empty()).then(|| s.find.current.min(s.find.matches.len() - 1));
    let mut controls = vec![
        find_chip(
            "Aa",
            "区分大小写",
            s.find.case_sensitive,
            "find-case-sensitive",
            |s| {
                s.find.case_sensitive = !s.find.case_sensitive;
                s.find_options_changed();
            },
        ),
        find_chip(
            "ab",
            "全字匹配",
            s.find.whole_word,
            "find-whole-word",
            |s| {
                s.find.whole_word = !s.find.whole_word;
                s.find_options_changed();
            },
        ),
        find_chip(
            ".*",
            "使用正则表达式",
            s.find.regex,
            "find-regex",
            |s| {
                s.find.regex = !s.find.regex;
                s.find_options_changed();
            },
        ),
    ];
    if s.find.in_selection || s.find_selection_scope_candidate().is_some() {
        controls.push(find_chip(
            "选区",
            "仅在选区内查找（⌥⌘L）",
            s.find.in_selection,
            "find-in-selection",
            |s| s.toggle_find_in_selection(),
        ));
    }
    col()
        .key("editor-find")
        .w_full()
        .h(38.0)
        .px(8.0)
        .center_y()
        .child(
            FindBar::new(&s.find.query)
                .appearance(FindBarAppearance::Inline)
                .label("在文件中查找")
                .placeholder("在文件中查找")
                .input_key("editor-find-query")
                .matches(active, s.find.matches.len())
                .options(controls)
                .on_edit(|s: &mut App| &mut s.find.query)
                .on_change(|s: &mut App, _| s.find_query_changed())
                .on_step(|s: &mut App, forward, _| s.step_find(forward))
                .on_close(|s: &mut App, tx| s.close_find(tx))
                .build(k)
                .key("editor-find-bar"),
        )
}

fn find_chip(
    label: &'static str,
    help: &'static str,
    active: bool,
    key: &'static str,
    action: fn(&mut App),
) -> El {
    let mut chip = row()
        .key(key)
        .h(24.0)
        .min_w(24.0)
        .px(5.0)
        .center()
        .radius(4.0)
        .focusable(true)
        .focus_fill(if active {
            theme::accent()
        } else {
            Color::WHITE.alpha(0.08)
        })
        .no_focus_ring()
        .role("button")
        .label(label)
        .help(help)
        .on_press(action)
        .child(text(label).font(theme::mono(9.5, 520.0)).color(if active {
            Color::WHITE
        } else {
            text_low()
        }));
    if active {
        chip = chip.fill(theme::accent());
    } else {
        chip = chip.hover_fill(Color::WHITE.alpha(0.065));
    }
    chip
}

fn replace_bar(s: &App, k: &runes_kit::Kit) -> El {
    row()
        .key("editor-replace")
        .w_full()
        .h(38.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .child(
            row().grow(1.0).min_w(0.0).child(
                TextInput::new(&s.find.replacement)
                    .label("替换为")
                    .placeholder("替换为…")
                    .width(None)
                    .on_edit(|s: &mut App| &mut s.find.replacement)
                    .build(k)
                    .key("editor-replace-input"),
            ),
        )
        .child(
            Button::new("替换")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .disabled(s.find.matches.is_empty())
                .on_press(App::replace_find_current)
                .build(k),
        )
        .child(
            Button::new("全部替换")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .disabled(s.find.matches.is_empty())
                .on_press(App::replace_find_all)
                .build(k),
        )
}

fn completion_kind_badge(kind: CompletionKind) -> (&'static str, Color) {
    match kind {
        CompletionKind::Keyword => ("关键字", text_low()),
        CompletionKind::Symbol => ("符号", green()),
        CompletionKind::Word => ("单词", text_low()),
        CompletionKind::Import => ("导入", blue_soft()),
        CompletionKind::Decorator => ("装饰器", amber()),
        CompletionKind::Component => ("组件", blue_soft()),
        CompletionKind::Member => ("成员", green()),
        CompletionKind::ModulePath => ("模块", blue_soft()),
        CompletionKind::Command => ("命令", amber()),
        CompletionKind::Variable => ("变量", blue_soft()),
        CompletionKind::Property => ("属性", green()),
        CompletionKind::Path => ("路径", text_low()),
    }
}

fn completion_window(selected: usize, count: usize, visible: usize) -> Range<usize> {
    if count == 0 || visible == 0 {
        return 0..0;
    }
    if count <= visible {
        return 0..count;
    }
    let selected = selected.min(count - 1);
    let start = selected.saturating_sub(visible / 2).min(count - visible);
    start..start + visible
}

fn completion_popup(s: &App, chrome_height: f32, island_width: f32) -> El {
    let items = s.completion.as_deref().unwrap_or_default();
    if items.is_empty() {
        return el();
    }
    const VISIBLE_ROWS: usize = 8;
    let selected = s.completion_selected.min(items.len() - 1);
    let window = completion_window(selected, items.len(), VISIBLE_ROWS);
    let mut list = col().key("completion-list").w_full().gap(1.0).padding(4.0);
    for (index, item) in items.iter().enumerate().take(window.end).skip(window.start) {
        let is_selected = index == selected;
        let (kind_label, kind_color) = completion_kind_badge(item.kind);
        let mut entry = row()
            .key(format!("completion-item-{index}"))
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(5.0)
            .role("button")
            .label(format!("{}，{}", item.label, item.detail))
            .preserve_focus_on_press(true)
            .on_press(move |s: &mut App, _: &mut Tx| s.accept_completion_at(index))
            .child(
                text(kind_label)
                    .font(ui(8.6, 600.0))
                    .color(kind_color)
                    .w(38.0),
            )
            .child(
                text(item.label.clone())
                    .font(theme::mono(10.0, if is_selected { 620.0 } else { 500.0 }))
                    .color(if is_selected { text_hi() } else { text_mid() })
                    .truncate(),
            )
            .child(
                text(item.detail.clone())
                    .font(ui(9.2, 430.0))
                    .color(text_low())
                    .grow(1.0)
                    .truncate(),
            );
        entry = if is_selected {
            entry.fill(blue().alpha(0.16))
        } else {
            entry.hover_fill(Color::WHITE.alpha(0.04))
        };
        list = list.child(entry);
    }
    let width = (island_width - 32.0).clamp(320.0, 520.0);
    let left = ((island_width - width) * 0.5).max(12.0);
    let hint = if items.len() > VISIBLE_ROWS {
        format!("↑↓ 选择 · Enter 采用 · Esc 关闭 · 共 {} 项", items.len())
    } else {
        "↑↓ 选择 · Enter 采用 · Esc 关闭".to_owned()
    };
    col()
        .key("completion-popup")
        .absolute(left, chrome_height + 6.0)
        .w(width)
        .radius(8.0)
        .fill(panel_raised())
        .border(1.0, line())
        .role("dialog")
        .label("补全建议")
        .child(list)
        .child(
            row()
                .w_full()
                .px(10.0)
                .pb(6.0)
                .pt(2.0)
                .center_y()
                .child(text(hint).font(ui(8.6, 430.0)).color(text_low())),
        )
}

fn hover_popup(s: &App, popup: &HoverPopup, window_width: f32, window_height: f32) -> El {
    let max_width = (window_width - 32.0).max(220.0);
    let width = max_width.min(460.0);
    let body_font_size = s.editor_settings.font_size.max(10.0) - 0.5;
    let line_height = (body_font_size * 1.55).max(15.0);
    let max_popup_height = (window_height * 0.48).clamp(140.0, (window_height - 24.0).max(140.0));
    let max_lines = (((max_popup_height - 52.0) / line_height).floor() as usize).clamp(3, 18);
    let estimated_height = max_lines as f32 * line_height + 52.0;
    let (anchor_x, anchor_y) = s.hover_anchor(popup).unwrap_or((window_width * 0.3, 120.0));
    let (left, top) = hover_popup_position(
        anchor_x,
        anchor_y,
        width,
        line_height,
        estimated_height,
        window_width,
        window_height,
    );
    col()
        .key("lsp-hover-popup")
        .absolute(left, top)
        .w(width)
        .max_w(width)
        .radius(8.0)
        .fill(panel_raised())
        .border(1.0, line())
        .clip_rounded(8.0)
        .role("dialog")
        .label("语言服务器符号信息")
        .preserve_focus_on_press(true)
        .child(
            row()
                .w_full()
                .px(11.0)
                .pt(8.0)
                .pb(5.0)
                .gap(7.0)
                .center_y()
                .child(
                    row()
                        .px(5.0)
                        .py(2.0)
                        .radius(4.0)
                        .fill(blue().alpha(0.14))
                        .child(text("LSP").font(ui(8.0, 680.0)).color(blue())),
                )
                .child(
                    text("符号信息")
                        .font(ui(9.2, 500.0))
                        .color(text_mid())
                        .grow(1.0),
                )
                .child(text("Esc").font(mono(8.2)).color(text_low())),
        )
        .child(
            col().w_full().px(11.0).pb(10.0).child(
                text(popup.contents.clone())
                    .font(mono(body_font_size))
                    .color(text_hi())
                    .wrap()
                    .max_lines(max_lines),
            ),
        )
}

fn hover_popup_position(
    anchor_x: f32,
    anchor_y: f32,
    width: f32,
    line_height: f32,
    height: f32,
    window_width: f32,
    window_height: f32,
) -> (f32, f32) {
    const MARGIN: f32 = 12.0;
    let max_left = (window_width - width - MARGIN).max(MARGIN);
    let left = if anchor_x + 12.0 + width <= window_width - MARGIN {
        anchor_x + 12.0
    } else if anchor_x - width - 12.0 >= MARGIN {
        anchor_x - width - 12.0
    } else {
        max_left
    }
    .clamp(MARGIN, max_left);
    let below = anchor_y + line_height + 8.0;
    let max_top = (window_height - height - MARGIN).max(MARGIN);
    let top = if below + height <= window_height - MARGIN {
        below
    } else {
        (anchor_y - height - 8.0).max(MARGIN)
    }
    .clamp(MARGIN, max_top);
    (left, top)
}

fn signature_help_popup(
    s: &App,
    popup: &SignatureHelpPopup,
    window_width: f32,
    window_height: f32,
) -> El {
    let count = popup.help.signatures.len();
    let active_signature = popup.active_signature.min(count.saturating_sub(1));
    let Some(signature) = popup.help.signatures.get(active_signature) else {
        return col();
    };
    let active_parameter = popup
        .active_parameter
        .and_then(|index| signature.parameters.get(index));
    let signature_label = signature.label.clone();
    let active_label = active_parameter.map(|parameter| parameter.label.clone());
    let documentation = active_parameter
        .and_then(|parameter| parameter.documentation.as_deref())
        .or(signature.documentation.as_deref())
        .map(super::normalize_hover_contents)
        .filter(|text| !text.is_empty())
        .map(|text| {
            if text.chars().count() > 260 {
                let mut clipped = text.chars().take(260).collect::<String>();
                clipped.push('…');
                clipped
            } else {
                text
            }
        });
    let max_width = (window_width - 32.0).max(240.0);
    let width = max_width.min(520.0);
    let body_font_size = s.editor_settings.font_size.max(10.0) - 0.5;
    let line_height = (body_font_size * 1.55).max(15.0);
    let estimate = 54.0
        + line_height
        + if active_label.is_some() { 24.0 } else { 0.0 }
        + if documentation.is_some() { 42.0 } else { 0.0 }
        + if count > 1 { 20.0 } else { 0.0 };
    let (anchor_x, anchor_y) = s
        .signature_anchor(popup)
        .unwrap_or((window_width * 0.3, 120.0));
    let (left, top) = hover_popup_position(
        anchor_x,
        anchor_y,
        width,
        line_height,
        estimate,
        window_width,
        window_height,
    );
    let mut header = row()
        .w_full()
        .px(11.0)
        .pt(8.0)
        .pb(4.0)
        .gap(7.0)
        .center_y()
        .child(
            row()
                .px(5.0)
                .py(2.0)
                .radius(4.0)
                .fill(blue().alpha(0.14))
                .child(text("LSP").font(ui(8.0, 680.0)).color(blue())),
        )
        .child(
            text("参数提示")
                .font(ui(9.2, 500.0))
                .color(text_mid())
                .grow(1.0),
        );
    if count > 1 {
        header = header.child(
            text(format!("{}/{}", active_signature + 1, count))
                .key("lsp-signature-index")
                .font(mono(8.2))
                .color(text_low())
                .role("group")
                .label(format!(
                    "第 {} 个签名，共 {} 个",
                    active_signature + 1,
                    count
                )),
        );
    }
    header = header.child(text("Esc").font(mono(8.2)).color(text_low()));
    let mut body = col().w_full().min_w(0.0).px(11.0).pb(9.0).gap(5.0).child(
        text(signature_label.clone())
            .key("lsp-signature-label")
            .font(mono(body_font_size + 0.3))
            .color(text_hi())
            .wrap(),
    );
    if let Some(label) = active_label {
        let accessible_label = format!("当前参数：{label}");
        body = body.child(
            row()
                .key("lsp-signature-active-param")
                .w_full()
                .min_w(0.0)
                .gap(6.0)
                .center_y()
                .role("group")
                .label(accessible_label)
                .child(text("当前参数").font(ui(8.0, 520.0)).color(text_low()))
                .child(
                    text(label)
                        .font(mono(body_font_size - 0.4))
                        .color(blue_soft())
                        .shrink()
                        .truncate(),
                ),
        );
    }
    if let Some(documentation) = documentation {
        body = body.child(
            text(documentation)
                .key("lsp-signature-documentation")
                .font(ui(8.8, 430.0))
                .color(text_mid())
                .wrap()
                .max_lines(5),
        );
    }
    if count > 1 {
        body = body.child(
            text("↑↓ 切换重载 · Esc 关闭")
                .font(ui(8.0, 430.0))
                .color(text_low()),
        );
    }
    col()
        .key("lsp-signature-help-popup")
        .absolute(left, top)
        .w(width)
        .max_w(width)
        .radius(8.0)
        .fill(panel_raised())
        .border(1.0, line())
        .clip_rounded(8.0)
        .role("dialog")
        .label(format!("函数参数提示：{}", signature.label))
        .preserve_focus_on_press(true)
        .child(header)
        .child(body)
}

fn go_to_line_overlay(s: &App, k: &runes_kit::Kit, window_height: f32) -> El {
    let input = s
        .goto_line
        .as_ref()
        .expect("goto overlay requires input state");
    let (top, card_max_height) = super::pages::dialog_vertical_bounds(window_height, 82.0, 260.0);
    col()
        .key("goto-line-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pt(top)
        .items_center()
        .px(16.0)
        .fill(Color::BLACK.alpha(0.5))
        .child(
            col()
                .key("goto-line-dialog")
                .w_full()
                .max_w(420.0)
                .min_w(0.0)
                .max_h(card_max_height)
                .padding(14.0)
                .gap(10.0)
                .radius(6.0)
                .fill(panel_raised())
                .border(1.0, line())
                .role("dialog")
                .label("跳转到行")
                .child(
                    row()
                        .w_full()
                        .child(
                            text("跳转到行")
                                .font(ui(12.5, 650.0))
                                .color(text_hi())
                                .grow(1.0),
                        )
                        .child(text("⌘G").font(mono(9.0)).color(text_low())),
                )
                .child(
                    TextInput::new(input)
                        .label("行号或 行:列")
                        .placeholder("输入行号或 行:列，例如 120:8")
                        .width(None)
                        .autofocus()
                        .on_edit(|s: &mut App| {
                            s.goto_line
                                .as_mut()
                                .expect("goto line dialog must remain open")
                        })
                        .on_submit(|s: &mut App, tx: &mut Tx| s.submit_go_to_line(tx))
                        .build(k)
                        .key("goto-line-input"),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text("Enter 跳转 · Esc 关闭")
                                .font(ui(9.5, 440.0))
                                .color(text_low())
                                .grow(1.0),
                        )
                        .child(
                            Button::new("取消")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .on_press(|s: &mut App, tx: &mut Tx| s.close_go_to_line(tx))
                                .build(k),
                        )
                        .child(
                            Button::new("跳转")
                                .variant(ButtonVariant::Submit)
                                .control_size(ControlSize::Small)
                                .on_press(|s: &mut App, tx: &mut Tx| s.submit_go_to_line(tx))
                                .build(k),
                        ),
                ),
        )
}

fn ai_line_comment_overlay(s: &App, k: &runes_kit::Kit) -> El {
    let prompt = s
        .ai_line_comment_prompt
        .as_ref()
        .expect("line comment overlay requires prompt state");
    let editing = prompt.comment_id.is_some();
    let title = if editing {
        "编辑代码批注"
    } else {
        "添加代码批注"
    };
    let lines = if prompt.start_line == prompt.end_line {
        format!("L{}", prompt.start_line)
    } else {
        format!("L{}–L{}", prompt.start_line, prompt.end_line)
    };
    col()
        .key("ai-line-comment-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pt(72.0)
        .items_center()
        .px(24.0)
        .fill(Color::BLACK.alpha(0.56))
        .child(
            col()
                .key("ai-line-comment-dialog")
                .w_full()
                .max_w(560.0)
                .min_w(0.0)
                .padding(15.0)
                .gap(10.0)
                .radius(9.0)
                .fill(panel_raised())
                .border(1.0, line())
                .role("dialog")
                .label(title)
                .preserve_focus_on_press(true)
                .child(
                    row()
                        .w_full()
                        .gap(7.0)
                        .center_y()
                        .child(icon(&ic::COMMENT, 14.0).color(blue_soft()))
                        .child(text(title).font(ui(12.5, 650.0)).color(text_hi()).grow(1.0))
                        .child(text("Esc 取消").font(mono(8.4)).color(text_low())),
                )
                .child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .gap(6.0)
                        .center_y()
                        .child(
                            text(prompt.relative_path.display().to_string())
                                .font(mono(8.6))
                                .color(text_mid())
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate(),
                        )
                        .child(
                            text(lines)
                                .font(mono(8.2))
                                .color(blue_soft())
                                .px(5.0)
                                .py(1.0)
                                .radius(4.0)
                                .fill(blue().alpha(0.12)),
                        ),
                )
                .child(
                    col()
                        .key("ai-line-comment-preview")
                        .w_full()
                        .min_w(0.0)
                        .max_h(112.0)
                        .padding(8.0)
                        .radius(6.0)
                        .fill(editor_bg())
                        .border(0.5, line())
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(
                            text(prompt.preview.clone())
                                .font(mono(8.2))
                                .color(text_mid())
                                .w_full()
                                .wrap(),
                        ),
                )
                .child(
                    TextArea::new(&prompt.input)
                        .label("代码批注")
                        .placeholder("说明要检查什么、哪里有问题，或希望 AI 如何修改…")
                        .width(None)
                        .plain()
                        .auto_grow(3, 8)
                        .return_inserts_newline(true)
                        .on_edit(|s: &mut App| {
                            &mut s
                                .ai_line_comment_prompt
                                .as_mut()
                                .expect("line comment prompt must remain open")
                                .input
                        })
                        .on_submit(|s: &mut App, tx: &mut Tx| s.submit_ai_line_comment_prompt(tx))
                        .build(k)
                        .key("ai-line-comment-input"),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text("⌘Enter 确认并打开对话 · Enter 换行")
                                .font(ui(9.2, 440.0))
                                .color(text_low())
                                .grow(1.0),
                        )
                        .child(
                            Button::new("取消")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .on_press(|s: &mut App, tx: &mut Tx| {
                                    s.close_ai_line_comment_prompt(tx)
                                })
                                .build(k),
                        )
                        .child(
                            Button::new(if editing {
                                "保存批注"
                            } else {
                                "添加批注"
                            })
                            .variant(ButtonVariant::Submit)
                            .control_size(ControlSize::Small)
                            .on_press(|s: &mut App, tx: &mut Tx| {
                                s.submit_ai_line_comment_prompt(tx)
                            })
                            .build(k)
                            .key("ai-line-comment-submit"),
                        ),
                ),
        )
}

fn file_prompt_overlay(s: &App, k: &runes_kit::Kit, window_height: f32) -> El {
    let prompt = s
        .file_prompt
        .as_ref()
        .expect("file prompt overlay requires prompt state");
    let (top, card_max_height) = super::pages::dialog_vertical_bounds(window_height, 82.0, 520.0);
    let (title, shortcut) = match prompt.kind {
        FilePromptKind::NewFile => ("新建文件", "⌘N"),
        FilePromptKind::NewDirectory => ("新建目录", "⌥⌘N"),
        FilePromptKind::NewWorktree => ("新建 Git 工作树", ""),
        FilePromptKind::Rename => ("重命名", "F2"),
        FilePromptKind::RenameSymbol => ("重命名符号", "F2"),
        FilePromptKind::Delete => ("删除确认", ""),
        FilePromptKind::SaveAiCode => ("将 AI 代码存为新文件", ""),
        FilePromptKind::CloseTab(_) => ("关闭未保存的文件", "⌘W"),
        FilePromptKind::Revert(_) => ("还原文件", ""),
        FilePromptKind::RenameTerminal(_, _) => ("重命名终端", ""),
    };
    let header = row()
        .w_full()
        .child(text(title).font(ui(12.5, 650.0)).color(text_hi()).grow(1.0))
        .child(text(shortcut).font(mono(9.0)).color(text_low()));
    let mut body = col().w_full().min_w(0.0).gap(10.0);
    let footer;
    match prompt.kind {
        FilePromptKind::NewFile
        | FilePromptKind::NewDirectory
        | FilePromptKind::NewWorktree
        | FilePromptKind::Rename
        | FilePromptKind::RenameSymbol
        | FilePromptKind::SaveAiCode
        | FilePromptKind::RenameTerminal(_, _) => {
            let placeholder = match prompt.kind {
                FilePromptKind::NewFile => "文件名，例如 index.ts",
                FilePromptKind::NewDirectory => "目录名，例如 components",
                FilePromptKind::NewWorktree => "新分支名，例如 feature/canvas",
                FilePromptKind::Rename => "新名称",
                FilePromptKind::RenameSymbol => "新符号名",
                FilePromptKind::SaveAiCode => "工作区相对路径，例如 snippets/example.ts",
                FilePromptKind::RenameTerminal(_, _) => "终端名称（留空恢复默认）",
                _ => "",
            };
            if prompt.kind == FilePromptKind::RenameSymbol {
                let detail = prompt.symbol.as_ref().map_or_else(String::new, |symbol| {
                    if symbol.alias_only {
                        format!(
                            "重命名导入别名 {} · 仅更新当前文件中的绑定与引用",
                            symbol.old_name
                        )
                    } else {
                        format!(
                            "重命名 {} · 同时更新声明、引用与导入，并保留现有别名",
                            symbol.old_name
                        )
                    }
                });
                body = body.child(text(detail).font(ui(10.2, 450.0)).color(text_mid()).wrap());
            }
            if prompt.kind == FilePromptKind::SaveAiCode
                && let Some(draft) = prompt.ai_code.as_ref()
            {
                let lines = draft.code.lines().count().max(1);
                body = body.child(
                    text(format!(
                        "{} · {} 行 · 写入工作区新文件，不覆盖已有文件",
                        draft.language_label, lines
                    ))
                    .font(ui(10.2, 450.0))
                    .color(text_mid())
                    .wrap(),
                );
            }
            if prompt.kind == FilePromptKind::NewWorktree {
                let branch = prompt.input.text.trim();
                let (detail, color) = if branch.is_empty() {
                    (
                        "从当前 HEAD 创建独立工作树；原工作区的分支和文件保持不变。".to_owned(),
                        text_mid(),
                    )
                } else {
                    match s.worktree_destination_preview(branch) {
                        Ok(destination) => (
                            format!(
                                "工作树位置：{}\n仅创建本地分支和目录，不会自动提交、删除或重置任何内容。",
                                destination.display()
                            ),
                            text_mid(),
                        ),
                        Err(error) => (error, red()),
                    }
                };
                body = body.child(text(detail).font(ui(10.2, 450.0)).color(color).wrap());
            }
            body = body.child(
                TextInput::new(&prompt.input)
                    .label(title)
                    .placeholder(placeholder)
                    .width(None)
                    .autofocus()
                    .on_edit(|s: &mut App| {
                        &mut s
                            .file_prompt
                            .as_mut()
                            .expect("file prompt must remain open")
                            .input
                    })
                    .on_submit(|s: &mut App, tx: &mut Tx| s.submit_file_prompt(tx))
                    .build(k)
                    .key("file-prompt-input"),
            );
            footer = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(if prompt.kind == FilePromptKind::SaveAiCode {
                        "Enter 创建 · Esc 取消"
                    } else if prompt.kind == FilePromptKind::NewWorktree {
                        "Enter 创建并切换 · 仅作用于当前仓库 · Esc 取消"
                    } else {
                        "Enter 确认 · Esc 取消"
                    })
                    .font(ui(9.5, 440.0))
                    .color(text_low())
                    .grow(1.0),
                )
                .child(
                    Button::new("取消")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, tx: &mut Tx| s.close_file_prompt(tx))
                        .build(k),
                )
                .child(
                    Button::new(match prompt.kind {
                        FilePromptKind::SaveAiCode => "创建文件",
                        FilePromptKind::NewWorktree => "创建工作树",
                        _ => "确认",
                    })
                    .variant(ButtonVariant::Submit)
                    .control_size(ControlSize::Small)
                    .on_press(|s: &mut App, tx: &mut Tx| s.submit_file_prompt(tx))
                    .build(k),
                );
        }
        FilePromptKind::Delete => {
            let target = prompt
                .target
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            body = body.child(
                text(format!("确定删除 {target}？此操作无法撤销。"))
                    .font(ui(11.0, 450.0))
                    .color(text_mid())
                    .wrap(),
            );
            footer = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(el().grow(1.0))
                .child(
                    Button::new("取消")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, tx: &mut Tx| s.close_file_prompt(tx))
                        .build(k),
                )
                .child(
                    Button::new("删除")
                        .variant(ButtonVariant::Danger)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, tx: &mut Tx| {
                            let target = s
                                .file_prompt
                                .as_ref()
                                .and_then(|prompt| prompt.target.clone());
                            s.file_prompt = None;
                            s.delete_prompt_target(target, tx);
                        })
                        .build(k)
                        .key("file-prompt-confirm"),
                );
        }
        FilePromptKind::CloseTab(index) => {
            let name = s
                .documents
                .get(index)
                .map(|document| document.name.clone())
                .unwrap_or_default();
            body = body.child(
                text(format!("{name} 有未保存的修改。"))
                    .font(ui(11.0, 450.0))
                    .color(text_mid()),
            );
            footer = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(el().grow(1.0))
                .child(
                    Button::new("取消")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, tx: &mut Tx| {
                            s.cancel_close_tabs(tx);
                        })
                        .build(k)
                        .key("close-tab-cancel"),
                )
                .child(
                    Button::new("不保存")
                        .variant(ButtonVariant::Danger)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut App, tx: &mut Tx| {
                            s.discard_and_close_tab(index, tx);
                        })
                        .build(k)
                        .key("close-tab-discard"),
                )
                .child(
                    Button::new("保存并关闭")
                        .variant(ButtonVariant::Submit)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut App, tx: &mut Tx| {
                            s.save_and_close_tab(index, tx);
                        })
                        .build(k)
                        .key("close-tab-confirm"),
                );
        }
        FilePromptKind::Revert(index) => {
            let name = s
                .documents
                .get(index)
                .map(|document| document.name.clone())
                .unwrap_or_default();
            body = body.child(
                text(format!(
                    "将丢弃 {name} 的未保存修改，并从磁盘重新加载当前内容。"
                ))
                .font(ui(11.0, 450.0))
                .color(text_mid())
                .wrap(),
            );
            footer = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text("Enter 确认 · Esc 取消")
                        .font(ui(9.2, 440.0))
                        .color(text_low())
                        .grow(1.0),
                )
                .child(
                    Button::new("取消")
                        .variant(ButtonVariant::Ghost)
                        .control_size(ControlSize::Small)
                        .on_press(|s: &mut App, tx: &mut Tx| s.close_file_prompt(tx))
                        .build(k)
                        .key("revert-file-cancel"),
                )
                .child(
                    Button::new("还原")
                        .variant(ButtonVariant::Danger)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut App, tx: &mut Tx| {
                            s.file_prompt = None;
                            s.revert_document(index, tx);
                        })
                        .build(k)
                        .key("revert-file-confirm"),
                );
        }
    }
    let card = col()
        .key("file-prompt-dialog")
        .w_full()
        .max_w(460.0)
        .min_w(0.0)
        .max_h(card_max_height)
        .padding(14.0)
        .gap(10.0)
        .radius(6.0)
        .fill(panel_raised())
        .border(1.0, line())
        .role("dialog")
        .label(title)
        .child(header)
        .child(
            col()
                .key("file-prompt-body")
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
        .child(footer);
    col()
        .key("file-prompt-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .pt(top)
        .items_center()
        .px(16.0)
        .fill(Color::BLACK.alpha(0.5))
        .child(card)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EditorSelectionMetrics {
    cursors: usize,
    selections: usize,
    characters: usize,
    lines: usize,
}

fn editor_selection_metrics(text: &str, edit: &TextEdit) -> EditorSelectionMetrics {
    let carets = edit.carets();
    let cursors = carets.len();
    let selections = carets
        .iter()
        .filter(|caret| caret.anchor != caret.focus)
        .count();
    let mut ranges = carets
        .iter()
        .filter_map(|caret| {
            let start = floor_char_boundary(text, caret.anchor.min(caret.focus));
            let end = floor_char_boundary(text, caret.anchor.max(caret.focus));
            (start < end).then_some(start..end)
        })
        .collect::<Vec<_>>();
    if ranges.is_empty() {
        return EditorSelectionMetrics {
            cursors,
            selections,
            characters: 0,
            lines: 0,
        };
    }
    ranges.sort_unstable_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    let characters = merged
        .iter()
        .map(|range| text[range.clone()].chars().count())
        .sum();
    let mut line_spans = merged
        .iter()
        .map(|range| selected_line_span(text, range.clone()))
        .collect::<Vec<_>>();
    line_spans.sort_unstable();
    let mut lines = 0;
    let mut current: Option<(usize, usize)> = None;
    for (start, end) in line_spans {
        match current {
            Some((current_start, current_end)) if start <= current_end.saturating_add(1) => {
                current = Some((current_start, current_end.max(end)));
            }
            Some((current_start, current_end)) => {
                lines += current_end - current_start + 1;
                current = Some((start, end));
            }
            None => current = Some((start, end)),
        }
    }
    if let Some((start, end)) = current {
        lines += end - start + 1;
    }
    EditorSelectionMetrics {
        cursors,
        selections,
        characters,
        lines,
    }
}

fn selected_line_span(text: &str, range: Range<usize>) -> (usize, usize) {
    let first = text[..range.start]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count();
    let selected = &text[..range.end];
    let newlines = selected.bytes().filter(|byte| *byte == b'\n').count();
    let last = if selected.ends_with('\n') {
        newlines.saturating_sub(1)
    } else {
        newlines
    };
    (first, last.max(first))
}

fn editor_selection_label(text: &str, edit: &TextEdit) -> Option<String> {
    let metrics = editor_selection_metrics(text, edit);
    if metrics.selections == 0 {
        return (metrics.cursors > 1).then(|| format!("{} 个光标", metrics.cursors));
    }
    let mut label = String::new();
    if metrics.cursors > 1 {
        label.push_str(&format!("{} 个光标 · ", metrics.cursors));
    }
    label.push_str(&format!("已选 {} 个字符", metrics.characters));
    if metrics.lines > 1 {
        label.push_str(&format!(" · {} 行", metrics.lines));
    }
    Some(label)
}

fn selection_status_badge(label: String) -> El {
    row()
        .key("status-selection")
        .h(22.0)
        .max_w(240.0)
        .px(7.0)
        .gap(5.0)
        .center_y()
        .radius(4.0)
        .fill(blue().alpha(0.11))
        .help("当前编辑器的选区与多光标统计")
        .transition(Transition::opacity().combined(Transition::offset(0.0, 3.0)))
        .child(el().size(5.0, 5.0).radius(2.5).fill(blue_soft()))
        .child(
            text(label)
                .font(ui(9.5, 500.0))
                .color(blue_soft())
                .max_w(214.0)
                .truncate(),
        )
}

fn status_notice_max_width(window_width: f32) -> f32 {
    if !window_width.is_finite() || window_width <= 0.0 {
        return 340.0;
    }
    (window_width - 760.0).clamp(180.0, 420.0)
}

fn workbench_content_height(window_height: f32, titlebar_height: f32, update_ready: bool) -> f32 {
    let banner_height = if update_ready {
        UPDATE_BANNER_HEIGHT
    } else {
        0.0
    };
    (window_height - titlebar_height - STATUS_HEIGHT - banner_height).max(0.0)
}

fn update_ready_banner(k: &runes_kit::Kit) -> El {
    row()
        .key("update-ready-banner")
        .w_full()
        .h(UPDATE_BANNER_HEIGHT)
        .px(14.0)
        .gap(10.0)
        .center_y()
        .linear_gradient(0.0, super::ai_mode::brand_gradient_stops(0.16))
        .border_sides([0.0, 0.0, 1.0, 0.0], line())
        .child(
            el().size(7.0, 7.0)
                .radius(3.5)
                .fill(theme::brand_mint())
                .shadow(0.0, 5.0, theme::brand_cyan().alpha(0.6))
                .sequence(Sequence::new(super::ai_mode::BRAND_BREATH_BEATS).repeating()),
        )
        .child(
            text("新的构建已就绪")
                .font(ui(10.2, 620.0))
                .color(Color::WHITE),
        )
        .child(
            text("当前窗口仍在运行旧版本，重启后即可加载最新界面与修复")
                .font(ui(9.6, 440.0))
                .color(Color::WHITE.alpha(0.74))
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(
            Button::new("立即重启并加载")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut App, tx: &mut Tx| s.restart_for_update(tx))
                .build(k)
                .key("update-ready-restart"),
        )
}

fn status_bar(s: &App, window_width: f32) -> El {
    let project = s.workspace.as_ref().map_or_else(
        || "未打开工作区".to_owned(),
        |workspace| workspace.snapshot().name.clone(),
    );
    let cursor = s.active_document().map_or_else(
        || "— : —".to_owned(),
        |document| {
            let (line, column) = line_column(&document.edit.text, document.edit.focus);
            format!("{line}:{column}")
        },
    );
    let selection = s
        .active_document()
        .and_then(|document| editor_selection_label(&document.edit.text, &document.edit));
    let eol = if s
        .active_document()
        .is_some_and(|document| document.edit.text.contains("\r\n"))
    {
        "CRLF"
    } else {
        "LF"
    };
    let indent = if s.editor_settings.use_tabs {
        format!("制表符 {}", s.editor_settings.tab_width)
    } else {
        format!("空格 {}", s.editor_settings.tab_width)
    };
    let diagnostics = s.all_diagnostics();
    let error_count = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == super::DiagnosticSeverity::Error)
        .count();
    let mut bar = row()
        .key("status-bar")
        .w_full()
        .h(STATUS_HEIGHT)
        .px(8.0)
        .gap(2.0)
        .center_y()
        .fill(theme::frame())
        .border_sides([1.0, 0.0, 0.0, 0.0], line())
        .child(
            text(project)
                .font(ui(9.8, 470.0))
                .color(text_mid())
                .max_w(260.0)
                .px(4.0)
                .truncate(),
        );
    if let Some(notice) = s.notice.as_ref() {
        bar = bar.child(
            text(notice)
                .font(ui(9.5, 440.0))
                .color(text_low())
                .max_w(status_notice_max_width(window_width))
                .px(4.0)
                .truncate(),
        );
    }
    bar = bar.child(el().grow(1.0));
    if s.update_ready() {
        bar = bar.child(
            row()
                .key("status-update-ready")
                .h(24.0)
                .px(9.0)
                .gap(6.0)
                .center_y()
                .radius(12.0)
                .linear_gradient(0.0, super::ai_mode::brand_gradient_stops(0.30))
                .hover_brightness(1.2)
                .focusable(true)
                .no_focus_ring()
                .role("button")
                .label("新构建已就绪，点击重启并加载")
                .help("磁盘上的应用已更新为新的构建；点击保存当前文件并重启")
                .on_press(|s: &mut App, tx: &mut Tx| s.restart_for_update(tx))
                .child(
                    el().size(6.0, 6.0)
                        .radius(3.0)
                        .fill(theme::brand_mint())
                        .shadow(0.0, 4.0, theme::brand_cyan().alpha(0.6))
                        .sequence(Sequence::new(super::ai_mode::BRAND_BREATH_BEATS).repeating()),
                )
                .child(
                    text("新构建已就绪 · 重启")
                        .font(ui(9.5, 540.0))
                        .color(Color::WHITE),
                ),
        );
    }
    if let Some(status) = s.git_status.as_ref() {
        let branch = if status.detached {
            "HEAD".to_owned()
        } else {
            status.branch.clone().unwrap_or_else(|| "Git".to_owned())
        };
        bar = bar.child(
            row()
                .key("status-git")
                .h(24.0)
                .px(6.0)
                .gap(5.0)
                .center_y()
                .radius(4.0)
                .hover_fill(Color::WHITE.alpha(0.06))
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.07))
                .no_focus_ring()
                .role("button")
                .label("打开源代码管理")
                .on_press(App::show_source_control)
                .child(icon(&own::GIT, 12.0).color(text_low()))
                .child(text(branch).font(ui(9.8, 500.0)).color(text_mid()))
                .child(
                    text(format!("±{}", status.changes.len()))
                        .font(mono(9.0))
                        .color(text_low()),
                ),
        );
    }
    let lsp_status = s.lsp.status();
    let lsp_color = match lsp_status {
        LspStatus::Ready => theme::success(),
        LspStatus::Starting | LspStatus::Degraded => theme::warning(),
        LspStatus::Failed => theme::danger(),
        LspStatus::Disabled | LspStatus::Standby => text_low(),
    };
    bar = bar.child(
        row()
            .key("status-lsp")
            .h(24.0)
            .px(6.0)
            .gap(5.0)
            .center_y()
            .help(s.lsp.status_detail())
            .child(el().size(5.0, 5.0).radius(2.5).fill(lsp_color))
            .child(
                text(lsp_status.label())
                    .font(ui(9.5, 450.0))
                    .color(text_low()),
            ),
    );
    bar = bar
        .child(
            row()
                .key("status-problems")
                .h(24.0)
                .px(6.0)
                .gap(6.0)
                .center_y()
                .radius(4.0)
                .hover_fill(Color::WHITE.alpha(0.06))
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.07))
                .no_focus_ring()
                .role("button")
                .label("打开问题面板")
                .help("打开问题面板")
                .on_press(|s: &mut App| s.open_problems_panel())
                .child(el().size(6.0, 6.0).radius(3.0).fill(if error_count > 0 {
                    theme::danger()
                } else {
                    theme::success()
                }))
                .child(
                    text(format!("{} 个问题", diagnostics.len()))
                        .font(ui(9.8, 450.0))
                        .color(text_low()),
                ),
        )
        .child(status_picker_button(
            s.active_document().map_or_else(
                || "纯文本".to_owned(),
                |document| document.language_label().to_owned(),
            ),
            "status-language",
            "更改语言模式",
            false,
            |s, _| s.status_menu = Some(StatusMenu::Language),
        ))
        .child(text(cursor).font(mono(9.2)).color(text_mid()).px(4.0));
    if let Some(label) = selection {
        bar = bar.child(selection_status_badge(label));
    }
    bar = bar
        .child(status_picker_button(
            eol.to_owned(),
            "status-eol",
            "更改行尾序列",
            true,
            |s, _| s.status_menu = Some(StatusMenu::LineEnding),
        ))
        .child(text("UTF-8").font(ui(9.8, 450.0)).color(text_low()).px(4.0))
        .child(status_picker_button(
            indent,
            "status-indent",
            "更改缩进",
            false,
            |s, _| s.status_menu = Some(StatusMenu::Indentation),
        ));
    if s.documents.iter().any(|document| document.dirty()) {
        bar = bar.child(
            row()
                .gap(5.0)
                .center_y()
                .px(6.0)
                .child(el().size(6.0, 6.0).radius(3.0).fill(theme::warning()))
                .child(text("未保存").font(ui(9.8, 500.0)).color(theme::warning())),
        );
    }
    bar
}

fn status_picker_button(
    label: String,
    key: &'static str,
    help: &'static str,
    monospace: bool,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let item = row()
        .key(key)
        .h(24.0)
        .px(6.0)
        .center_y()
        .radius(4.0)
        .hover_fill(Color::WHITE.alpha(0.06))
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.07))
        .no_focus_ring()
        .role("button")
        .label(help)
        .help(help)
        .on_press(action);
    if monospace {
        item.child(text(label).font(mono(9.0)).color(text_low()))
    } else {
        item.child(text(label).font(ui(9.8, 450.0)).color(text_mid()))
    }
}

fn status_menu_item(
    label: String,
    checked: bool,
    key: String,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let mut item = row()
        .key(key)
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(4.0)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.07))
        .no_focus_ring()
        .role("menuitem")
        .label(label.clone())
        .help(label.clone())
        .hover_fill(Color::WHITE.alpha(0.06))
        .on_press(action);
    if checked {
        item = item.child(icon(&ic::CHECK, 12.0).color(blue_soft()));
    } else {
        item = item.child(el().size(12.0, 12.0));
    }
    item.child(
        text(label)
            .font(ui(10.0, if checked { 520.0 } else { 450.0 }))
            .color(if checked { text_hi() } else { text_mid() })
            .grow(1.0)
            .truncate(),
    )
}

fn status_menu_overlay(s: &App, cx: &Cx<App>) -> El {
    let Some(kind) = s.status_menu else {
        return el();
    };
    let (title, item_count) = match kind {
        StatusMenu::Language => ("选择语言模式", Language::ALL.len()),
        StatusMenu::LineEnding => ("选择行尾序列", 2),
        StatusMenu::Indentation => ("选择缩进", 6),
    };
    let width = 232.0;
    let height = 34.0 + item_count as f32 * 28.0 + 12.0;
    let x = (cx.window_width() - width - 10.0).max(8.0);
    let y = (cx.window_height() - STATUS_HEIGHT - height - 2.0).max(8.0);
    let mut menu = col()
        .key("status-menu")
        .absolute(x, y)
        .w(width)
        .padding(5.0)
        .gap(2.0)
        .radius(8.0)
        .fill(panel_raised())
        .border(1.0, line())
        .role("menu")
        .label(title)
        .child(
            row()
                .w_full()
                .h(26.0)
                .px(8.0)
                .center_y()
                .child(text(title).font(ui(8.8, 600.0)).color(text_low())),
        );
    match kind {
        StatusMenu::Language => {
            let current = s.active_document().map(|document| document.language);
            for (index, language) in Language::ALL.into_iter().enumerate() {
                let label = language.label().to_owned();
                menu = menu.child(status_menu_item(
                    label,
                    current == Some(language),
                    format!("status-language-{index}"),
                    move |s, tx| s.set_active_document_language(language, tx),
                ));
            }
        }
        StatusMenu::LineEnding => {
            let crlf = s
                .active_document()
                .is_some_and(|document| document.edit.text.contains("\r\n"));
            menu = menu
                .child(status_menu_item(
                    "LF（\\n）".to_owned(),
                    !crlf,
                    "status-eol-lf".to_owned(),
                    |s, tx| s.set_active_line_ending(false, tx),
                ))
                .child(status_menu_item(
                    "CRLF（\\r\\n）".to_owned(),
                    crlf,
                    "status-eol-crlf".to_owned(),
                    |s, tx| s.set_active_line_ending(true, tx),
                ));
        }
        StatusMenu::Indentation => {
            let settings = &s.editor_settings;
            for (use_tabs, width) in [
                (false, 2usize),
                (false, 4),
                (false, 8),
                (true, 2),
                (true, 4),
                (true, 8),
            ] {
                let checked = settings.use_tabs == use_tabs && settings.tab_width == width;
                let label = format!("{}: {width}", if use_tabs { "制表符" } else { "空格" });
                let key = format!(
                    "status-indent-{}-{width}",
                    if use_tabs { "tabs" } else { "spaces" }
                );
                menu = menu.child(status_menu_item(label, checked, key, move |s, tx| {
                    s.apply_indent_choice(use_tabs, width, tx);
                }));
            }
        }
    }
    col()
        .key("status-menu-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::TRANSPARENT)
                .on_press(|s: &mut App, _: &mut Tx| {
                    s.status_menu = None;
                }),
        )
        .child(menu)
}

fn context_menu_item(
    label: &'static str,
    shortcut: &'static str,
    danger: bool,
    key: &'static str,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    context_menu_item_owned(label.to_owned(), shortcut, danger, key.to_owned(), action)
}

fn context_menu_item_owned(
    label: String,
    shortcut: &'static str,
    danger: bool,
    key: String,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let color = if danger { theme::danger() } else { text_mid() };
    let mut item = row()
        .key(key)
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(4.0)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.07))
        .no_focus_ring()
        .role("menuitem")
        .help(label.clone())
        .on_press(action)
        .child(text(label).font(ui(10.0, 460.0)).color(color).grow(1.0))
        .child(text(shortcut).font(mono(8.5)).color(text_low()));
    item = item.hover_fill(Color::WHITE.alpha(0.06));
    item
}

fn project_display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn workspace_section_label(key: &'static str, label: String, count: usize) -> El {
    row()
        .key(key)
        .w_full()
        .px(10.0)
        .pt(6.0)
        .pb(3.0)
        .gap(6.0)
        .center_y()
        .child(text(label).font(ui(9.2, 600.0)).color(text_low()).grow(1.0))
        .child(
            text(count.to_string())
                .font(mono(7.6))
                .color(text_low())
                .px(4.0)
                .py(1.0)
                .radius(3.0)
                .fill(Color::WHITE.alpha(0.045)),
        )
}

fn workspace_project_action(
    key: String,
    label: String,
    help: String,
    disabled: bool,
    content: El,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .size(22.0, 22.0)
        .center()
        .radius(4.0)
        .focusable(!disabled)
        .disabled(disabled)
        .role("button")
        .label(label)
        .help(help)
        .hover_fill(Color::WHITE.alpha(if disabled { 0.0 } else { 0.06 }))
        .press_fill(Color::WHITE.alpha(if disabled { 0.0 } else { 0.11 }))
        .press_scale(if disabled { 1.0 } else { 0.92 })
        .on_press(move |s: &mut App, tx: &mut Tx| {
            if !disabled {
                action(s, tx);
            }
        })
        .child(content)
}

fn workspace_external_action(
    key: &'static str,
    icon_name: &'static rune::Icon,
    label: String,
    help: String,
    action: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    row()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(5.0)
        .fill(Color::WHITE.alpha(0.035))
        .hover_fill(Color::WHITE.alpha(0.065))
        .press_fill(Color::WHITE.alpha(0.11))
        .press_scale(0.97)
        .focusable(true)
        .focus_fill(Color::WHITE.alpha(0.07))
        .no_focus_ring()
        .role("button")
        .label(label.clone())
        .help(help)
        .on_press(action)
        .child(icon(icon_name, 12.0).color(text_low()))
        .child(
            text(label)
                .font(ui(9.3, 500.0))
                .color(text_mid())
                .truncate(),
        )
}

fn workspace_recent_row(
    s: &App,
    project: &RecentProject,
    visible_index: usize,
    selected: usize,
    activity: &super::workspace_activity::WorkspaceActivitySnapshot,
) -> El {
    let path = project.path.clone();
    let name = project_display_name(&path);
    let path_label = path.display().to_string();
    let worktree = s.git_worktree_for_root(&path);
    let is_worktree = worktree.is_some();
    let worktree_branch = worktree.and_then(|worktree| worktree.branch.clone());
    let worktree_path_label = worktree_branch.as_ref().map_or_else(
        || path_label.clone(),
        |branch| format!("{path_label} · 分支 {branch}"),
    );
    let activity_summary = activity.summary(&path_label);
    let pinned = project.is_pinned();
    let archived = project.is_archived();
    let switch_path = path.clone();
    let project_item = row()
        .key(format!("workspace-menu-project-{visible_index}"))
        .grow(1.0)
        .min_w(0.0)
        .h(40.0)
        .pl(8.0)
        .pr(4.0)
        .gap(7.0)
        .center_y()
        .radius(5.0)
        .focusable(true)
        .focus_fill(if selected == visible_index + 3 {
            blue().alpha(0.20)
        } else {
            Color::WHITE.alpha(0.07)
        })
        .no_focus_ring()
        .role("button")
        .label(format!("切换到 {name}"))
        .help(path_label.clone());
    let project_item = if selected == visible_index + 3 {
        project_item.fill(blue().alpha(0.14))
    } else {
        project_item.hover_fill(Color::WHITE.alpha(0.06))
    };
    let project_item = project_item
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.switch_to_recent_project(switch_path.clone(), tx)
        })
        .child(icon(&ic::FOLDER, 13.0).color(if pinned {
            amber()
        } else if archived {
            text_low().alpha(0.65)
        } else {
            text_low()
        }))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .gap(5.0)
                        .center_y()
                        .child(
                            text(name.clone())
                                .font(ui(10.2, if pinned { 580.0 } else { 500.0 }))
                                .color(if archived {
                                    text_low()
                                } else if pinned {
                                    text_hi()
                                } else {
                                    text_mid()
                                })
                                .grow(1.0)
                                .truncate(),
                        )
                        .child(if is_worktree {
                            badge("工作树", blue_soft())
                        } else {
                            el()
                        })
                        .child(if archived {
                            el()
                        } else if let Some((label, color)) = activity_summary.compact_badge() {
                            badge(label, color)
                        } else {
                            el()
                        }),
                )
                .child(
                    text(worktree_path_label)
                        .font(mono(8.2))
                        .color(if archived {
                            text_low().alpha(0.7)
                        } else {
                            text_low()
                        })
                        .truncate(),
                ),
        );

    let pin_path = path.clone();
    let pin = workspace_project_action(
        format!("workspace-menu-pin-{visible_index}"),
        format!("{}固定工作区 {name}", if pinned { "取消" } else { "" }),
        if archived {
            "请先恢复该工作区".to_owned()
        } else if pinned {
            "取消固定，恢复到普通工作区顺序".to_owned()
        } else {
            "固定到工作区列表顶部".to_owned()
        },
        archived,
        text(if pinned { "★" } else { "☆" })
            .font(ui(12.0, 520.0))
            .color(if archived {
                text_low().alpha(0.35)
            } else if pinned {
                amber()
            } else {
                text_low()
            }),
        move |s: &mut App, tx: &mut Tx| s.toggle_recent_project_pin(&pin_path, tx),
    );

    let archive_path = path.clone();
    let archive = workspace_project_action(
        format!("workspace-menu-archive-{visible_index}"),
        format!("{}工作区 {name}", if archived { "恢复" } else { "归档" }),
        if archived {
            "恢复到工作区列表".to_owned()
        } else {
            "从活动列表收起，可随时恢复".to_owned()
        },
        false,
        icon(if archived { &ic::REFRESH } else { &ic::ARCHIVE }, 12.0).color(if archived {
            blue_soft()
        } else {
            text_low()
        }),
        move |s: &mut App, tx: &mut Tx| s.toggle_recent_project_archived(&archive_path, tx),
    );

    let up_path = path.clone();
    let up_disabled = !s.can_move_recent_project(&path, RecentProjectMove::Up);
    let up = workspace_project_action(
        format!("workspace-menu-up-{visible_index}"),
        format!("上移工作区 {name}"),
        "在当前分组内上移".to_owned(),
        up_disabled,
        text("↑").font(ui(11.0, 520.0)).color(if up_disabled {
            text_low().alpha(0.35)
        } else {
            text_low()
        }),
        move |s: &mut App, tx: &mut Tx| s.move_recent_project(&up_path, RecentProjectMove::Up, tx),
    );

    let down_path = path.clone();
    let down_disabled = !s.can_move_recent_project(&path, RecentProjectMove::Down);
    let down = workspace_project_action(
        format!("workspace-menu-down-{visible_index}"),
        format!("下移工作区 {name}"),
        "在当前分组内下移".to_owned(),
        down_disabled,
        text("↓").font(ui(11.0, 520.0)).color(if down_disabled {
            text_low().alpha(0.35)
        } else {
            text_low()
        }),
        move |s: &mut App, tx: &mut Tx| {
            s.move_recent_project(&down_path, RecentProjectMove::Down, tx)
        },
    );

    let remove_path = path;
    let remove_name = name;
    let remove = workspace_project_action(
        format!("workspace-menu-remove-{visible_index}"),
        format!("从工作区库移除 {remove_name}"),
        "只移除记录，不会删除磁盘文件".to_owned(),
        false,
        icon(&ic::XMARK_SMALL, 12.0).color(text_low()),
        move |s: &mut App, _: &mut Tx| s.forget_recent_project(&remove_path),
    );

    row()
        .key(format!("workspace-menu-row-{visible_index}"))
        .w_full()
        .min_h(44.0)
        .gap(1.0)
        .center_y()
        .child(project_item)
        .child(
            row()
                .gap(1.0)
                .center_y()
                .child(pin)
                .child(archive)
                .child(up)
                .child(down)
                .child(remove),
        )
}

fn workspace_switcher_overlay(s: &App) -> El {
    let activity = super::workspace_activity::snapshot(s);
    let current_root = s.workspace_root().map(Path::to_path_buf);
    let current_name = s.workspace.as_ref().map_or_else(
        || "未打开工作区".to_owned(),
        |workspace| workspace.snapshot().name.clone(),
    );
    let current_worktree_branch = current_root
        .as_deref()
        .and_then(|root| s.git_worktree_for_root(root))
        .and_then(|worktree| worktree.branch.clone());
    let current_path = current_root.as_ref().map_or_else(
        || "选择一个本地项目开始".to_owned(),
        |root| root.display().to_string(),
    );
    let current_path = match current_worktree_branch.as_ref() {
        Some(branch) => format!("{current_path} · 分支 {branch}"),
        None => current_path,
    };
    let current_summary = activity.summary(
        &current_root
            .as_ref()
            .map_or_else(String::new, |root| root.to_string_lossy().into_owned()),
    );
    let current_project = current_root
        .as_deref()
        .and_then(|root| s.recent_project_entry(root))
        .cloned();
    let selected = s.workspace_switcher_selected;
    let open_file_item = context_menu_item(
        "打开文件…",
        "⌘O",
        false,
        "workspace-menu-open-file",
        |s, tx| {
            s.workspace_switcher_open = false;
            s.open_file_dialog(tx);
        },
    );
    let open_file_item = if selected == 0 {
        open_file_item.fill(blue().alpha(0.14))
    } else {
        open_file_item
    };
    let open_folder_item = context_menu_item(
        "打开项目文件夹…",
        "⌃⌘O",
        false,
        "workspace-menu-open-folder",
        |s, tx| {
            s.workspace_switcher_open = false;
            s.open_folder_dialog(tx);
        },
    );
    let open_folder_item = if selected == 1 {
        open_folder_item.fill(blue().alpha(0.14))
    } else {
        open_folder_item
    };
    let new_worktree_item = context_menu_item(
        "新建 Git 工作树…",
        "git",
        false,
        "workspace-menu-new-worktree",
        |s, tx| s.open_new_worktree_prompt(tx),
    );
    let new_worktree_item = if selected == 2 {
        new_worktree_item.fill(blue().alpha(0.14))
    } else {
        new_worktree_item
    };
    let current_pinned = current_project
        .as_ref()
        .is_some_and(RecentProject::is_pinned);
    let current_pin = current_project.map(|project| {
        let path = project.path.clone();
        let name = project_display_name(&path);
        workspace_project_action(
            "workspace-menu-current-pin".to_owned(),
            format!(
                "{}固定当前工作区 {name}",
                if current_pinned { "取消" } else { "" }
            ),
            if current_pinned {
                "取消固定".to_owned()
            } else {
                "固定到工作区列表顶部".to_owned()
            },
            false,
            text(if current_pinned { "★" } else { "☆" })
                .font(ui(12.0, 520.0))
                .color(if current_pinned { amber() } else { text_low() }),
            move |s: &mut App, tx: &mut Tx| s.toggle_recent_project_pin(&path, tx),
        )
    });
    let current_row = row()
        .key("workspace-menu-current")
        .w_full()
        .h(50.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(5.0)
        .fill(Color::WHITE.alpha(0.035))
        .child(icon(&ic::FOLDER, 14.0).color(if current_pinned { amber() } else { text_low() }))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .gap(5.0)
                        .center_y()
                        .child(
                            text(current_name)
                                .font(ui(10.5, 560.0))
                                .color(text_hi())
                                .grow(1.0)
                                .truncate(),
                        )
                        .child(
                            if let Some((label, color)) = current_summary.compact_badge() {
                                badge(label, color)
                            } else {
                                el()
                            },
                        )
                        .child(if current_worktree_branch.is_some() {
                            badge("工作树", blue_soft())
                        } else {
                            el()
                        }),
                )
                .child(
                    text(current_path)
                        .font(mono(8.5))
                        .color(text_low())
                        .truncate(),
                ),
        )
        .child(badge("当前", blue_soft()));
    let current_row = if let Some(current_pin) = current_pin {
        current_row.child(current_pin)
    } else {
        current_row
    };
    let mut menu = col()
        .key("workspace-switcher")
        .absolute(12.0, 44.0)
        .w(404.0)
        .padding(6.0)
        .gap(3.0)
        .radius(8.0)
        .fill(panel_raised())
        .border(1.0, line())
        .role("menu")
        .label("项目切换器")
        .child(open_file_item)
        .child(open_folder_item)
        .child(new_worktree_item)
        .child(el().w_full().h(1.0).my(4.0).fill(line()))
        .child(
            row()
                .key("workspace-menu-current-label")
                .w_full()
                .px(10.0)
                .pt(5.0)
                .pb(4.0)
                .child(text("当前工作区").font(ui(9.4, 600.0)).color(text_low())),
        )
        .child(current_row);
    let recent = s.other_recent_projects();
    let visible = s.visible_other_recent_projects();
    let pinned_projects = recent
        .iter()
        .filter(|project| project.is_pinned() && !project.is_archived())
        .cloned()
        .collect::<Vec<_>>();
    let active_projects = recent
        .iter()
        .filter(|project| !project.is_pinned() && !project.is_archived())
        .cloned()
        .collect::<Vec<_>>();
    let archived_projects = recent
        .iter()
        .filter(|project| project.is_archived())
        .cloned()
        .collect::<Vec<_>>();
    let active_count = pinned_projects.len() + active_projects.len();
    menu = menu.child(workspace_section_label(
        "workspace-menu-recent-label",
        "工作区".to_owned(),
        active_count,
    ));
    let mut recent_list = col().key("workspace-menu-recent-list").w_full().gap(1.0);
    if active_count == 0 && archived_projects.is_empty() {
        recent_list = recent_list.child(
            row()
                .key("workspace-menu-recent-empty")
                .w_full()
                .h(46.0)
                .px(10.0)
                .center_y()
                .child(
                    text("还没有其他工作区，可从上方打开文件夹")
                        .font(ui(10.0, 450.0))
                        .color(text_low()),
                ),
        );
    }
    if !pinned_projects.is_empty() {
        recent_list = recent_list.child(workspace_section_label(
            "workspace-menu-pinned-label",
            "已固定".to_owned(),
            pinned_projects.len(),
        ));
        for project in &pinned_projects {
            let index = visible
                .iter()
                .position(|entry| entry.path == project.path)
                .unwrap_or(0);
            recent_list =
                recent_list.child(workspace_recent_row(s, project, index, selected, &activity));
        }
    }
    for project in &active_projects {
        let index = visible
            .iter()
            .position(|entry| entry.path == project.path)
            .unwrap_or(0);
        recent_list =
            recent_list.child(workspace_recent_row(s, project, index, selected, &activity));
    }
    if !archived_projects.is_empty() {
        let expanded = s.workspace_archived_expanded;
        recent_list = recent_list.child(
            row()
                .key("workspace-menu-archived-toggle")
                .w_full()
                .h(30.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .radius(4.0)
                .hover_fill(Color::WHITE.alpha(0.055))
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.07))
                .no_focus_ring()
                .role("button")
                .label(format!(
                    "{}已归档工作区，{} 个",
                    if expanded { "收起" } else { "展开" },
                    archived_projects.len()
                ))
                .help(if expanded {
                    "收起归档工作区"
                } else {
                    "显示归档工作区"
                })
                .on_press(|s: &mut App, tx: &mut Tx| {
                    s.toggle_workspace_archived_projects(tx);
                })
                .child(
                    icon(
                        if expanded {
                            &ic::CHEVRON_DOWN
                        } else {
                            &ic::CHEVRON_RIGHT
                        },
                        10.0,
                    )
                    .color(text_low()),
                )
                .child(
                    text("已归档")
                        .font(ui(9.2, 580.0))
                        .color(text_low())
                        .grow(1.0),
                )
                .child(
                    text(archived_projects.len().to_string())
                        .font(mono(7.6))
                        .color(text_low())
                        .px(4.0)
                        .py(1.0)
                        .radius(3.0)
                        .fill(Color::WHITE.alpha(0.045)),
                ),
        );
        if expanded {
            for project in &archived_projects {
                let index = visible
                    .iter()
                    .position(|entry| entry.path == project.path)
                    .unwrap_or(0);
                recent_list =
                    recent_list.child(workspace_recent_row(s, project, index, selected, &activity));
            }
        }
    }
    menu = menu.child(
        col()
            .key("workspace-menu-recent-scroll")
            .w_full()
            .max_h(360.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(recent_list),
    );
    if s.workspace_root().is_some() {
        let reveal_label = ExternalApp::FileManager.menu_label();
        let mut actions = row()
            .key("workspace-external-actions")
            .w_full()
            .gap(6.0)
            .child(workspace_external_action(
                "workspace-open-file-manager",
                &ic::FOLDER,
                reveal_label.clone(),
                reveal_label,
                |s, _tx| {
                    s.workspace_switcher_open = false;
                    s.open_workspace_in_external(ExternalApp::FileManager);
                },
            ));
        if s.external_apps.contains(&ExternalApp::Terminal) {
            let terminal_label = ExternalApp::Terminal.menu_label();
            actions = actions.child(workspace_external_action(
                "workspace-open-terminal",
                &ic::TERMINAL,
                terminal_label.clone(),
                terminal_label,
                |s, _tx| {
                    s.workspace_switcher_open = false;
                    s.open_workspace_in_external(ExternalApp::Terminal);
                },
            ));
        }
        menu = menu
            .child(el().w_full().h(1.0).my(4.0).fill(line()))
            .child(actions);
    }
    col()
        .key("workspace-switcher-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::TRANSPARENT)
                .on_press(|s: &mut App, _: &mut Tx| {
                    s.workspace_switcher_open = false;
                }),
        )
        .child(menu)
}

fn project_context_menu(s: &App, _k: &runes_kit::Kit, cx: &Cx<App>) -> El {
    let Some((target, point)) = s.project_menu.as_ref() else {
        return el();
    };
    let target = target.clone();
    let is_dir = s
        .project_tree
        .get(&target.to_string_lossy())
        .is_some_and(|node| node.dir);
    let parent = if is_dir {
        target.clone()
    } else {
        target
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(PathBuf::from)
            .unwrap_or_default()
    };
    let external_menu_rows = s.external_apps.len() + usize::from(!is_dir);
    let estimated_height = 392.0 + 28.0 * external_menu_rows as f32;
    let x = point.x.clamp(8.0, (cx.window_width() - 232.0).max(8.0));
    let y = point
        .y
        .clamp(8.0, (cx.window_height() - estimated_height).max(8.0));
    let mut menu = col()
        .key("project-context-menu")
        .absolute(x, y)
        .w(224.0)
        .padding(5.0)
        .gap(2.0)
        .radius(8.0)
        .fill(panel_raised())
        .border(1.0, line())
        .role("menu")
        .label("项目文件操作");
    if !is_dir {
        let open_target = target.clone();
        menu = menu.child(context_menu_item(
            "打开",
            "Return",
            false,
            "project-menu-open",
            move |s, tx| {
                s.project_menu = None;
                if s.open_relative_path(open_target.clone(), None) {
                    focus_active_editor(s, tx);
                }
            },
        ));
        let side_target = target.clone();
        menu = menu.child(context_menu_item(
            "在另一编辑组打开",
            "",
            false,
            "project-menu-open-to-side",
            move |s, tx| {
                s.project_menu = None;
                s.open_relative_path_in_other_group(side_target.clone(), None, tx);
            },
        ));
        let context_target = target.clone();
        menu = menu.child(context_menu_item(
            "加入 AI 上下文",
            "",
            false,
            "project-menu-add-ai-context",
            move |s, tx| {
                s.project_menu = None;
                if s.open_relative_path(context_target.clone(), None) {
                    s.add_active_file_to_ai_context();
                    focus_active_editor(s, tx);
                }
            },
        ));
    }
    let paste_parent = parent.clone();
    let new_file_parent = parent.clone();
    let new_dir_parent = parent;
    menu = menu
        .child(context_menu_item(
            "新建文件…",
            "⌘N",
            false,
            "project-menu-new-file",
            move |s, tx| {
                s.project_menu = None;
                s.open_new_file_in(new_file_parent.clone(), tx);
            },
        ))
        .child(context_menu_item(
            "新建目录…",
            "⌥⌘N",
            false,
            "project-menu-new-directory",
            move |s, tx| {
                s.project_menu = None;
                s.open_new_directory_in(new_dir_parent.clone(), tx);
            },
        ))
        .child(el().w_full().h(1.0).my(2.0).fill(line()));
    let copy_entry = target.clone();
    menu = menu.child(context_menu_item(
        "复制",
        "⌘C",
        false,
        "project-menu-copy-entry",
        move |s, _tx| {
            s.project_menu = None;
            s.set_project_clipboard(copy_entry.clone(), super::ProjectClipboardMode::Copy);
        },
    ));
    let cut_entry = target.clone();
    menu = menu.child(context_menu_item(
        "剪切",
        "⌘X",
        false,
        "project-menu-cut-entry",
        move |s, _tx| {
            s.project_menu = None;
            s.set_project_clipboard(cut_entry.clone(), super::ProjectClipboardMode::Cut);
        },
    ));
    let paste_parent = paste_parent.clone();
    menu = menu.child(context_menu_item(
        "粘贴到此处",
        "⌘V",
        false,
        "project-menu-paste-entry",
        move |s, tx| {
            s.project_menu = None;
            s.paste_project_entry_into(paste_parent.clone(), tx);
        },
    ));
    menu = menu.child(el().w_full().h(1.0).my(2.0).fill(line()));
    let rename_target = target.clone();
    menu = menu.child(context_menu_item(
        "重命名…",
        "F2",
        false,
        "project-menu-rename",
        move |s, tx| {
            s.project_menu = None;
            s.open_rename_for(rename_target.clone(), tx);
        },
    ));
    let copy_target = target.clone();
    menu = menu.child(context_menu_item(
        "复制完整路径",
        "⌥⌘C",
        false,
        "project-menu-copy-path",
        move |s, tx| {
            s.project_menu = None;
            let absolute = s
                .workspace_root()
                .map(|root| root.join(&copy_target))
                .unwrap_or_else(|| copy_target.clone());
            tx.copy(absolute.to_string_lossy().into_owned());
            s.notice = Some(format!("已复制 {}", absolute.display()));
        },
    ));
    let external_target = s
        .workspace_root()
        .map(|root| root.join(&target))
        .unwrap_or_else(|| target.clone());
    menu = menu.child(el().w_full().h(1.0).my(2.0).fill(line()));
    for app in s
        .external_apps
        .iter()
        .copied()
        .filter(|app| matches!(app, ExternalApp::FileManager | ExternalApp::Terminal))
    {
        let open_target = external_target.clone();
        menu = menu.child(context_menu_item_owned(
            app.menu_label(),
            "",
            false,
            format!("project-menu-open-in-{}", app.id()),
            move |s, _tx| {
                s.project_menu = None;
                s.open_in_external(open_target.clone(), app);
            },
        ));
    }
    if !is_dir {
        let open_target = external_target.clone();
        menu = menu.child(context_menu_item_owned(
            ExternalApp::DefaultApp.menu_label(),
            "",
            false,
            "project-menu-open-in-default".to_owned(),
            move |s, _tx| {
                s.project_menu = None;
                s.open_in_external(open_target.clone(), ExternalApp::DefaultApp);
            },
        ));
    }
    for app in s
        .external_apps
        .iter()
        .copied()
        .filter(|app| !matches!(app, ExternalApp::FileManager | ExternalApp::Terminal))
    {
        let open_target = external_target.clone();
        menu = menu.child(context_menu_item_owned(
            app.menu_label(),
            "",
            false,
            format!("project-menu-open-in-{}", app.id()),
            move |s, _tx| {
                s.project_menu = None;
                s.open_in_external(open_target.clone(), app);
            },
        ));
    }
    menu = menu.child(el().w_full().h(1.0).my(2.0).fill(line()));
    let delete_target = target;
    menu = menu.child(context_menu_item(
        "删除…",
        "",
        true,
        "project-menu-delete",
        move |s, tx| {
            s.project_menu = None;
            s.open_delete_for(delete_target.clone(), tx);
        },
    ));

    col()
        .key("project-context-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(Color::TRANSPARENT)
                .on_press(|s: &mut App, _tx: &mut Tx| s.project_menu = None),
        )
        .child(menu)
}

fn quit_prompt_overlay(s: &App, k: &runes_kit::Kit, window_height: f32) -> El {
    let dirty_count = s
        .documents
        .iter()
        .filter(|document| document.dirty())
        .count();
    let (top, card_max_height) = super::pages::dialog_vertical_bounds(window_height, 110.0, 300.0);
    col()
        .key("quit-prompt-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .items_center()
        .justify_start()
        .pt(top)
        .px(16.0)
        .fill(Color::BLACK.alpha(0.56))
        .child(
            col()
                .key("quit-prompt-dialog")
                .w_full()
                .max_w(460.0)
                .min_w(0.0)
                .max_h(card_max_height)
                .padding(16.0)
                .gap(12.0)
                .radius(6.0)
                .fill(panel_raised())
                .border(1.0, line())
                .role("dialog")
                .label("退出前保存更改")
                .child(
                    text("退出前保存更改")
                        .font(ui(12.5, 650.0))
                        .color(text_hi()),
                )
                .child(
                    text(format!(
                        "还有 {dirty_count} 个文件包含未保存的修改。是否先保存全部文件？"
                    ))
                    .font(ui(10.5, 440.0))
                    .color(text_mid())
                    .wrap(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text("Enter 保存并退出 · Esc 取消")
                                .font(ui(9.2, 440.0))
                                .color(text_low())
                                .grow(1.0),
                        )
                        .child(
                            Button::new("取消")
                                .variant(ButtonVariant::Ghost)
                                .control_size(ControlSize::Small)
                                .on_press(App::cancel_quit)
                                .build(k)
                                .key("quit-cancel"),
                        )
                        .child(
                            Button::new("不保存")
                                .variant(ButtonVariant::Danger)
                                .control_size(ControlSize::Small)
                                .on_press(App::discard_and_quit)
                                .build(k)
                                .key("quit-discard"),
                        )
                        .child(
                            Button::new("保存并退出")
                                .variant(ButtonVariant::Submit)
                                .control_size(ControlSize::Small)
                                .on_press(App::save_all_and_quit)
                                .build(k)
                                .key("quit-save-all"),
                        ),
                ),
        )
}

fn badge(label: impl rune::IntoTextStr, color: Color) -> El {
    text(label)
        .font(ui(9.0, 650.0))
        .color(color)
        .px(6.0)
        .py(1.0)
        .radius(8.0)
        .fill(color.alpha(0.16))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::edit::Caret;

    fn popup_items<'a>(menu: &'a PopupMenu, items: &mut Vec<(&'a str, bool, bool)>) {
        for entry in menu.entries() {
            match entry {
                rune::PopupEntry::Item(item) => {
                    items.push((item.id(), item.is_enabled(), item.is_checked()));
                }
                rune::PopupEntry::Submenu { menu, .. } => popup_items(menu, items),
                _ => {}
            }
        }
    }

    #[test]
    fn editor_context_menu_preserves_native_items_and_reflects_editor_state() {
        let base = PopupMenu::new().item(PopupItem::new("copy", "复制"));
        let menu = extend_editor_context_menu(
            base,
            EditorContextMenuState {
                word_wrap: true,
                has_selection: false,
                can_select_occurrences: false,
                can_comment: false,
                can_block_comment: false,
                can_indent: false,
                can_outdent: false,
                can_join: false,
                can_expand: false,
                can_shrink: false,
                can_expand_line: false,
                can_add_cursors_to_line_ends: false,
                can_column_select: false,
                can_match_bracket: false,
                can_format: true,
                can_sort: false,
                can_run_in_terminal: false,
                can_add_ai_line_comment: false,
            },
        );
        let mut items = Vec::new();
        popup_items(&menu, &mut items);
        assert_eq!(
            items,
            vec![
                ("copy", true, false),
                ("ide:toggle-comment", false, false),
                ("ide:toggle-block-comment", false, false),
                ("ide:indent-lines", false, false),
                ("ide:outdent-lines", false, false),
                ("ide:join-lines", false, false),
                ("ide:expand-selection", false, false),
                ("ide:shrink-selection", false, false),
                ("ide:expand-line-selection", false, false),
                ("ide:go-to-matching-bracket", false, false),
                ("ide:select-all-occurrences", false, false),
                ("ide:add-cursors-to-line-ends", false, false),
                ("ide:column-select-up", false, false),
                ("ide:column-select-down", false, false),
                ("ide:format-document", true, false),
                ("ide:run-selection-terminal", false, false),
                ("ide:toggle-wrap", true, true),
                ("ide:transform-upper", false, false),
                ("ide:transform-lower", false, false),
                ("ide:transform-title", false, false),
                ("ide:sort-lines-asc", false, false),
                ("ide:sort-lines-desc", false, false),
                ("ide:trim-trailing-whitespace", true, false),
                ("ide:toggle-fold", true, false),
                ("ide:fold-all", true, false),
                ("ide:unfold-all", true, false),
                ("ide:quick-edit-ai", true, false),
                ("ide:ask-ai-selection", false, false),
                ("ide:ai-review-selection", false, false),
                ("ide:ai-refactor-selection", false, false),
                ("ide:ai-test-selection", false, false),
                ("ide:ai-document-selection", false, false),
                ("ide:add-selection-context", false, false),
                ("ide:add-ai-line-comment", false, false),
                ("ide:add-file-context", true, false),
                ("ide:go-to-definition", true, false),
                ("ide:find-references", true, false),
                ("ide:rename-symbol", true, false),
                ("ide:quick-fix", true, false),
                ("ide:toggle-breakpoint", true, false),
                ("ide:start-debug", true, false),
                ("ide:stop-debug", true, false),
            ]
        );
        assert_eq!(
            menu.entries()
                .iter()
                .filter(|entry| matches!(entry, rune::PopupEntry::Separator))
                .count(),
            5
        );
        assert!(menu.entries().iter().any(|entry| matches!(
            entry,
            rune::PopupEntry::Submenu {
                title,
                enabled: false,
                ..
            } if title == "询问 AI"
        )));
    }

    #[test]
    fn editor_context_menu_enables_text_transforms_for_an_active_selection() {
        let menu = extend_editor_context_menu(
            PopupMenu::new(),
            EditorContextMenuState {
                word_wrap: false,
                has_selection: true,
                can_select_occurrences: true,
                can_comment: true,
                can_block_comment: true,
                can_indent: true,
                can_outdent: true,
                can_join: true,
                can_expand: true,
                can_shrink: true,
                can_expand_line: true,
                can_add_cursors_to_line_ends: true,
                can_column_select: true,
                can_match_bracket: true,
                can_format: true,
                can_sort: true,
                can_run_in_terminal: true,
                can_add_ai_line_comment: true,
            },
        );
        let mut items = Vec::new();
        popup_items(&menu, &mut items);
        for id in [
            "ide:toggle-block-comment",
            "ide:indent-lines",
            "ide:outdent-lines",
            "ide:join-lines",
            "ide:expand-selection",
            "ide:shrink-selection",
            "ide:expand-line-selection",
            "ide:add-cursors-to-line-ends",
            "ide:column-select-up",
            "ide:column-select-down",
            "ide:go-to-matching-bracket",
            "ide:select-all-occurrences",
            "ide:transform-upper",
            "ide:transform-lower",
            "ide:transform-title",
            "ide:sort-lines-asc",
            "ide:sort-lines-desc",
            "ide:trim-trailing-whitespace",
            "ide:run-selection-terminal",
            "ide:quick-edit-ai",
            "ide:ask-ai-selection",
            "ide:ai-review-selection",
            "ide:ai-refactor-selection",
            "ide:ai-test-selection",
            "ide:ai-document-selection",
            "ide:add-ai-line-comment",
        ] {
            assert!(
                items
                    .iter()
                    .any(|(item_id, is_enabled, _)| { *item_id == id && *is_enabled }),
                "{id} should be enabled"
            );
        }
        assert!(menu.entries().iter().any(|entry| matches!(
            entry,
            rune::PopupEntry::Submenu {
                title,
                enabled: true,
                ..
            } if title == "询问 AI"
        )));
    }

    #[test]
    fn completion_window_keeps_selection_inside_visible_rows() {
        assert_eq!(completion_window(0, 0, 8), 0..0);
        assert_eq!(completion_window(2, 5, 8), 0..5);
        assert_eq!(completion_window(0, 20, 8), 0..8);
        assert_eq!(completion_window(4, 20, 8), 0..8);
        assert_eq!(completion_window(10, 20, 8), 6..14);
        assert_eq!(completion_window(19, 20, 8), 12..20);
        assert_eq!(completion_window(99, 20, 8), 12..20);
    }

    #[test]
    fn outline_labels_describe_document_structure_in_chinese() {
        assert_eq!(symbol_kind_display(SymbolKind::Heading, 1), "2 级标题");
        assert_eq!(symbol_kind_shortcut(SymbolKind::Heading, 1), "H2");
        assert_eq!(symbol_kind_display(SymbolKind::Property, 0), "属性");
        assert_eq!(symbol_kind_shortcut(SymbolKind::Property, 0), "");
    }

    #[test]
    fn active_symbol_chain_tracks_containing_types_and_members() {
        let text = "\
export class Counter {
  increment() {
    if (true) {
      return 1;
    }
  }
}
";
        let analysis =
            deveco_core::analyze_source(Path::new("src/Counter.ts"), Language::TypeScript, text);
        let cursor = text.find("return").unwrap();

        let names = active_symbol_chain(text, &analysis.symbols, cursor, Language::TypeScript)
            .into_iter()
            .map(|symbol| symbol.name)
            .collect::<Vec<_>>();

        assert_eq!(names, vec!["Counter", "increment"]);
        assert!(
            active_symbol_chain(text, &analysis.symbols, text.len(), Language::TypeScript)
                .is_empty()
        );
    }

    #[test]
    fn active_symbol_chain_tracks_markdown_heading_hierarchy() {
        let text =
            "# Guide\nintro\n## Install\nsteps\n### Linux\ndetails\n## Usage\nrun\n# Appendix\n";
        let analysis =
            deveco_core::analyze_source(Path::new("README.md"), Language::Markdown, text);

        let names = active_symbol_chain(
            text,
            &analysis.symbols,
            text.find("details").unwrap(),
            Language::Markdown,
        )
        .into_iter()
        .map(|symbol| symbol.name)
        .collect::<Vec<_>>();
        assert_eq!(names, vec!["Guide", "Install", "Linux"]);

        let names = active_symbol_chain(
            text,
            &analysis.symbols,
            text.find("run").unwrap(),
            Language::Markdown,
        )
        .into_iter()
        .map(|symbol| symbol.name)
        .collect::<Vec<_>>();
        assert_eq!(names, vec!["Guide", "Usage"]);
    }

    #[test]
    fn active_symbol_chain_ignores_braces_inside_strings_and_comments() {
        let text = "\
function outer() {
  const closing = \"}\";
  // }
  return closing;
}
";
        let analysis =
            deveco_core::analyze_source(Path::new("src/text.ts"), Language::TypeScript, text);
        let cursor = text.find("return").unwrap();

        let names = active_symbol_chain(text, &analysis.symbols, cursor, Language::TypeScript)
            .into_iter()
            .map(|symbol| symbol.name)
            .collect::<Vec<_>>();

        assert_eq!(names, vec!["outer"]);
    }

    #[test]
    fn hover_popup_prefers_the_editor_corner_and_clamps_to_the_window() {
        let (left, top) = hover_popup_position(120.0, 180.0, 420.0, 18.0, 240.0, 1200.0, 800.0);
        assert_eq!((left, top), (132.0, 206.0));

        let (left, top) = hover_popup_position(1160.0, 760.0, 420.0, 18.0, 240.0, 1200.0, 800.0);
        assert!(left >= 12.0);
        assert!(left + 420.0 <= 1200.0 - 12.0);
        assert!(top >= 12.0);
        assert!(top + 240.0 <= 800.0 - 12.0);
    }

    #[test]
    fn git_explorer_badges_match_common_editor_conventions() {
        assert_eq!(git_change_badge(GitChangeKind::Modified), "M");
        assert_eq!(git_change_badge(GitChangeKind::Added), "A");
        assert_eq!(git_change_badge(GitChangeKind::Untracked), "U");
        assert_eq!(git_change_badge(GitChangeKind::Unmerged), "!");
        assert_eq!(git_change_badge(GitChangeKind::Renamed), "R");
    }

    #[test]
    fn editor_selection_status_summarizes_characters_lines_and_multi_cursor() {
        let text = "alpha\n你好\nomega";
        let mut edit = TextEdit::new(text);
        assert_eq!(editor_selection_label(text, &edit), None);

        edit.set_selection(0, 5);
        assert_eq!(
            editor_selection_label(text, &edit).as_deref(),
            Some("已选 5 个字符")
        );

        let start = text.find("你好").unwrap();
        let end = text.find("om").unwrap() + "om".len();
        edit.set_selection(start, end);
        assert_eq!(
            editor_selection_label(text, &edit).as_deref(),
            Some("已选 5 个字符 · 2 行")
        );

        let crlf = "ab\r\ncd\r\nef";
        let mut crlf_edit = TextEdit::new(crlf);
        crlf_edit.set_selection(0, 4);
        assert_eq!(editor_selection_metrics(crlf, &crlf_edit).lines, 1);
        crlf_edit.set_selection(0, 5);
        assert_eq!(editor_selection_metrics(crlf, &crlf_edit).lines, 2);

        let multi_text = "foo bar\nbaz qux";
        let mut multi = TextEdit::new(multi_text);
        multi.set_carets(
            Caret::selection(0, 3),
            [Caret::selection(8, 11), Caret::caret(12)],
        );
        assert_eq!(
            editor_selection_label(multi_text, &multi).as_deref(),
            Some("3 个光标 · 已选 6 个字符 · 2 行")
        );

        let mut collapsed = TextEdit::new(multi_text);
        collapsed.set_carets(Caret::caret(0), [Caret::caret(8)]);
        assert_eq!(
            editor_selection_label(multi_text, &collapsed).as_deref(),
            Some("2 个光标")
        );

        let overlap_text = "abcdefg";
        let mut overlap = TextEdit::new(overlap_text);
        overlap.set_carets(Caret::selection(0, 5), [Caret::selection(3, 7)]);
        let metrics = editor_selection_metrics(overlap_text, &overlap);
        assert_eq!((metrics.cursors, metrics.selections), (1, 1));
        assert_eq!((metrics.characters, metrics.lines), (7, 1));
    }

    #[test]
    fn definition_click_requires_primary_modifier_on_single_glyph_press() {
        let cmd = rune::Mods {
            cmd: true,
            logo: true,
            ..rune::Mods::NONE
        };
        let ctrl = rune::Mods {
            ctrl: true,
            ..rune::Mods::NONE
        };
        let ctrl_on_other = rune::Mods {
            cmd: true,
            ctrl: true,
            logo: true,
            ..rune::Mods::NONE
        };
        assert_eq!(definition_click_offset_on(cmd, 1, Some(6), true), Some(6));
        assert_eq!(
            definition_click_offset_on(ctrl_on_other, 1, Some(6), false),
            Some(6)
        );
        assert_eq!(definition_click_offset_on(ctrl, 1, Some(6), true), None);
        assert_eq!(definition_click_offset_on(ctrl, 1, Some(6), false), None);
        assert_eq!(
            definition_click_offset_on(cmd | rune::Mods::SHIFT, 1, Some(6), true),
            None
        );
        assert_eq!(
            definition_click_offset_on(cmd | rune::Mods::ALT, 1, Some(6), true),
            None
        );
        assert_eq!(
            definition_click_offset_on(cmd | rune::Mods::CTRL, 1, Some(6), true),
            None
        );
        assert_eq!(
            definition_click_offset_on(ctrl_on_other | rune::Mods::SHIFT, 1, Some(6), false),
            None
        );
        assert_eq!(definition_click_offset_on(cmd, 2, Some(6), true), None);
        assert_eq!(definition_click_offset_on(cmd, 1, None, true), None);
        assert_eq!(
            definition_click_offset(rune::Mods::CMD, 1, Some(3)),
            Some(3)
        );
    }

    #[test]
    fn titlebar_compacts_only_for_bounded_narrow_windows() {
        assert!(titlebar_uses_compact_layout(640.0));
        assert!(titlebar_uses_compact_layout(819.5));
        assert!(!titlebar_uses_compact_layout(820.0));
        assert!(!titlebar_uses_compact_layout(1080.0));
        assert!(!titlebar_uses_compact_layout(f32::NAN));
        assert!(!titlebar_uses_compact_layout(0.0));
    }

    #[test]
    fn status_notice_widens_with_the_window_but_stays_bounded() {
        assert_eq!(status_notice_max_width(1480.0), 420.0);
        assert_eq!(status_notice_max_width(1100.0), 340.0);
        assert_eq!(status_notice_max_width(760.0), 180.0);
        assert_eq!(status_notice_max_width(0.0), 340.0);
        assert_eq!(status_notice_max_width(f32::NAN), 340.0);
    }

    #[test]
    fn update_banner_height_is_reserved_from_content_height() {
        let titlebar = 40.0;
        let without_banner = workbench_content_height(800.0, titlebar, false);
        let with_banner = workbench_content_height(800.0, titlebar, true);
        assert_eq!(without_banner, 800.0 - titlebar - STATUS_HEIGHT);
        assert_eq!(with_banner, without_banner - UPDATE_BANNER_HEIGHT);
        assert_eq!(workbench_content_height(50.0, titlebar, true), 0.0);
        assert_eq!(workbench_content_height(0.0, titlebar, false), 0.0);
    }
}
