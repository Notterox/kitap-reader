//! Small helpers that turn raw mouse-wheel and touch input into reader actions.

/// Turns wheel movement into page turns.
///
/// A mouse wheel's notch arrives as one whole line of scrolling and turns one
/// page, however quickly notches follow each other (fast turns stack up as
/// leaves in flight). Touchpads and free-spinning wheels send fractions of a
/// line; those add up to a turn, with a cooldown so one swipe and its momentum
/// turn a single page.
#[derive(Default)]
pub struct WheelPager {
    acc: f32,
    last_turn: f64,
}

impl WheelPager {
    /// Fractional scrolling (in lines) that turns a page.
    const THRESHOLD: f32 = 0.5;
    const COOLDOWN: f64 = 0.3;

    /// `lines`: this frame's wheel events in lines (positive = towards the
    /// end), from [`wheel_lines`]. Returns the pages to turn.
    pub fn feed(&mut self, lines: &[f32], now: f64) -> i32 {
        let mut turns = 0;
        for &d in lines {
            if d == 0.0 {
                continue;
            }
            if d.abs() >= 0.99 {
                // Whole notches: one page each.
                self.acc = 0.0;
                self.last_turn = now;
                turns += d.round() as i32;
                continue;
            }
            if self.acc != 0.0 && self.acc.signum() != d.signum() {
                self.acc = 0.0;
            }
            self.acc += d;
            if self.acc.abs() >= Self::THRESHOLD {
                let dir = self.acc.signum() as i32;
                self.acc = 0.0;
                if now - self.last_turn >= Self::COOLDOWN {
                    self.last_turn = now;
                    turns += dir;
                }
            }
        }
        turns
    }

    /// Forgets fractional movement (it went into scrolling instead).
    pub fn reset(&mut self) {
        self.acc = 0.0;
    }
}

/// This frame's mouse-wheel events in lines, unsmoothed, positive towards
/// the end of the document (Ctrl+wheel is zoom and left out). A notch of an
/// ordinary wheel is one line.
pub fn wheel_lines(i: &egui::InputState) -> Vec<f32> {
    i.events
        .iter()
        .filter_map(|e| match e {
            egui::Event::MouseWheel { unit, delta, modifiers, .. } if !modifiers.ctrl && !modifiers.command => {
                let k = match unit {
                    egui::MouseWheelUnit::Point => 1.0 / 50.0,
                    egui::MouseWheelUnit::Line => 1.0,
                    egui::MouseWheelUnit::Page => 10.0,
                };
                Some(-(delta.y + delta.x) * k)
            }
            _ => None,
        })
        .collect()
}

/// Ctrl+wheel text size: about one point per wheel notch, however finely the
/// zoom gesture is split across frames.
#[derive(Default)]
pub struct FontZoom {
    acc: f32,
}

impl FontZoom {
    /// `zoom`: egui's zoom factor for this frame. Returns +1, -1 or 0 points.
    pub fn feed(&mut self, zoom: f32) -> f32 {
        if zoom == 1.0 || zoom <= 0.0 {
            return 0.0;
        }
        self.acc += zoom.ln();
        if self.acc.abs() >= 0.22 {
            let step = self.acc.signum();
            self.acc = 0.0;
            step
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_notch_turns_one_page() {
        let mut w = WheelPager::default();
        assert_eq!(w.feed(&[1.0], 1.0), 1);
        // Quick notches each turn a page; a fast spin can send two at once.
        assert_eq!(w.feed(&[1.0], 1.05), 1);
        assert_eq!(w.feed(&[2.0], 1.1), 2);
        assert_eq!(w.feed(&[-1.0, -1.0], 2.0), -2);
        // Touchpad: fractions add up to one turn, then the momentum is ignored.
        assert_eq!(w.feed(&[0.2, 0.2], 3.0), 0);
        assert_eq!(w.feed(&[0.2], 3.01), 1);
        assert_eq!(w.feed(&[0.3, 0.3], 3.1), 0);
        assert_eq!(w.feed(&[0.3, 0.3], 3.5), 1);
        assert_eq!(w.feed(&[], 4.0), 0);
    }

    #[test]
    fn font_zoom_steps_once_per_notch() {
        let mut z = FontZoom::default();
        // One notch spread over several frames (total ×1.28).
        let steps: f32 = [1.06f32, 1.06, 1.06, 1.06, 1.04].iter().map(|f| z.feed(*f)).sum();
        assert_eq!(steps, 1.0);
    }
}

/// Whether the reader is being used by touch: set by a touch, cleared by
/// the mouse moving. With touch, a drag scrolls or turns the page (instead
/// of selecting), a long press selects, and a tap acts at once.
/// Call once per frame, before the views.
pub fn update_touch_mode(ctx: &egui::Context) -> bool {
    let (touched, mouse_moved) = ctx.input(|i| {
        let touched = i
            .raw
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::Touch { .. }));
        let moved = i
            .raw
            .events
            .iter()
            .any(|e| matches!(e, egui::Event::PointerMoved(_)));
        (touched, moved)
    });
    let mut on = touch_mode(ctx);
    if touched {
        on = true;
    } else if mouse_moved {
        on = false;
    }
    ctx.data_mut(|d| d.insert_temp(touch_id(), on));
    on
}

