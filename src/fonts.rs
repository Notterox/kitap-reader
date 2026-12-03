//! System font discovery (fontdb) and installation into egui.
//!
//! The reading font is registered under four egui families (`book`, `book-bold`,
//! `book-italic`, `book-bold-italic`). Changing the font only swaps the data
//! behind those names, so layouts never refer to a missing family.

use std::collections::BTreeSet;
use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily};

pub const BOOK: &str = "book";
pub const BOOK_BOLD: &str = "book-bold";
pub const BOOK_ITALIC: &str = "book-italic";
pub const BOOK_BOLD_ITALIC: &str = "book-bold-italic";
pub const UI_STRONG: &str = "ui-strong";

pub fn family(bold: bool, italic: bool) -> FontFamily {
    FontFamily::Name(
        match (bold, italic) {
            (false, false) => BOOK,
            (true, false) => BOOK_BOLD,
            (false, true) => BOOK_ITALIC,
            (true, true) => BOOK_BOLD_ITALIC,
        }
        .into(),
    )
}

pub fn ui_strong() -> FontFamily {
    FontFamily::Name(UI_STRONG.into())
}

/// Reading fonts offered first in the picker when installed.
const PREFERRED: &[&str] = &[
    "Sitka", "Georgia", "Charter", "Cambria", "Constantia", "Palatino Linotype", "Book Antiqua",
    "Literata", "Bookerly", "Noto Serif", "Segoe UI", "Calibri", "Verdana",
];

/// Serif fonts to fall back on when the chosen one is missing: Windows,
/// Android, then common Linux ones.
const SERIF_FALLBACKS: &[&str] = &["Georgia", "Noto Serif", "DejaVu Serif", "Liberation Serif"];

pub struct FontManager {
    db: Option<fontdb::Database>,
    families: Vec<String>,
    applied: Option<String>,
    /// The installed reading font has a real italic face.
    pub has_italic: bool,
    pub has_bold: bool,
    /// The reading font is variable: bold is drawn with its weight axis.
    pub bold_axis: bool,
}

impl Default for FontManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FontManager {
    pub fn new() -> Self {
        Self { db: None, families: Vec::new(), applied: None, has_italic: false, has_bold: false, bold_axis: false }
    }

    fn db(&mut self) -> &fontdb::Database {
        self.db.get_or_insert_with(|| {
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            // fontdb doesn't know Android's font folder.
            #[cfg(target_os = "android")]
            db.load_fonts_dir("/system/fonts");
            db
        })
    }

    /// Installed font families, preferred reading fonts first.
    pub fn families(&mut self) -> &[String] {
        if self.families.is_empty() {
            let mut set = BTreeSet::new();
            for face in self.db().faces() {
                if let Some((name, _)) = face.families.first() {
                    if !name.starts_with('@') {
                        set.insert(name.clone());
                    }
                }
            }
            let mut list: Vec<String> = PREFERRED.iter().filter(|p| set.contains(**p)).map(|s| s.to_string()).collect();
            list.extend(set.into_iter().filter(|f| !PREFERRED.contains(&f.as_str())));
            self.families = list;
        }
        &self.families
    }

    #[cfg(test)]
    pub fn debug_faces(&mut self, needle: &str) -> Vec<String> {
        self.db()
            .faces()
            .filter(|f| f.families.iter().any(|(n, _)| n.contains(needle)))
            .map(|f| format!("{:?} {:?} {:?} {:?}", f.families, f.post_script_name, f.weight, f.style))
            .collect()
    }

    fn load(&mut self, family: &str, bold: bool, italic: bool) -> Option<(FontData, bool)> {
        let weight = if bold { fontdb::Weight::BOLD } else { fontdb::Weight::NORMAL };
        self.load_weight(family, weight, italic)
    }

    /// Loads the face of `family` closest to `weight`; the flag says whether the
    /// style and the bold / not-bold weight class matched.
    fn load_weight(&mut self, family: &str, weight: fontdb::Weight, italic: bool) -> Option<(FontData, bool)> {
        let db = self.db();
        let query = fontdb::Query {
            families: &[fontdb::Family::Name(family)],
            weight,
            stretch: fontdb::Stretch::Normal,
            style: if italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
        };
        let id = db.query(&query)?;
        let face = db.face(id)?;
        let exact = (face.style != fontdb::Style::Normal) == italic && (face.weight.0 >= 600) == (weight.0 >= 600);
        let (data, index) = db.with_face_data(id, |data, index| (data.to_vec(), index))?;
        Some((FontData::from_blob(Arc::new(data), index), exact))
    }

