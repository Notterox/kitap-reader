//! Remembers the window's size, position and maximized state between sessions
//! (`window.json` in the config folder).

use serde::{Deserialize, Serialize};

use crate::config::{config_dir, write_atomic};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    /// Outer top-left corner, in points.
    pub x: f32,
    pub y: f32,
    /// Inner size, in points.
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    /// Pixels per point when saved, to check the position against the monitors.
    #[serde(default = "one")]
    pub scale: f32,
}

fn one() -> f32 {
    1.0
}

impl WindowState {
    fn path() -> Option<std::path::PathBuf> {
        Some(config_dir()?.join("window.json"))
    }

    pub fn load() -> Option<Self> {
        let text = std::fs::read_to_string(Self::path()?).ok()?;
        // Tolerate a BOM from editors that add one.
        let s: Self = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        let finite = [s.x, s.y, s.width, s.height, s.scale].iter().all(|v| v.is_finite());
        (finite && s.width >= 200.0 && s.height >= 150.0 && s.scale > 0.0).then_some(s)
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Ok(text) = serde_json::to_string_pretty(self) {
            if let Err(e) = write_atomic(&path, text.as_bytes()) {
                log::warn!("cannot save window state: {e}");
            }
        }
    }

    /// Applies the saved state to the builder. The position is used only when
    /// the title bar would land on a connected monitor.
    pub fn apply(&self, mut vb: egui::ViewportBuilder) -> egui::ViewportBuilder {
        vb = vb.with_inner_size([self.width, self.height]).with_maximized(self.maximized);
        if title_bar_visible(self) {
            vb = vb.with_position([self.x, self.y]);
        }
        vb
    }

    /// Reads the current normal (not maximized or minimized) geometry from egui.
    /// Returns `None` while the window is minimized or fullscreen, or before
    /// the size is known; `prev` keeps the normal geometry while maximized.
    pub fn capture(ctx: &egui::Context, prev: Option<Self>) -> Option<Self> {
        // egui reports rects in zoomed points, but the window is created
        // before the UI zoom is applied, so store unzoomed (logical) units.
        let zoom = ctx.zoom_factor();
        ctx.input(|i| {
            let vp = i.viewport();
            if vp.minimized == Some(true) || vp.fullscreen == Some(true) {
                return None;
            }
            let maximized = vp.maximized == Some(true);
            let scale = vp.native_pixels_per_point.unwrap_or(1.0);
            if maximized {
                // Keep the size/position to restore to when un-maximizing.
                return prev.map(|p| Self { maximized: true, ..p });
            }
            let inner = vp.inner_rect?;
            let outer = vp.outer_rect.unwrap_or(inner);
            let (x, y) = (outer.min.x * zoom, outer.min.y * zoom);
            // Windows parks minimized windows at -32000; ignore such frames.
            if x * scale < -10000.0 || y * scale < -10000.0 || inner.width() < 1.0 {
                return None;
            }
            Some(Self { x, y, width: inner.width() * zoom, height: inner.height() * zoom, maximized: false, scale })
        })
    }
}

/// Whether a strip of the title bar (in physical pixels) intersects a monitor.
#[cfg(windows)]
fn title_bar_visible(s: &WindowState) -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
    let px = |v: f32| (v * s.scale).round() as i32;
    // The middle of the top 30 points, so a window hanging off an edge by
    // a few pixels still counts but one stranded on a removed monitor does not.
    let rect = RECT {
        left: px(s.x + s.width * 0.25),
        top: px(s.y),
        right: px(s.x + s.width * 0.75),
        bottom: px(s.y + 30.0),
    };
    let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) };
    !monitor.is_null()
}

#[cfg(not(windows))]
fn title_bar_visible(_: &WindowState) -> bool {
    true
}
