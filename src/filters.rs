//! Color filters applied to rendered PDF pages (night mode, sepia, ...).

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    /// Original page colors.
    Off,
    /// Map page luminance onto an ink/paper color pair (zathura's recolor).
    Recolor,
    /// Invert lightness but keep hue, so images keep recognisable colors.
    KeepColors,
    /// Plain RGB inversion.
    Invert,
    Sepia,
    Grayscale,
}

impl FilterMode {
    pub const ALL: [FilterMode; 6] = [
        FilterMode::Recolor,
        FilterMode::KeepColors,
        FilterMode::Invert,
        FilterMode::Sepia,
        FilterMode::Grayscale,
        FilterMode::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FilterMode::Off => "Original",
            FilterMode::Recolor => "Recolor",
            FilterMode::KeepColors => "Keep image colours",
            FilterMode::Invert => "Invert",
            FilterMode::Sepia => "Sepia",
            FilterMode::Grayscale => "Grayscale",
        }
    }

    pub fn command_name(self) -> &'static str {
        match self {
            FilterMode::Off => "off",
            FilterMode::Recolor => "recolor",
            FilterMode::KeepColors => "keep-colors",
            FilterMode::Invert => "invert",
            FilterMode::Sepia => "sepia",
            FilterMode::Grayscale => "grayscale",
        }
    }

    pub fn from_command(s: &str) -> Option<FilterMode> {
        FilterMode::ALL.into_iter().find(|m| m.command_name() == s)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct PdfFilter {
    pub mode: FilterMode,
    /// Text color for [`FilterMode::Recolor`].
    pub ink: [u8; 3],
    /// Background color for [`FilterMode::Recolor`] and the inverting modes.
    pub paper: [u8; 3],
    /// -0.5 ..= 0.5
    pub brightness: f32,
    /// 0.5 ..= 2.0
    pub contrast: f32,
}

impl Default for PdfFilter {
    fn default() -> Self {
        Self::night()
    }
}

impl PdfFilter {
    pub fn night() -> Self {
        Self { mode: FilterMode::Recolor, ink: [0xCF, 0xCB, 0xC4], paper: [0x18, 0x18, 0x18], brightness: 0.0, contrast: 1.0 }
    }

    pub fn day() -> Self {
        Self { mode: FilterMode::Off, ink: [0x1D, 0x1D, 0x1D], paper: [0xF5, 0xF5, 0xF3], brightness: 0.0, contrast: 1.0 }
    }

    pub fn is_identity(&self) -> bool {
        self.mode == FilterMode::Off && self.brightness == 0.0 && self.contrast == 1.0
    }

    /// Background color a page has after filtering (used for the page placeholder).
    pub fn page_color(&self) -> [u8; 3] {
        let mut px = [255u8, 255, 255, 255];
        self.apply(&mut px);
        [px[0], px[1], px[2]]
    }

    /// Applies the filter in place to RGBA8 pixels.
    pub fn apply(&self, rgba: &mut [u8]) {
        if self.is_identity() {
            return;
        }
        let ink = self.ink.map(|c| c as f32 / 255.0);
        let paper = self.paper.map(|c| c as f32 / 255.0);
        let paper_l = luminance(paper[0], paper[1], paper[2]);
        let adjust = self.brightness != 0.0 || self.contrast != 1.0;
        for px in rgba.chunks_exact_mut(4) {
            let (r, g, b) = (px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0);
            let (mut r, mut g, mut b) = match self.mode {
                FilterMode::Off => (r, g, b),
                FilterMode::Recolor => {
                    let l = luminance(r, g, b);
                    (lerp(ink[0], paper[0], l), lerp(ink[1], paper[1], l), lerp(ink[2], paper[2], l))
                }
                FilterMode::KeepColors => {
                    let (h, s, l) = rgb_to_hsl(r, g, b);
                    let (r, g, b) = hsl_to_rgb(h, s, 1.0 - l);
                    // Lift black up to the paper tone so the page matches the window.
                    (lift(r, paper_l), lift(g, paper_l), lift(b, paper_l))
                }
                FilterMode::Invert => (lift(1.0 - r, paper_l), lift(1.0 - g, paper_l), lift(1.0 - b, paper_l)),
                FilterMode::Sepia => (
                    (0.393 * r + 0.769 * g + 0.189 * b).min(1.0),
                    (0.349 * r + 0.686 * g + 0.168 * b).min(1.0),
                    (0.272 * r + 0.534 * g + 0.131 * b).min(1.0),
                ),
                FilterMode::Grayscale => {
                    let l = luminance(r, g, b);
                    (l, l, l)
                }
            };
            if adjust {
                r = (r - 0.5) * self.contrast + 0.5 + self.brightness;
                g = (g - 0.5) * self.contrast + 0.5 + self.brightness;
                b = (b - 0.5) * self.contrast + 0.5 + self.brightness;
            }
            px[0] = to_u8(r);
            px[1] = to_u8(g);
            px[2] = to_u8(b);
        }
    }
}

fn luminance(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lift(c: f32, floor: f32) -> f32 {
    floor + c * (1.0 - floor)
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s == 0.0 {
        return (l, l, l);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recolor_maps_white_to_paper_and_black_to_ink() {
        let f = PdfFilter::night();
        let mut px = [255, 255, 255, 255, 0, 0, 0, 255];
        f.apply(&mut px);
        assert_eq!(&px[0..3], &f.paper);
        assert_eq!(&px[4..7], &f.ink);
    }

    #[test]
    fn hsl_roundtrip() {
        let (h, s, l) = rgb_to_hsl(0.2, 0.4, 0.8);
        let (r, g, b) = hsl_to_rgb(h, s, l);
        assert!((r - 0.2).abs() < 1e-4 && (g - 0.4).abs() < 1e-4 && (b - 0.8).abs() < 1e-4);
    }
}
