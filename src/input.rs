//! Small helpers that turn raw mouse-wheel input into reader actions.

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
