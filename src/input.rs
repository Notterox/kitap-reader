//! Small helpers that turn raw mouse-wheel input into reader actions.

/// Turns wheel movement into page turns: one mouse-wheel notch turns one page.
/// A short cooldown stops a touchpad swipe (many tiny events) from flipping
/// through several pages at once.
#[derive(Default)]
pub struct WheelPager {
    acc: f32,
    last_turn: f64,
}

impl WheelPager {
    /// Wheel distance (points) that turns a page. A notch is ~50 points.
    const THRESHOLD: f32 = 12.0;
    const COOLDOWN: f64 = 0.22;

    /// `delta`: raw wheel movement this frame (positive = towards the end).
    /// Returns the pages to turn (-1, 0 or 1).
    pub fn feed(&mut self, delta: f32, now: f64) -> i32 {
        if delta == 0.0 {
            return 0;
        }
        if self.acc != 0.0 && self.acc.signum() != delta.signum() {
            self.acc = 0.0;
        }
        self.acc += delta;
        if self.acc.abs() < Self::THRESHOLD {
            return 0;
        }
        let dir = self.acc.signum() as i32;
        self.acc = 0.0;
        if now - self.last_turn < Self::COOLDOWN {
            return 0;
        }
        self.last_turn = now;
        dir
    }
}

/// This frame's mouse-wheel movement in points, unsmoothed (Ctrl+wheel is zoom
/// and excluded). Positive values move the content down, i.e. towards the start.
pub fn raw_wheel(i: &egui::InputState) -> f32 {
    i.events
        .iter()
        .filter_map(|e| match e {
            egui::Event::MouseWheel { unit, delta, modifiers, .. } if !modifiers.ctrl && !modifiers.command => {
                let k = match unit {
                    egui::MouseWheelUnit::Point => 1.0,
                    egui::MouseWheelUnit::Line => 50.0,
                    egui::MouseWheelUnit::Page => 500.0,
                };
                Some((delta.y + delta.x) * k)
            }
            _ => None,
        })
        .sum()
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
        assert_eq!(w.feed(50.0, 1.0), 1);
        // The rest of a fast spin within the cooldown is swallowed.
        assert_eq!(w.feed(50.0, 1.05), 0);
        assert_eq!(w.feed(50.0, 1.4), 1);
        assert_eq!(w.feed(-50.0, 2.0), -1);
        // Tiny touchpad movement does nothing until it adds up.
        assert_eq!(w.feed(4.0, 3.0), 0);
        assert_eq!(w.feed(4.0, 3.01), 0);
        assert_eq!(w.feed(5.0, 3.02), 1);
    }

    #[test]
    fn font_zoom_steps_once_per_notch() {
        let mut z = FontZoom::default();
        // One notch spread over several frames (total ×1.28).
        let steps: f32 = [1.06f32, 1.06, 1.06, 1.06, 1.04].iter().map(|f| z.feed(*f)).sum();
        assert_eq!(steps, 1.0);
    }
}