/// See [`update_touch_mode`]. Android starts in touch mode.
pub fn touch_mode(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(touch_id()))
        .unwrap_or(cfg!(target_os = "android"))
}

fn touch_id() -> egui::Id {
    egui::Id::unique("kitap-touch-mode")
}

/// A swipe is a drag mostly sideways and at least this long (points).
pub const SWIPE_MIN: f32 = 40.0;

/// Kinetic scrolling: a flicked finger keeps the content moving, slowing down.
#[derive(Default)]
pub struct Fling {
    v: egui::Vec2,
}

impl Fling {
    /// Starts gliding at `velocity` (points per second, in the direction the
    /// content moves).
    pub fn start(&mut self, velocity: egui::Vec2) {
        self.v = if velocity.length() > 150.0 {
            velocity
        } else {
            egui::Vec2::ZERO
        };
    }

    pub fn stop(&mut self) {
        self.v = egui::Vec2::ZERO;
    }

    /// How far the content moves this frame; asks for the next frame while moving.
    pub fn step(&mut self, ctx: &egui::Context) -> egui::Vec2 {
        if self.v == egui::Vec2::ZERO {
            return egui::Vec2::ZERO;
        }
        let dt = ctx.input(|i| i.stable_dt).clamp(0.001, 0.05);
        let d = self.v * dt;
        self.v *= (-dt * 3.0).exp();
        if self.v.length() < 30.0 {
            self.v = egui::Vec2::ZERO;
        } else {
            ctx.request_repaint();
        }
        d
    }
}

/// egui recognises a long press on the first frame after the finger has
/// been held still long enough, but a still finger brings no frames: ask
/// for that one.
pub fn wake_for_long_press(ui: &egui::Ui, resp: &egui::Response) {
    if !resp.is_pointer_button_down_on() || resp.dragged() {
        return;
    }
    let (start, now) = ui.input(|i| (i.pointer.press_start_time(), i.time));
    let hold = ui.ctx().options(|o| o.input_options.max_click_duration);
    if let Some(start) = start {
        let left = start + hold + 0.02 - now;
        if left > 0.0 {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
    }
}

/// The word a long press selected. Once the finger moves off it, the
/// selection runs from the word to the finger, the word always included.
#[derive(Clone, Copy)]
pub struct TouchWord<P> {
    start: P,
    end: P,
    at: egui::Pos2,
    moved: bool,
}

impl<P: Copy + Ord> TouchWord<P> {
    pub fn new(a: P, b: P, at: egui::Pos2) -> Self {
        Self {
            start: a.min(b),
            end: a.max(b),
            at,
            moved: false,
        }
    }

    /// Whether the finger has left the spot where it pressed (it then stays "moved").
    pub fn moved(&mut self, pos: egui::Pos2) -> bool {
        self.moved |= (pos - self.at).length() > 10.0;
        self.moved
    }

    /// The selection (anchor, cursor) with the finger at `p`.
    pub fn extend(&self, p: P) -> (P, P) {
        if p < self.start {
            (self.end, p)
        } else {
            (self.start, p.max(self.end))
        }
    }
}
