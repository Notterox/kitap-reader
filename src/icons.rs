//! Small stroke icons painted directly (24-unit grid, like the design comps).

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Back,
    Contents,
    Search,
    Plus,
    Minus,
    Settings,
    /// Half-filled page: white / dark page toggle.
    Page,
    Close,
    FitWidth,
    FitPage,
    /// Open book: paged layout.
    Pages,
    /// Long sheet with an arrow: scroll layout.
    Scroll,
    /// Chevrons: previous / next search match.
    Up,
    Down,
}

pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height()) / 24.0;
    let o = rect.center() - vec2(12.0 * s, 12.0 * s);
    let at = |x: f32, y: f32| -> Pos2 { o + vec2(x * s, y * s) };
    let stroke = Stroke::new((1.6 * s).max(1.2), color);
    let line = |pts: &[(f32, f32)]| {
        p.add(Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), stroke));
    };
    match icon {
        Icon::Back => {
            line(&[(19.0, 12.0), (5.0, 12.0)]);
            line(&[(11.0, 18.0), (5.0, 12.0), (11.0, 6.0)]);
        }
        Icon::Up => line(&[(6.0, 15.0), (12.0, 9.0), (18.0, 15.0)]),
        Icon::Down => line(&[(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)]),
        Icon::Contents => {
            for y in [6.0, 12.0, 18.0] {
                line(&[(9.0, y), (20.0, y)]);
                p.circle_filled(at(4.5, y), 1.1 * s, color);
            }
        }
        Icon::Search => {
            p.circle_stroke(at(11.0, 11.0), 7.0 * s, stroke);
            line(&[(20.0, 20.0), (16.2, 16.2)]);
        }
        Icon::Plus => {
            line(&[(12.0, 5.0), (12.0, 19.0)]);
            line(&[(5.0, 12.0), (19.0, 12.0)]);
        }
        Icon::Minus => line(&[(5.0, 12.0), (19.0, 12.0)]),
        Icon::Settings => {
            line(&[(4.0, 6.0), (14.0, 6.0)]);
            line(&[(18.0, 6.0), (20.0, 6.0)]);
            line(&[(4.0, 12.0), (8.0, 12.0)]);
            line(&[(12.0, 12.0), (20.0, 12.0)]);
            line(&[(4.0, 18.0), (16.0, 18.0)]);
            p.circle_stroke(at(16.0, 6.0), 2.0 * s, stroke);
            p.circle_stroke(at(10.0, 12.0), 2.0 * s, stroke);
            p.circle_stroke(at(18.0, 18.0), 2.0 * s, stroke);
        }
        Icon::Page => {
            let r = Rect::from_min_max(at(5.0, 3.0), at(19.0, 21.0));
            p.rect_stroke(r, 2.0 * s, stroke, StrokeKind::Middle);
            p.rect_filled(Rect::from_min_max(at(5.0, 3.0), at(12.0, 21.0)), 2.0 * s, color);
        }
        Icon::Close => {
            line(&[(6.0, 6.0), (18.0, 18.0)]);
            line(&[(18.0, 6.0), (6.0, 18.0)]);
        }
        Icon::FitWidth => {
            line(&[(4.0, 12.0), (20.0, 12.0)]);
            line(&[(7.0, 9.0), (4.0, 12.0), (7.0, 15.0)]);
            line(&[(17.0, 9.0), (20.0, 12.0), (17.0, 15.0)]);
        }
        Icon::Pages => {
            line(&[(12.0, 6.0), (12.0, 20.0)]);
            line(&[(12.0, 6.0), (8.0, 4.5), (3.0, 4.5), (3.0, 18.5), (8.0, 18.5), (12.0, 20.0)]);
            line(&[(12.0, 6.0), (16.0, 4.5), (21.0, 4.5), (21.0, 18.5), (16.0, 18.5), (12.0, 20.0)]);
        }
        Icon::Scroll => {
            let r = Rect::from_min_max(at(6.0, 2.5), at(18.0, 21.5));
            p.rect_stroke(r, 1.5 * s, stroke, StrokeKind::Middle);
            line(&[(12.0, 7.0), (12.0, 16.0)]);
            line(&[(9.0, 13.0), (12.0, 16.0), (15.0, 13.0)]);
        }
        Icon::FitPage => {
            let r = Rect::from_min_max(at(6.0, 3.0), at(18.0, 21.0));
            p.rect_stroke(r, 1.5 * s, stroke, StrokeKind::Middle);
            line(&[(9.0, 9.0), (15.0, 9.0)]);
            line(&[(9.0, 13.0), (15.0, 13.0)]);
        }
    }
    let _ = pos2;
}

/// A round, quiet icon button. Returns the click response.
pub fn button(ui: &mut egui::Ui, icon: Icon, tooltip: &str, active: bool) -> egui::Response {
    // 44 pt for fingers, 34 for the mouse; the glyph stays 18 pt.
    let side = if crate::input::touch_mode(ui.ctx()) {
        44.0
    } else {
        34.0
    };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click());
    let resp = resp.on_hover_text(tooltip);
    let bg = if active {
        crate::theme::ACTIVE
    } else if resp.hovered() {
        crate::theme::HAIRLINE
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, side / 2.0, bg);
    let color = if active || resp.hovered() { Color32::WHITE } else { crate::theme::TEXT2 };
    paint(ui.painter(), rect.shrink((side - 18.0) / 2.0), icon, color);
    resp
}