    /// Installs the UI font and the reading font `family` into the egui context.
    /// Cheap to call every frame: it only does work when the family changes.
    pub fn install(&mut self, ctx: &egui::Context, family: &str) {
        if self.applied.as_deref() == Some(family) {
            return;
        }
        self.applied = Some(family.to_owned());

        let mut defs = FontDefinitions::default();
        let default_prop = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();

        // UI: Segoe UI when available (Windows), egui's default font otherwise.
        let mut ui_list = default_prop.clone();
        if let Some((data, _)) = self.load("Segoe UI", false, false) {
            defs.font_data.insert("ui-regular".into(), Arc::new(data));
            ui_list.insert(0, "ui-regular".into());
        }
        defs.families.insert(FontFamily::Proportional, ui_list.clone());
        let mut strong_list = ui_list.clone();
        // Semibold (600) is "Segoe UI" at weight 600, not a family of its own.
        if let Some((data, _)) = self.load_weight("Segoe UI", fontdb::Weight::SEMIBOLD, false) {
            defs.font_data.insert("ui-strong".into(), Arc::new(data));
            strong_list.insert(0, "ui-strong".into());
        }
        defs.families.insert(ui_strong(), strong_list);

        // Reading font in four styles; missing styles fall back to the closest one.
        let mut family = family.to_owned();
        let mut regular = if family.is_empty() { None } else { self.load(&family, false, false) };
        if regular.is_none() && !family.is_empty() {
            for fallback in SERIF_FALLBACKS {
                regular = self.load(fallback, false, false);
                if regular.is_some() {
                    log::warn!("font “{family}” not found, using {fallback}");
                    family = (*fallback).into();
                    break;
                }
            }
        }
        let mut base = ui_list.clone();
        self.bold_axis = false;
        if let Some((data, _)) = regular {
            self.bold_axis = data.variation_axes().iter().any(|a| a.tag.to_be_bytes() == *b"wght");
            defs.font_data.insert("book-regular".into(), Arc::new(data));
            base.insert(0, "book-regular".into());
        }
        defs.families.insert(FontFamily::Name(BOOK.into()), base.clone());
        self.has_bold = false;
        self.has_italic = false;
        let mut italic_list = base.clone();
        for (name, bold, italic) in [(BOOK_BOLD, true, false), (BOOK_ITALIC, false, true), (BOOK_BOLD_ITALIC, true, true)] {
            let mut list = if bold && italic { italic_list.clone() } else { base.clone() };
            if !family.is_empty() {
                if let Some((data, exact)) = self.load(&family, bold, italic) {
                    let face = self.db().query(&fontdb::Query {
                        families: &[fontdb::Family::Name(&family)],
                        weight: if bold { fontdb::Weight::BOLD } else { fontdb::Weight::NORMAL },
                        stretch: fontdb::Stretch::Normal,
                        style: if italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
                    });
                    let face_italic = face.and_then(|id| self.db().face(id)).is_some_and(|f| f.style != fontdb::Style::Normal);
                    // Bold-italic: an italic face is better than an upright one.
                    let usable = exact || (italic && face_italic);
                    if usable {
                        let key = format!("{name}-data");
                        defs.font_data.insert(key.clone(), Arc::new(data));
                        list.insert(0, key.clone());
                        match (bold, italic) {
                            (true, false) => self.has_bold = exact,
                            (false, true) => {
                                self.has_italic = true;
                                italic_list = list.clone();
                            }
                            _ => {}
                        }
                    }
                }
            }
            defs.families.insert(FontFamily::Name(name.into()), list);
        }
        ctx.set_fonts(defs);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore]
    fn list_sitka() {
        let mut m = super::FontManager::new();
        for f in m.debug_faces("Segoe UI") { println!("{f}"); }
        println!("{:?}", &m.families()[..12]);
    }
}
