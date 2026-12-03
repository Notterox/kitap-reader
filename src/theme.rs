//! The "Quiet" look: dark, nearly colourless chrome.

use egui::{Color32, CornerRadius, Stroke, Visuals};

pub const BG: Color32 = Color32::from_rgb(0x12, 0x12, 0x12);
pub const SURFACE: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1C);
pub const RAISED: Color32 = Color32::from_rgb(0x24, 0x24, 0x24);
pub const HAIRLINE: Color32 = Color32::from_rgb(0x2E, 0x2E, 0x2E);
pub const ACTIVE: Color32 = Color32::from_rgb(0x3A, 0x3A, 0x3A);
pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xE6, 0xE3);
pub const TEXT2: Color32 = Color32::from_rgb(0xA3, 0xA1, 0x9D);
pub const TEXT3: Color32 = Color32::from_rgb(0x85, 0x82, 0x7E);
pub const TRACK: Color32 = Color32::from_rgb(0x33, 0x33, 0x33);
pub const ERROR: Color32 = Color32::from_rgb(0xE5, 0x8A, 0x7A);
/// Search matches on the page.
pub const MATCH_DARK: Color32 = Color32::from_rgba_premultiplied(0x5C, 0x4A, 0x1F, 0xFF);
pub const MATCH_LIGHT: Color32 = Color32::from_rgba_premultiplied(0xF3, 0xE0, 0x9A, 0xFF);

pub fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        let mut v = Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = SURFACE;
        v.extreme_bg_color = RAISED;
        v.faint_bg_color = SURFACE;
        v.window_stroke = Stroke::new(1.0, HAIRLINE);
        v.window_corner_radius = CornerRadius::same(14);
        v.menu_corner_radius = CornerRadius::same(10);
        v.selection.bg_fill = ACTIVE;
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.hyperlink_color = TEXT;
        v.override_text_color = Some(TEXT);

        let r = CornerRadius::same(8);
        v.widgets.noninteractive.bg_fill = SURFACE;
        v.widgets.noninteractive.weak_bg_fill = SURFACE;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, HAIRLINE);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT2);
        v.widgets.noninteractive.corner_radius = r;

        v.widgets.inactive.bg_fill = RAISED;
        v.widgets.inactive.weak_bg_fill = RAISED;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, HAIRLINE);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.inactive.corner_radius = r;

        v.widgets.hovered.bg_fill = ACTIVE;
        v.widgets.hovered.weak_bg_fill = ACTIVE;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_gray(0x55));
        v.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        v.widgets.hovered.corner_radius = r;

        v.widgets.active.bg_fill = Color32::from_gray(0x48);
        v.widgets.active.weak_bg_fill = Color32::from_gray(0x48);
        v.widgets.active.bg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        v.widgets.active.corner_radius = r;

        v.widgets.open = v.widgets.active;
        style.visuals = v;

        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.slider_width = 220.0;
        style.interaction.tooltip_delay = 0.4;
        for (_, font) in style.text_styles.iter_mut() {
            font.size = font.size.max(13.0);
        }
        if let Some(body) = style.text_styles.get_mut(&egui::TextStyle::Body) {
            body.size = 14.0;
        }
        if let Some(b) = style.text_styles.get_mut(&egui::TextStyle::Button) {
            b.size = 14.0;
        }
        if let Some(s) = style.text_styles.get_mut(&egui::TextStyle::Small) {
            s.size = 12.0;
        }
        if let Some(h) = style.text_styles.get_mut(&egui::TextStyle::Heading) {
            h.size = 20.0;
            h.family = crate::fonts::ui_strong();
        }
    });
}

/// Finger-sized controls (Android's minimum touch target is 48 dp) or the
/// compact mouse sizes from [`apply`].
pub fn set_touch(ctx: &egui::Context, touch: bool) {
    ctx.all_styles_mut(|style| {
        let s = &mut style.spacing;
        if touch {
            s.item_spacing = egui::vec2(10.0, 10.0);
            s.button_padding = egui::vec2(14.0, 10.0);
            s.interact_size.y = 44.0;
            s.icon_width = 20.0;
            s.icon_width_inner = 10.0;
        } else {
            s.item_spacing = egui::vec2(8.0, 8.0);
            s.button_padding = egui::vec2(10.0, 5.0);
            s.interact_size.y = 30.0;
            let d = egui::style::Spacing::default();
            s.icon_width = d.icon_width;
            s.icon_width_inner = d.icon_width_inner;
        }
    });
}
