//! Remembers opened books: reading position, progress and marks.
//!
//! Every opened file gets a record so its place is remembered. Only books opened
//! from inside the app (or, if the user enables it, from Explorer) are shown in
//! the library shelf (`in_library`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::{config_dir, write_atomic};

/// A place in a book: page (PDF) or block (text) index plus the fraction scrolled into it.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Position {
    pub index: usize,
    pub frac: f32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct BookRecord {
    pub path: PathBuf,
    pub title: String,
    pub author: Option<String>,
    pub format: String,
    pub position: Position,
    /// 0.0 ..= 1.0
    pub progress: f32,
    /// Human readable location, e.g. "Chapter 3" or "p. 214 of 635".
    pub location: String,
    pub last_opened: u64,
    pub in_library: bool,
    pub marks: BTreeMap<char, Position>,
}

impl Default for BookRecord {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            title: String::new(),
            author: None,
            format: String::new(),
            position: Position::default(),
            progress: 0.0,
            location: String::new(),
            last_opened: 0,
            in_library: false,
            marks: BTreeMap::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Library {
    pub books: Vec<BookRecord>,
    /// The book on screen when the app last ran (none if it was on the
    /// library). Android reopens it: the system ends apps in the background.
    pub reading: Option<PathBuf>,
    #[serde(skip)]
    dirty: bool,
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

pub fn normalize(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

impl Library {
    fn path() -> Option<PathBuf> {
        config_dir().map(|d| d.join("library.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::path() else { return Self::default() };
        std::fs::read(&path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    pub fn set_reading(&mut self, book: Option<&Path>) {
        if self.reading.as_deref() != book {
            self.reading = book.map(Path::to_path_buf);
            self.dirty = true;
        }
    }

    /// Whether there are changes not yet written to disk.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn save(&mut self) {
        if !self.dirty {
            return;
        }
        let Some(path) = Self::path() else { return };
        match serde_json::to_vec_pretty(self) {
            Ok(data) => match write_atomic(&path, &data) {
                Ok(()) => self.dirty = false,
                Err(e) => log::warn!("cannot save library: {e}"),
            },
            Err(e) => log::warn!("cannot serialize library: {e}"),
        }
    }

    pub fn get(&self, path: &Path) -> Option<&BookRecord> {
        self.books.iter().find(|b| same_path(&b.path, path))
    }

    pub fn get_mut(&mut self, path: &Path) -> Option<&mut BookRecord> {
        self.dirty = true;
        self.books.iter_mut().find(|b| same_path(&b.path, path))
    }

    /// Records that a book was opened. Returns its record.
    pub fn opened(
        &mut self,
        path: &Path,
        title: &str,
        author: Option<&str>,
        format: &str,
        add_to_library: bool,
    ) -> &mut BookRecord {
        self.dirty = true;
        let idx = match self.books.iter().position(|b| same_path(&b.path, path)) {
            Some(i) => i,
            None => {
                self.books.push(BookRecord { path: path.to_path_buf(), ..Default::default() });
                self.books.len() - 1
            }
        };
        let rec = &mut self.books[idx];
        rec.title = title.to_owned();
        rec.author = author.map(str::to_owned);
        rec.format = format.to_owned();
        rec.last_opened = now_secs();
        rec.in_library |= add_to_library;
        rec
    }

    /// Books shown on the shelf, most recently opened first.
    pub fn shelf(&self) -> Vec<&BookRecord> {
        let mut v: Vec<&BookRecord> = self.books.iter().filter(|b| b.in_library).collect();
        v.sort_by(|a, b| b.last_opened.cmp(&a.last_opened));
        v
    }

    /// Hides a book from the shelf (its reading position is kept).
    pub fn remove_from_shelf(&mut self, path: &Path) {
        if let Some(b) = self.get_mut(path) {
            b.in_library = false;
        }
    }

    pub fn restore_to_shelf(&mut self, path: &Path) {
        if let Some(b) = self.get_mut(path) {
            b.in_library = true;
        }
    }
}

/// "3 hours ago", "yesterday", ...
pub fn relative_time(then: u64) -> String {
    let now = now_secs();
    let d = now.saturating_sub(then);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => {
            let h = d / 3600;
            if h == 1 { "an hour ago".into() } else { format!("{h} hours ago") }
        }
        86_400..=172_799 => "yesterday".into(),
        _ => format!("{} days ago", d / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opened_from_explorer_is_not_shelved_by_default() {
        let mut lib = Library::default();
        lib.opened(Path::new("C:/a.epub"), "A", None, "EPUB", false);
        lib.opened(Path::new("C:/b.pdf"), "B", None, "PDF", true);
        assert_eq!(lib.shelf().len(), 1);
        // Opening the same file from the app later shelves it.
        lib.opened(Path::new("c:/A.EPUB"), "A", None, "EPUB", true);
        assert_eq!(lib.books.len(), if cfg!(windows) { 2 } else { 3 });
    }
}
