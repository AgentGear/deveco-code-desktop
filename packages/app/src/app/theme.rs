use rune::{Color, TextStyle};
use rune_kit::Kit;
use rune_theme_opencode::kit as opencode_kit;

pub fn frame() -> Color {
    Color::srgb(0x181818)
}

pub fn island() -> Color {
    Color::srgb(0x181818)
}

pub fn editor() -> Color {
    Color::srgb(0x1F1F1F)
}

pub fn raised() -> Color {
    Color::srgb(0x252526)
}

pub fn border() -> Color {
    Color::srgb(0x303134)
}

pub fn accent() -> Color {
    Color::srgb(0x0E639C)
}

pub fn text() -> Color {
    Color::srgb(0xCCCCCC)
}

pub fn text_strong() -> Color {
    Color::srgb(0xF0F0F0)
}

pub fn text_muted() -> Color {
    Color::srgb(0x9D9D9D)
}

pub fn success() -> Color {
    Color::srgb(0x4FA37A)
}

pub fn warning() -> Color {
    Color::srgb(0xCCA700)
}

pub fn danger() -> Color {
    Color::srgb(0xE05252)
}

pub fn brand_violet() -> Color {
    Color::srgb(0x9A6BFF)
}

pub fn brand_iris() -> Color {
    Color::srgb(0xBE69FF)
}

pub fn brand_blue() -> Color {
    Color::srgb(0x6A8EFF)
}

pub fn brand_cyan() -> Color {
    Color::srgb(0x74D3F4)
}

pub fn brand_mint() -> Color {
    Color::srgb(0x92EBDD)
}

pub fn ui(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).lh((size * 1.38).max(size + 2.0))
}

pub fn mono(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
        .mono()
        .lh((size * 1.55).max(size + 4.0))
}

pub fn kit() -> &'static Kit {
    static KIT: std::sync::OnceLock<Kit> = std::sync::OnceLock::new();
    KIT.get_or_init(|| {
        let mut customized = opencode_kit(true).clone();
        customized.c.page = frame();
        customized.c.bg_base = island();
        customized.c.bg_deep = island();
        customized.c.layer_01 = raised();
        customized.c.layer_02 = raised();
        customized.c.layer_03 = border();
        customized.c.layer_04 = Color::srgb(0x2D2D30);
        customized.c.surface_base = island();
        customized.c.surface_weak = raised();
        customized.c.surface_hover = Color::srgb(0x2A2D2E);
        customized.c.surface_raised = raised();
        customized.c.surface_raised_base = raised();
        customized.c.surface_raised_hover = Color::srgb(0x2A2D2E);
        customized.c.surface_float = raised();
        customized.c.surface_disabled = Color::srgb(0x202122);
        customized.c.text_base = text();
        customized.c.text_muted = text_muted();
        customized.c.text_faint = Color::srgb(0x6E6E6E);
        customized.c.text_strong = text_strong();
        customized.c.text_accent = Color::srgb(0x75BFF5);
        customized.c.icon_base = text();
        customized.c.icon_muted = text_muted();
        customized.c.icon_faint = Color::srgb(0x6E6E6E);
        customized.c.icon_accent = Color::srgb(0x75BFF5);
        customized.c.border_muted = Color::srgb(0x2B2B2B);
        customized.c.border_base = border();
        customized.c.border_strong = Color::srgb(0x3E3E42);
        customized.c.border_focus = Color::WHITE.alpha(0.20);
        customized.c.border_weak = Color::srgb(0x2B2B2B);
        customized.c.border_hover = Color::srgb(0x3E3E42);
        customized.c.border_active = Color::WHITE.alpha(0.26);
        customized.c.bg_accent = accent();
        customized.c.hover = Color::WHITE.alpha(0.055);
        customized.c.pressed = Color::WHITE.alpha(0.09);
        customized.c.success.fg = success();
        customized.c.success.icon = success();
        customized.c.warning.fg = warning();
        customized.c.warning.icon = warning();
        customized.c.danger.fg = danger();
        customized.c.danger.icon = danger();
        customized.c.info.fg = Color::srgb(0x75BFF5);
        customized.c.info.icon = Color::srgb(0x75BFF5);
        customized.metrics.focus_ring = Some(rune_kit::FocusRingMetrics::inset(1.0));
        customized.radius.md = 4.0;
        customized
    })
}

pub fn tab_strip_kit() -> &'static Kit {
    static KIT: std::sync::OnceLock<Kit> = std::sync::OnceLock::new();
    KIT.get_or_init(|| {
        let mut customized = kit().clone();
        customized.c.border_focus = Color::TRANSPARENT;
        customized
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kit_uses_a_subtle_neutral_focus_ring() {
        let kit = kit();
        assert_eq!(kit.c.border_focus, Color::WHITE.alpha(0.20));
        assert_ne!(kit.c.border_focus, accent());
        assert_eq!(kit.c.border_active, Color::WHITE.alpha(0.26));
        assert_ne!(kit.c.border_active, accent());
        assert_eq!(
            kit.metrics.focus_ring,
            Some(rune_kit::FocusRingMetrics::inset(1.0))
        );
    }

    #[test]
    fn tab_strip_kit_removes_visible_focus_outline_without_changing_surfaces() {
        let base = kit();
        let tabs = tab_strip_kit();
        assert_eq!(tabs.c.border_focus, Color::TRANSPARENT);
        assert_eq!(tabs.c.pressed, base.c.pressed);
        assert_eq!(tabs.c.hover, base.c.hover);
        assert_eq!(tabs.c.bg_deep, base.c.bg_deep);
    }
}
