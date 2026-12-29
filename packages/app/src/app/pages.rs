use rune::{
    Color, Curve, Easing, El, Icon, ScrollFade, ScrollSpec, Transition, Tx, col, icon, row, text,
};
use rune_kit::Kit;
use rune_theme_opencode::icons as ic;

use super::{App, AppPage, badge, line, text_hi, text_low, text_mid, theme, ui};

pub(super) const PAGE_CONTENT_MAX_WIDTH: f32 = 1120.0;

pub(super) struct PageHeader {
    pub key: &'static str,
    pub icon: &'static Icon,
    pub accent: Color,
    pub title: String,
    pub subtitle: String,
    pub badge: Option<(String, Color)>,
    pub back_key: &'static str,
    pub back_help: &'static str,
    pub on_back: fn(&mut App, &mut Tx),
    pub actions: Vec<El>,
}

pub(super) fn view(s: &App, k: &Kit, page: AppPage) -> El {
    match page {
        AppPage::Settings => super::settings_panel::page(s, k),
        AppPage::Library => super::ai_library::library_page(s, k),
        AppPage::Discover => super::ai_discover::discover_page(s, k),
        AppPage::Experts => super::ai_experts::experts_page(s, k),
        AppPage::Automations => super::ai_mode::automations_page(s, k),
        AppPage::Skills => super::ai_mode::skills_page(s, k),
        AppPage::Memory => super::ai_mode::memory_page(s, k),
        AppPage::ProjectRules => super::ai_mode::project_rules_page(s, k),
        AppPage::Mcp => super::mcp_servers::page(s, k),
        AppPage::Notifications => super::ai_mode::notifications_page(s, k),
        AppPage::Activity => super::workspace_activity::workspace_activity_page(s, k),
    }
}

pub(super) fn page_frame(header: PageHeader, content: El) -> El {
    let mut bar = row()
        .key(format!("{}-header", header.key))
        .w_full()
        .h(70.0)
        .px(22.0)
        .gap(10.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], line())
        .child(
            row()
                .key(header.back_key)
                .h(30.0)
                .px(8.0)
                .gap(4.0)
                .center_y()
                .radius(6.0)
                .hover_fill(Color::WHITE.alpha(0.06))
                .press_fill(Color::WHITE.alpha(0.10))
                .press_scale(0.96)
                .press_motion(
                    Curve::tween(0.09, Easing::EASE_OUT),
                    Curve::tween(0.16, Easing::EASE_OUT),
                )
                .focusable(true)
                .focus_fill(Color::WHITE.alpha(0.08))
                .no_focus_ring()
                .role("button")
                .label("返回")
                .help(header.back_help)
                .on_press(header.on_back)
                .child(icon(&ic::ARROW_LEFT, 15.0).color(text_low()))
                .child(text("返回").font(ui(9.6, 520.0)).color(text_mid())),
        )
        .child(
            col()
                .size(32.0, 32.0)
                .center()
                .radius(8.0)
                .fill(header.accent.alpha(0.14))
                .child(icon(header.icon, 16.0).color(header.accent)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(header.title)
                        .font(ui(13.0, 650.0))
                        .color(text_hi())
                        .truncate(),
                )
                .child(
                    text(header.subtitle.clone())
                        .font(ui(8.8, 440.0))
                        .color(text_low())
                        .truncate()
                        .help(header.subtitle),
                ),
        );
    if let Some((label, color)) = header.badge {
        bar = bar.child(badge(label, color));
    }
    for action in header.actions {
        bar = bar.child(action);
    }
    col()
        .key(format!("page-{}", header.key))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::frame())
        .transition(Transition::opacity().combined(Transition::offset(0.0, 4.0)))
        .child(bar)
        .child(
            col()
                .key(format!("{}-scroll", header.key))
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
                            .key(format!("{}-content", header.key))
                            .w_full()
                            .max_w(PAGE_CONTENT_MAX_WIDTH)
                            .px(24.0)
                            .pt(22.0)
                            .pb(36.0)
                            .gap(14.0)
                            .child(content),
                    ),
                ),
        )
}

pub(super) fn responsive_columns(left: El, right: El, left_basis: f32, right_basis: f32) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .gap(16.0)
        .items_start()
        .flex_wrap()
        .child(left.grow(1.0).flex_basis(left_basis).min_w(0.0))
        .child(right.grow(1.0).flex_basis(right_basis).min_w(0.0))
}

pub(super) fn dialog_vertical_bounds(
    window_height: f32,
    preferred_top: f32,
    preferred_max_height: f32,
) -> (f32, f32) {
    let height = if window_height.is_finite() && window_height > 0.0 {
        window_height
    } else {
        900.0
    };
    let top = preferred_top.min((height * 0.12).max(12.0));
    let max_height = (height - top - 16.0).clamp(180.0, preferred_max_height.max(180.0));
    (top, max_height)
}

pub(super) fn content_card() -> El {
    col()
        .w_full()
        .min_w(0.0)
        .padding(12.0)
        .gap(6.0)
        .radius(10.0)
        .fill(Color::WHITE.alpha(0.028))
        .border(0.75, line().alpha(0.8))
}

pub(super) fn empty_card(content: El) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .padding(44.0)
        .items_center()
        .radius(10.0)
        .fill(Color::WHITE.alpha(0.02))
        .border(0.75, line().alpha(0.7))
        .child(content)
}

pub(super) fn column_heading(title: &str, detail: Option<String>) -> El {
    let mut heading = row().w_full().min_w(0.0).gap(8.0).center_y().child(
        text(title.to_owned())
            .font(ui(10.4, 620.0))
            .color(text_hi())
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    if let Some(detail) = detail {
        heading = heading.child(text(detail).font(ui(8.8, 440.0)).color(text_low()));
    }
    heading
}

#[cfg(test)]
mod tests {
    use super::dialog_vertical_bounds;

    #[test]
    fn dialog_vertical_bounds_fit_short_windows_without_overgrowing_tall_ones() {
        assert_eq!(dialog_vertical_bounds(900.0, 72.0, 580.0), (72.0, 580.0));
        assert_eq!(dialog_vertical_bounds(680.0, 64.0, 660.0), (64.0, 600.0));
        let (top, max_height) = dialog_vertical_bounds(520.0, 120.0, 480.0);
        assert!((top - 62.4).abs() < 0.01);
        assert!((max_height - 441.6).abs() < 0.01);
        assert_eq!(dialog_vertical_bounds(f32::NAN, 64.0, 660.0), (64.0, 660.0));
        assert_eq!(dialog_vertical_bounds(0.0, 64.0, 660.0), (64.0, 660.0));
    }
}
