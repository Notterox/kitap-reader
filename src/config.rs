//! User settings, stored as TOML in the user's config directory.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::filters::PdfFilter;

/// `%APPDATA%\BookReader\config` on Windows. `BOOK_READER_CONFIG_DIR` overrides it
/// (handy for testing without touching the real library).
pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("BOOK_READER_CONFIG_DIR") {
        return Some(PathBuf::from(dir));
    }
    directories::ProjectDirs::from("", "", "BookReader").map(|d| d.config_dir().to_path_buf())
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum ZoomMode {
    FitWidth,
    FitPage,
    /// 1.0 = 100 % (1 PDF point = 96/72 screen points).
    Custom(f32),
}

/// Continuous scrolling or screen-sized pages.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ViewLayout {
    Scroll,
    #[default]
    Pages,
}

impl ViewLayout {
    pub fn label(self) -> &'static str {
        match self {
            ViewLayout::Scroll => "Scroll",
            ViewLayout::Pages => "Pages",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            ViewLayout::Scroll => ViewLayout::Pages,
            ViewLayout::Pages => ViewLayout::Scroll,
        }
    }
}

/// Animation when a page is turned in paged mode.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PageTurn {
    /// The page folds over like a paper page.
    #[default]
    Curl,
    /// The spread slides sideways.
    Slide,
    /// No animation.
    Instant,
}

impl PageTurn {
    pub const ALL: [PageTurn; 3] = [PageTurn::Curl, PageTurn::Slide, PageTurn::Instant];

    pub fn label(self) -> &'static str {
        match self {
            PageTurn::Curl => "Curl",
            PageTurn::Slide => "Slide",
            PageTurn::Instant => "None",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Dark page (night) or white page. The app chrome is always dark.
    pub dark_page: bool,
    pub text: TextSettings,
    pub pdf: PdfSettings,
    pub app: AppSettings,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct TextSettings {
    /// Font family name of an installed font ("" = built-in).
    pub font: String,
    /// Points.
    pub size: f32,
    /// Line height as a multiple of the font size.
    pub line_spacing: f32,
    /// Maximum column width in characters (approximate).
    pub width_chars: f32,
    pub justify: bool,
    /// First-line indent in em.
    pub indent: f32,
    /// Space between paragraphs in em.
    pub paragraph_spacing: f32,
    pub white_bg: [u8; 3],
    pub white_fg: [u8; 3],
    pub dark_bg: [u8; 3],
    pub dark_fg: [u8; 3],
    /// Click left / right edge of the page to turn pages.
    pub click_to_turn: bool,
    /// Reading speed for "time left" estimates.
    pub words_per_minute: f32,
    pub layout: ViewLayout,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct PdfSettings {
    pub white_filter: PdfFilter,
    pub dark_filter: PdfFilter,
    pub zoom: ZoomMode,
    pub page_gap: f32,
    pub layout: ViewLayout,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    pub ui_scale: f32,
    /// Add books opened from Explorer (file association) to the library.
    pub add_opened_files: bool,
    /// Keep the status line visible while reading (otherwise it shows when the
    /// mouse is near the bottom edge).
    pub status_always: bool,
    /// Seconds the overlay controls stay visible after the mouse stops.
    pub controls_timeout: f32,
    /// Pixels moved by j / k.
    pub scroll_step: f32,
    /// Animate keyboard scrolling.
    pub smooth_scroll: bool,
    /// Draw our own dark title bar instead of the Windows one.
    pub custom_title_bar: bool,
    /// In paged mode, show two pages side by side when the window is wide enough.
    pub two_pages: bool,
    /// Page turn animation in paged mode.
    pub page_turn: PageTurn,
}

impl Default for Settings {
    fn default() -> Self {
        Self { dark_page: true, text: TextSettings::default(), pdf: PdfSettings::default(), app: AppSettings::default() }
    }
}

impl Default for TextSettings {
    fn default() -> Self {
        Self {
            font: "Sitka".into(),
            size: 19.0,
            line_spacing: 1.6,
            width_chars: 66.0,
            justify: true,
            indent: 1.5,
            paragraph_spacing: 0.35,
            white_bg: [0xF5, 0xF5, 0xF3],
            white_fg: [0x1D, 0x1D, 0x1D],
            dark_bg: [0x18, 0x18, 0x18],
            dark_fg: [0xCF, 0xCB, 0xC4],
            click_to_turn: true,
            words_per_minute: 250.0,
            layout: ViewLayout::Pages,
        }
    }
}

impl Default for PdfSettings {
    fn default() -> Self {
        Self { white_filter: PdfFilter::day(), dark_filter: PdfFilter::night(), zoom: ZoomMode::FitWidth, page_gap: 12.0, layout: ViewLayout::Scroll }
    }
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            ui_scale: 1.0,
            add_opened_files: false,
            status_always: false,
            controls_timeout: 2.5,
            scroll_step: 60.0,
            smooth_scroll: true,
            custom_title_bar: true,
            two_pages: true,
            page_turn: PageTurn::Curl,
        }
    }
}

impl Settings {
    fn path() -> Option<PathBuf> {
        config_dir().map(|d| d.join("settings.toml"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else { return Self::default() };
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                log::warn!("ignoring invalid settings file {}: {e}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        match toml::to_string_pretty(self) {
            Ok(text) => {
                if let Err(e) = write_atomic(&path, text.as_bytes()) {
                    log::warn!("cannot save settings: {e}");
                }
            }
            Err(e) => log::warn!("cannot serialize settings: {e}"),
        }
    }

    pub fn pdf_filter(&self) -> PdfFilter {
        if self.dark_page { self.pdf.dark_filter } else { self.pdf.white_filter }
    }

    pub fn page_colors(&self) -> ([u8; 3], [u8; 3]) {
        if self.dark_page {
            (self.text.dark_bg, self.text.dark_fg)
        } else {
            (self.text.white_bg, self.text.white_fg)
        }
    }
}

pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_through_toml() {
        let s = Settings::default();
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(s, back);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let s: Settings = toml::from_str("dark_page = false\n[text]\nsize = 22.0\n").unwrap();
        assert!(!s.dark_page);
        assert_eq!(s.text.size, 22.0);
        assert_eq!(s.text.line_spacing, TextSettings::default().line_spacing);
    }
}
