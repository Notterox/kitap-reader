//! Reader for reflowable books. Blocks are laid out lazily (only what is on
//! screen) and the position is anchored to a block, so huge books, font changes
//! and window resizes stay cheap and never lose the reader's place.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use egui::text::{CCursor, LayoutJob, LayoutSection, TextFormat};
use egui::{Align, Color32, FontFamily, FontId, Galley, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2, pos2, vec2};

use crate::book::{Block, BlockKind, SpanStyle, TextBook};
use crate::config::{PageTurn, Settings};
use crate::fonts;
use crate::keys::{Action, CaretMove};
use crate::library::Position;
use crate::theme;

const TOP_PAD: f32 = 56.0;
const BOTTOM_PAD: f32 = 72.0;
/// Page margins in paged mode.
const PAGE_TOP: f32 = 52.0;
const PAGE_BOTTOM: f32 = 64.0;
/// Page turn animation length (seconds).
const SLIDE_SECS: f64 = 0.16;

/// Part of a block shown on a page, in the block's own coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Slice {
    block: usize,
    y0: f32,
    y1: f32,
}

type Pages = Arc<Vec<Vec<Slice>>>;

/// Paged-mode state. Pages are computed per section (a chapter, or a run of at
/// most 250 blocks) on demand, so opening a huge book stays instant.
#[derive(Default)]
struct Paged {
    sections: Vec<usize>,
    pages: HashMap<usize, Pages>,
    section: usize,
    page: usize,
    turn: i32,
    slide: Option<(usize, usize, f32, f64)>,
    /// A page held by the mouse (page-curl mode); the target is (section, page).
    grab: Option<crate::curl::Grab<(usize, usize)>>,
    /// Corner under the mouse, lifted a little: (forward, top).
    peek: Option<(bool, bool)>,
    /// Page-curl turns in flight, by (section, page).
    flips: crate::curl::Flips<(usize, usize)>,
    two: bool,
    count: usize,
}

#[derive(Clone)]
struct Style {
    size: f32,
    line: f32,
    fg: Color32,
    bg: Color32,
    justify: bool,
    indent: f32,
    para: f32,
    col_w: f32,
    has_italic: bool,
    bold_axis: bool,
    match_bg: Color32,
    current_bg: Color32,
    sel_bg: Color32,
}

impl Style {
    fn key(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for f in [self.size, self.line, self.indent, self.para, self.col_w] {
            f.to_bits().hash(&mut h);
        }
        self.fg.hash(&mut h);
        self.justify.hash(&mut h);
        self.has_italic.hash(&mut h);
        self.bold_axis.hash(&mut h);
        h.finish()
    }
}

enum Laid {
    Text { galley: Arc<Galley>, x: f32, top: f32, height: f32, prefix: usize },
    Image { key: String, size: Vec2, top: f32, height: f32 },
    Rule { height: f32 },
    Space { height: f32 },
}

impl Laid {
    fn height(&self) -> f32 {
        match self {
            Laid::Text { height, .. } | Laid::Image { height, .. } | Laid::Rule { height } | Laid::Space { height } => *height,
        }
    }
}

struct ImageEntry {
    dims: Option<[u32; 2]>,
    tex: Option<TextureHandle>,
    failed: bool,
}

pub struct TextSearch {
    pub query: String,
    /// (block, char range in the block's plain text)
    pub matches: Vec<(usize, Range<usize>)>,
    pub current: Option<usize>,
    forward: bool,
}

pub struct ViewEvents {
    pub toggle_controls: bool,
    /// Ctrl+wheel: change of text size in points.
    pub font_delta: f32,
    /// "Search for" chosen in the selection's context menu.
    pub search: Option<String>,
}

/// A place in the text: block index and character index within the block's plain text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPos {
    pub block: usize,
    pub ch: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct TextSel {
    pub anchor: TextPos,
    pub cursor: TextPos,
}

impl TextSel {
    fn ordered(&self) -> (TextPos, TextPos) {
        if self.anchor <= self.cursor { (self.anchor, self.cursor) } else { (self.cursor, self.anchor) }
    }

    fn is_empty(&self) -> bool {
        self.anchor == self.cursor
    }
}

/// Where a text block was painted this frame (for hit-testing the mouse).
struct Painted {
    block: usize,
    origin: egui::Pos2,
    /// The block's text box, cut to the part visible on screen.
    rect: Rect,
}

/// What a single click (not a selection gesture) asked for.
enum Tap {
    Prev,
    Next,
    Toggle,
}

pub struct TextView {
    pub book: TextBook,
    block: usize,
    offset: f32,
    anchor: Option<Position>,
    pending_dy: f32,
    /// Keyboard scrolling still to animate (pixels).
    anim_dy: f32,
    page_step: f32,
    smooth: bool,
    cache: HashMap<usize, Laid>,
    cache_key: u64,
    images: HashMap<String, ImageEntry>,
    cum_words: Vec<usize>,
    pub search: Option<TextSearch>,
    view_h: f32,
    line_h: f32,
    frac: f32,
    /// Block to bring into view after a search jump (char index inside it).
    reveal: Option<(usize, usize)>,
    paged_mode: bool,
    pg: Paged,
    wheel: crate::input::WheelPager,
    font_zoom: crate::input::FontZoom,
    pub selection: Option<TextSel>,
    selecting: bool,
    painted: Vec<Painted>,
    /// A click over text waits briefly, so a double-click can select a word instead.
    pending_tap: Option<(egui::Pos2, f64)>,
    /// Touch: a flicked scroll still gliding.
    fling: crate::input::Fling,
    /// Touch: how far the current drag has gone (egui forgets it when the finger lifts).
    swipe: Vec2,
    /// Touch: the word a long press selected, where the finger was, and
    /// whether it has moved off since (then it extends the selection).
    touch_word: Option<crate::input::TouchWord<TextPos>>,
    /// False while the window is being moved or resized (see `App::block_pointer`).
    pub input_enabled: bool,
    /// Keyboard selection: (anchor, caret, remembered x for up/down).
    visual: Option<(TextPos, TextPos, Option<f32>)>,
    visual_start: Option<bool>,
    visual_moves: Vec<(CaretMove, usize)>,
}

impl TextView {
    pub fn new(book: TextBook, position: Position) -> Self {
        let mut cum_words = Vec::with_capacity(book.blocks.len() + 1);
        let mut total = 0;
        cum_words.push(0);
        for b in &book.blocks {
            total += match b {
                Block::Text { spans, .. } => spans.iter().map(|s| s.text.split_whitespace().count()).sum(),
                _ => 0,
            };
            cum_words.push(total);
        }
        let n = book.blocks.len();
        let mut starts: Vec<usize> = book.toc.iter().map(|e| e.target).filter(|t| *t < n).collect();
        starts.push(0);
        starts.sort_unstable();
        starts.dedup();
        let mut sections = Vec::new();
        for (i, &s) in starts.iter().enumerate() {
            let e = starts.get(i + 1).copied().unwrap_or(n);
            let mut b = s;
            while b < e.max(s + 1) {
                sections.push(b);
                b += 250;
            }
        }
        Self {
            book,
            block: 0,
            offset: 0.0,
            anchor: Some(position),
            pending_dy: 0.0,
            anim_dy: 0.0,
            page_step: 500.0,
            smooth: true,
            cache: HashMap::new(),
            cache_key: 0,
            images: HashMap::new(),
            cum_words,
            search: None,
            view_h: 600.0,
            line_h: 30.0,
            frac: 0.0,
            reveal: None,
            paged_mode: false,
            pg: Paged { sections, ..Default::default() },
            wheel: Default::default(),
            font_zoom: Default::default(),
            selection: None,
            selecting: false,
            painted: Vec::new(),
            pending_tap: None,
            fling: Default::default(),
            swipe: Vec2::ZERO,
            touch_word: None,
            input_enabled: true,
            visual: None,
            visual_start: None,
            visual_moves: Vec::new(),
        }
    }

    fn n(&self) -> usize {
        self.book.blocks.len()
    }

    pub fn position(&self) -> Position {
        self.anchor.unwrap_or(Position { index: self.block, frac: self.frac })
    }

    pub fn set_position(&mut self, pos: Position) {
        self.anchor = Some(Position { index: pos.index.min(self.n().saturating_sub(1)), frac: pos.frac.clamp(0.0, 1.0) });
        self.pending_dy = 0.0;
        self.anim_dy = 0.0;
    }

    pub fn progress(&self) -> f32 {
        let total = *self.cum_words.last().unwrap_or(&0);
        if total == 0 {
            return 0.0;
        }
        let p = self.position();
        let i = p.index.min(self.n().saturating_sub(1));
        let read = self.cum_words[i] as f32 + (self.cum_words[i + 1] - self.cum_words[i]) as f32 * p.frac;
        (read / total as f32).clamp(0.0, 1.0)
    }

    pub fn seek_fraction(&mut self, f: f32) {
        let total = *self.cum_words.last().unwrap_or(&0) as f32;
        let target = (f.clamp(0.0, 1.0) * total) as usize;
        let i = self.cum_words.partition_point(|w| *w <= target).saturating_sub(1).min(self.n().saturating_sub(1));
        self.set_position(Position { index: i, frac: 0.0 });
    }

    pub fn current_toc(&self) -> Option<usize> {
        let b = self.position().index;
        self.book.toc.iter().enumerate().filter(|(_, e)| e.target <= b).map(|(i, _)| i).last()
    }

    pub fn location(&self) -> String {
        self.current_toc().map(|i| self.book.toc[i].title.clone()).unwrap_or_default()
    }

    /// Minutes left in the current chapter and in the book.
    pub fn minutes_left(&self, wpm: f32) -> (Option<f32>, f32) {
        let total = *self.cum_words.last().unwrap_or(&0) as f32;
        let p = self.position();
        let i = p.index.min(self.n().saturating_sub(1));
        let read = self.cum_words[i] as f32 + (self.cum_words[i + 1] - self.cum_words[i]) as f32 * p.frac;
        let book = (total - read).max(0.0) / wpm.max(50.0);
        let chapter = self.book.toc.iter().find(|e| e.target > i).map(|e| {
            let end = self.cum_words[e.target.min(self.n())] as f32;
            (end - read).max(0.0) / wpm.max(50.0)
        });
        (chapter, book)
    }

    /// Tells a freshly opened view its layout, so keys pressed before its first
    /// frame are interpreted correctly.
    pub fn set_initial_layout(&mut self, paged: bool) {
        self.paged_mode = paged;
    }

    /// (first page shown, pages in this chapter, two pages shown) in paged mode.
    pub fn page_info(&self) -> Option<(usize, usize, bool)> {
        self.paged_mode.then(|| (self.pg.page + 1, self.pg.count, self.pg.two))
    }

    pub fn handle(&mut self, action: Action, n: usize, step: f32) -> bool {
        let n_f = n as f32;
        if self.paged_mode {
            match action {
                Action::ScrollDown | Action::ScrollRight | Action::PageDown | Action::HalfPageDown => {
                    self.pg.turn += n as i32;
                    return true;
                }
                Action::ScrollUp | Action::ScrollLeft | Action::PageUp | Action::HalfPageUp => {
                    self.pg.turn -= n as i32;
                    return true;
                }
                _ => {}
            }
        }
        match action {
            Action::ScrollDown => self.anim_dy += step * n_f,
            Action::ScrollUp => self.anim_dy -= step * n_f,
            Action::HalfPageDown => self.anim_dy += 0.5 * n_f * self.page_step,
            Action::HalfPageUp => self.anim_dy -= 0.5 * n_f * self.page_step,
            Action::PageDown => self.anim_dy += n_f * self.page_step,
            Action::PageUp => self.anim_dy -= n_f * self.page_step,
            Action::Top => self.set_position(Position::default()),
            Action::Bottom => self.set_position(Position { index: self.n().saturating_sub(1), frac: 1.0 }),
            Action::Goto(pct) => self.seek_fraction(pct.min(100) as f32 / 100.0),
            Action::NextChapter => {
                let b = self.position().index;
                if let Some(t) = self.book.toc.iter().map(|e| e.target).find(|t| *t > b) {
                    self.set_position(Position { index: t, frac: 0.0 });
                }
            }
            Action::PrevChapter => {
                let p = self.position();
                let cur = self.current_toc().map(|i| self.book.toc[i].target);
                let target = match cur {
                    Some(t) if t < p.index || p.frac > 0.05 => Some(t),
                    _ => self.book.toc.iter().map(|e| e.target).filter(|t| *t < p.index).last(),
                };
                if let Some(t) = target {
                    self.set_position(Position { index: t, frac: 0.0 });
                }
            }
            _ => return false,
        }
        true
    }

    // ----- search -------------------------------------------------------

    pub fn start_search(&mut self, query: &str, forward: bool) {
        if query.is_empty() {
            self.search = None;
            self.cache.clear();
            return;
        }
        let q: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
        let mut matches = Vec::new();
        for (i, b) in self.book.blocks.iter().enumerate() {
            let text: Vec<char> = b.plain_text().chars().collect();
            let lower: Vec<char> = text.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
            if lower.len() < q.len() {
                continue;
            }
            let mut s = 0;
            while s + q.len() <= lower.len() {
                if lower[s..s + q.len()] == q[..] {
                    matches.push((i, s..s + q.len()));
                    s += q.len();
                } else {
                    s += 1;
                }
            }
            if matches.len() > 20_000 {
                break;
            }
        }
        self.search = Some(TextSearch { query: query.to_owned(), matches, current: None, forward });
        self.cache.clear();
        self.step_search(true);
    }

    pub fn step_search(&mut self, same_direction: bool) {
        let here = self.position().index;
        let Some(s) = &mut self.search else { return };
        if s.matches.is_empty() {
            return;
        }
        let forward = s.forward == same_direction;
        let next = match s.current {
            Some(c) if forward => (c + 1) % s.matches.len(),
            Some(c) => (c + s.matches.len() - 1) % s.matches.len(),
            None if forward => s.matches.iter().position(|(b, _)| *b >= here).unwrap_or(0),
            None => s.matches.iter().rposition(|(b, _)| *b <= here).unwrap_or(s.matches.len() - 1),
        };
        s.current = Some(next);
        let (block, range) = s.matches[next].clone();
        self.reveal = Some((block, range.start));
        self.cache.clear();
    }

    pub fn search_status(&self) -> Option<String> {
        let s = self.search.as_ref()?;
        Some(if s.matches.is_empty() {
            format!("“{}” not found", s.query)
        } else {
            format!("“{}” {} of {}", s.query, s.current.map(|c| c + 1).unwrap_or(0), s.matches.len())
        })
    }

    // ----- layout -------------------------------------------------------

    fn style(&self, settings: &Settings, rect: Rect, has_italic: bool, bold_axis: bool) -> Style {
        let t = &settings.text;
        let (bg, fg) = settings.page_colors();
        let size = t.size.clamp(8.0, 72.0);
        let max_col = (rect.width() - 48.0).max(160.0);
        let col_w = (t.width_chars * size * 0.5).clamp(160.0, max_col);
        Style {
            size,
            line: (size * t.line_spacing).round(),
            fg: theme::rgb(fg),
            bg: theme::rgb(bg),
            justify: t.justify,
            indent: t.indent * size,
            para: t.paragraph_spacing * size,
            col_w,
            has_italic,
            bold_axis,
            match_bg: if settings.dark_page { theme::MATCH_DARK } else { theme::MATCH_LIGHT },
            sel_bg: if settings.dark_page {
                Color32::from_rgb(0x2F, 0x44, 0x63)
            } else {
                Color32::from_rgb(0xB9, 0xD1, 0xF0)
            },
            current_bg: if settings.dark_page {
                Color32::from_rgb(0x8A, 0x6D, 0x22)
            } else {
                Color32::from_rgb(0xF0, 0xC2, 0x4A)
            },
        }
    }

    fn laid(&mut self, i: usize, st: &Style, ctx: &egui::Context) -> &Laid {
        if !self.cache.contains_key(&i) {
            let laid = self.layout_block(i, st, ctx);
            self.cache.insert(i, laid);
        }
        &self.cache[&i]
    }

    fn h(&mut self, i: usize, st: &Style, ctx: &egui::Context) -> f32 {
        self.laid(i, st, ctx).height()
    }

    fn layout_block(&mut self, i: usize, st: &Style, ctx: &egui::Context) -> Laid {
        let first_pad = if i == 0 { TOP_PAD } else { 0.0 };
        let last_pad = if i + 1 == self.n() { BOTTOM_PAD } else { 0.0 };
        let block = &self.book.blocks[i];
        let (kind, spans) = match block {
            Block::Text { kind, spans } => (*kind, spans),
            Block::Rule => return Laid::Rule { height: st.line * 1.5 + first_pad + last_pad },
            Block::Gap => return Laid::Space { height: st.line + first_pad + last_pad },
            Block::Image { key } => {
                let key = key.clone();
                let dims = self.image_dims(&key);
                let Some([w, h]) = dims else {
                    return Laid::Space { height: first_pad + last_pad };
                };
                let max_w = st.col_w;
                let max_h = (self.view_h * 0.85).max(120.0);
                let mut size = vec2(w as f32, h as f32);
                let scale = (max_w / size.x).min(max_h / size.y).min(1.5);
                size *= scale;
                let top = first_pad + st.line * 0.5;
                return Laid::Image { key, size, top, height: top + size.y + st.line * 0.5 + last_pad };
            }
        };

        // Per-kind typography.
        let (mul, bold, italic, center, inset_l, inset_r, indent, justify, before, after, mono) = match kind {
            BlockKind::Paragraph => (1.0, false, false, false, 0.0, 0.0, true, st.justify, 0.0, st.para, false),
            BlockKind::Plain => (1.0, false, false, false, 0.0, 0.0, false, st.justify, 0.0, st.para, false),
            BlockKind::Heading(l) => {
                let m = [1.6, 1.4, 1.25, 1.15, 1.1, 1.05][(l.clamp(1, 6) - 1) as usize];
                (m, true, false, true, 0.0, 0.0, false, false, st.line * 1.4, st.line * 0.6, false)
            }
            BlockKind::Subtitle => (1.05, true, false, true, 0.0, 0.0, false, false, st.line * 0.5, st.line * 0.5, false),
            BlockKind::Quote => (0.95, false, false, false, 2.0 * st.size, 2.0 * st.size, true, st.justify, st.para, st.para, false),
            BlockKind::Epigraph => (0.92, false, true, false, st.col_w * 0.35, 0.0, false, false, 0.0, st.para, false),
            BlockKind::Poem => (1.0, false, false, false, 2.5 * st.size, 0.0, false, false, 0.0, 0.0, false),
            BlockKind::Center => (1.0, false, false, true, 0.0, 0.0, false, false, 0.0, st.para, false),
            BlockKind::Right => (1.0, false, false, false, 0.0, 0.0, false, false, 0.0, st.para, false),
            BlockKind::Code => (0.85, false, false, false, st.size, 0.0, false, false, st.para, st.para, true),
        };
        let size = (st.size * mul).round();
        let line_h = if mul > 1.0 { (size * 1.3).round() } else { (st.line * mul).round() };
        let wrap = (st.col_w - inset_l - inset_r).max(80.0);

        let mut job = LayoutJob::default();
        job.wrap.max_width = wrap;
        let right = kind == BlockKind::Right;
        job.halign = if center {
            Align::Center
        } else if right {
            Align::RIGHT
        } else {
            Align::LEFT
        };
        // Justification is done by `justify_spaces` (egui's own spreads letters).
        job.justify = false;

        let fmt = |span: &SpanStyle, small: bool, color: Color32| {
            let &SpanStyle { bold: span_bold, italic: span_italic, sup, sub, mono: smono, strike, underline, .. } = span;
            let b = bold || span_bold;
            let it = italic || span_italic;
            let s = if sup || sub {
                (size * 0.7).round()
            } else if small {
                (size * 0.8).round()
            } else {
                size
            };
            let family = if mono || smono { FontFamily::Monospace } else { fonts::family(b, it) };
            TextFormat {
                font_id: FontId::new(s, family),
                color,
                line_height: Some(line_h),
                italics: it && !st.has_italic && !(mono || smono),
                coords: if b && st.bold_axis {
                    egui::epaint::text::VariationCoords::new([("wght", 700.0)])
                } else {
                    Default::default()
                },
                valign: if sup { Align::TOP } else { Align::BOTTOM },
                strikethrough: if strike { Stroke::new(1.0, color) } else { Stroke::NONE },
                underline: if underline { Stroke::new(1.0, color) } else { Stroke::NONE },
                ..Default::default()
            }
        };

        let prefix = 0;
        let mut leading = if indent && st.indent > 0.0 { st.indent } else { 0.0 };
        for span in spans {
            if span.style.small_caps {
                // Lowercase letters become smaller capitals; the character count
                // stays the same, so selection and search line up.
                for (small, run) in small_caps_runs(&span.text) {
                    job.append(&run, leading, fmt(&span.style, small, st.fg));
                    leading = 0.0;
                }
            } else {
                job.append(&span.text, leading, fmt(&span.style, false, st.fg));
            }
            leading = 0.0;
        }

        // Search highlights.
        if let Some(search) = &self.search {
            let text = job.text.clone();
            for (mi, (b, r)) in search.matches.iter().enumerate() {
                if *b != i {
                    continue;
                }
                let bg = if search.current == Some(mi) { st.current_bg } else { st.match_bg };
                if let Some(br) = char_to_byte_range(&text, r.start + prefix..r.end + prefix) {
                    highlight(&mut job, br, bg);
                }
            }
        }

        let mut galley = ctx.fonts_mut(|f| f.layout_job(job.clone()));
        if justify && galley.rows.len() > 1 {
            if let Some(j) = justify_spaces(&job, &galley, wrap) {
                galley = ctx.fonts_mut(|f| f.layout_job(j));
            }
        }
        let x = if center {
            inset_l + wrap / 2.0
        } else if right {
            inset_l + wrap
        } else {
            inset_l
        };
        let top = before + first_pad;
        let height = top + galley.size().y + after + last_pad;
        Laid::Text { galley, x, top, height, prefix }
    }

    fn image_dims(&mut self, key: &str) -> Option<[u32; 2]> {
        if let Some(e) = self.images.get(key) {
            return e.dims;
        }
        let dims = self.book.images.get(key).and_then(|data| {
            image::ImageReader::new(std::io::Cursor::new(data))
                .with_guessed_format()
                .ok()?
                .into_dimensions()
                .ok()
                .map(|(w, h)| [w.max(1), h.max(1)])
        });
        self.images.insert(key.to_owned(), ImageEntry { dims, tex: None, failed: dims.is_none() });
        dims
    }

    fn texture(&mut self, key: &str, ctx: &egui::Context) -> Option<TextureHandle> {
        let entry = self.images.get_mut(key)?;
        if entry.tex.is_none() && !entry.failed {
            let img = self.book.images.get(key).and_then(|d| image::load_from_memory(d).ok());
            match img {
                Some(img) => {
                    let img = if img.width() > 1600 || img.height() > 1600 { img.thumbnail(1600, 1600) } else { img };
                    let rgba = img.to_rgba8();
                    let ci = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
                    entry.tex = Some(ctx.load_texture(format!("img-{key}"), ci, TextureOptions::LINEAR));
                }
                None => entry.failed = true,
            }
        }
        entry.tex.clone()
    }

    // ----- scrolling ------------------------------------------------------

    fn normalize(&mut self, st: &Style, ctx: &egui::Context) {
        let n = self.n();
        if n == 0 {
            return;
        }
        self.block = self.block.min(n - 1);
        while self.offset < 0.0 && self.block > 0 {
            self.block -= 1;
            self.offset += self.h(self.block, st, ctx);
        }
        if self.offset < 0.0 {
            self.offset = 0.0;
        }
        loop {
            let h = self.h(self.block, st, ctx);
            if self.offset >= h && self.block + 1 < n {
                self.offset -= h;
                self.block += 1;
            } else {
                break;
            }
        }
        // Do not scroll past the end: the last block's bottom stays at the view bottom.
        let mut remaining = self.h(self.block, st, ctx) - self.offset;
        let mut j = self.block + 1;
        while remaining < self.view_h && j < n {
            remaining += self.h(j, st, ctx);
            j += 1;
        }
        if remaining < self.view_h {
            self.offset -= self.view_h - remaining;
            while self.offset < 0.0 && self.block > 0 {
                self.block -= 1;
                self.offset += self.h(self.block, st, ctx);
            }
            self.offset = self.offset.max(0.0);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, settings: &Settings, has_italic: bool, bold_axis: bool) -> ViewEvents {
        let mut events = ViewEvents { toggle_controls: false, font_delta: 0.0, search: None };
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let ctx = ui.ctx().clone();
        self.view_h = rect.height();

        let mut st = self.style(settings, rect, has_italic, bold_axis);
        self.smooth = settings.app.smooth_scroll;
        // Two-page spreads narrow each page's column (down to ~38 characters).
        let paged = settings.text.layout == crate::config::ViewLayout::Pages;
        let mut two = false;
        if paged && settings.app.two_pages {
            let pad = (st.size * 3.2).max(16.0);
            let col_two = (rect.width() - 48.0) / 2.0 - 2.0 * pad;
            if col_two >= 38.0 * st.size * 0.5 {
                two = true;
                st.col_w = st.col_w.min(col_two);
            }
        }
        self.line_h = st.line;
        let key = st.key() ^ (rect.width() as u64).rotate_left(17) ^ (self.view_h as u64).rotate_left(41);
        if key != self.cache_key {
            // Keep the place: remember the fraction into the current block.
            if self.anchor.is_none() && !self.cache.is_empty() {
                let h = self.cache.get(&self.block).map(|l| l.height()).unwrap_or(1.0);
                self.anchor = Some(Position { index: self.block, frac: (self.offset / h.max(1.0)).clamp(0.0, 1.0) });
            }
            self.cache.clear();
            self.pg.pages.clear();
            self.cache_key = key;
        }

        if self.n() == 0 {
            return events;
        }
        if paged != self.paged_mode {
            if self.anchor.is_none() && !self.cache.is_empty() {
                self.anchor = Some(Position { index: self.block, frac: self.frac });
            }
            self.paged_mode = paged;
            self.pg.slide = None;
            self.pg.turn = 0;
        }
        self.process_visual(&st, &ctx);
        if paged {
            return self.ui_paged(ui, rect, resp, &st, settings, two, events);
        }
        if let Some(a) = self.anchor.take() {
            self.block = a.index.min(self.n() - 1);
            self.offset = self.h(self.block, &st, &ctx) * a.frac;
        }
        if let Some((block, ch)) = self.reveal.take() {
            self.block = block.min(self.n() - 1);
            let y = match self.laid(self.block, &st, &ctx) {
                Laid::Text { galley, top, prefix, .. } => *top + galley.pos_from_cursor(CCursor::new(ch + *prefix)).min.y,
                _ => 0.0,
            };
            self.offset = (y - self.view_h * 0.3).max(0.0);
            if y < self.view_h * 0.3 {
                self.offset = y - self.view_h * 0.3;
            }
        }

        // Input.
        if resp.hovered() {
            let (delta, zoom) = ui.input(|i| (i.smooth_scroll_delta.y * settings.app.wheel_speed, i.zoom_delta()));
            if zoom != 1.0 {
                events.font_delta = self.font_zoom.feed(zoom);
            } else {
                self.pending_dy -= delta;
            }
        }
        match self.pointer_input(ui, &resp, rect, settings, 0.2, false, &mut events) {
            Some(Tap::Prev) => self.anim_dy -= self.page_step,
            Some(Tap::Next) => self.anim_dy += self.page_step,
            Some(Tap::Toggle) => events.toggle_controls = true,
            None => {}
        }
        self.pending_dy -= self.fling.step(&ctx).y;
        self.page_step = (self.view_h - st.line * 1.5).max(st.line);
        // Keyboard scrolling eases out over ~150 ms; the wheel is already smooth.
        let mut mv = 0.0;
        if self.anim_dy != 0.0 {
            mv = if !self.smooth || self.anim_dy.abs() < 0.5 {
                self.anim_dy
            } else {
                let dt = ui.input(|i| i.stable_dt).clamp(0.001, 0.05);
                self.anim_dy * (1.0 - (-dt * 18.0).exp())
            };
            self.anim_dy -= mv;
            ctx.request_repaint();
        }
        let before = (self.block, self.offset);
        self.offset += self.pending_dy + mv;
        self.pending_dy = 0.0;
        self.normalize(&st, &ctx);
        if mv != 0.0 && (self.block, self.offset) == before {
            // Hit the start or the end of the book.
            self.anim_dy = 0.0;
        }
        let h = self.h(self.block, &st, &ctx);
        self.frac = (self.offset / h.max(1.0)).clamp(0.0, 1.0);

        // Paint: dark window, the page sheet, then the visible blocks.
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::BG);
        let pad = (st.size * 3.2).min((rect.width() - st.col_w) / 2.0).max(16.0);
        let sheet_w = (st.col_w + 2.0 * pad).min(rect.width());
        let sheet = Rect::from_center_size(rect.center(), vec2(sheet_w, rect.height()));
        painter.rect_filled(sheet, 0.0, st.bg);
        let col_left = sheet.center().x - st.col_w / 2.0;
        let painter = painter.with_clip_rect(sheet);

        self.painted.clear();
        let mut y = rect.top() - self.offset;
        let mut i = self.block;
        while i < self.n() && y < rect.bottom() {
            y += self.paint_block(i, &painter, col_left, sheet.center().x, y, &st, &ctx);
            i += 1;
        }
        events
    }

    /// Paints block `i` with its top at `y`; returns its height.
    fn paint_block(&mut self, i: usize, painter: &egui::Painter, col_left: f32, center_x: f32, y: f32, st: &Style, ctx: &egui::Context) -> f32 {
        let mut tex_needed: Option<(String, Rect)> = None;
        let sel = self.selection;
        let caret = self.visual.map(|v| v.1).filter(|c| c.block == i);
        let mut painted = None;
        let height = match self.laid(i, st, ctx) {
            Laid::Text { galley, x, top, height, .. } => {
                let origin = pos2(col_left + x, y + top);
                if let Some(range) = sel.and_then(|s| sel_range_in_block(&s, i, galley.text().chars().count())) {
                    paint_selection(painter, galley, origin, range, st.sel_bg);
                }
                painter.galley(origin, galley.clone(), st.fg);
                if let Some(c) = caret {
                    let r = galley.pos_from_cursor(CCursor::new(c.ch)).translate(origin.to_vec2());
                    painter.line_segment([r.left_top(), r.left_bottom()], Stroke::new(2.0, st.fg));
                }
                painted = Some(Painted { block: i, origin, rect: galley.rect.translate(origin.to_vec2()).intersect(painter.clip_rect()) });
                *height
            }
            Laid::Image { key, size, top, height } => {
                let r = Rect::from_min_size(pos2(center_x - size.x / 2.0, y + top), *size);
                tex_needed = Some((key.clone(), r));
                *height
            }
            Laid::Rule { height } => {
                let cy = y + height / 2.0;
                painter.line_segment([pos2(center_x - 40.0, cy), pos2(center_x + 40.0, cy)], Stroke::new(1.0, st.fg.gamma_multiply(0.4)));
                *height
            }
            Laid::Space { height } => *height,
        };
        if let Some(p) = painted {
            self.painted.push(p);
        }
        if let Some((key, r)) = tex_needed {
            if let Some(tex) = self.texture(&key, ctx) {
                painter.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
        }
        height
    }

    // ----- selection ------------------------------------------------------

    fn block_chars(&self, block: usize) -> Vec<char> {
        self.book.blocks.get(block).map(|b| b.plain_text().chars().collect()).unwrap_or_default()
    }

    /// Text position under `p`. With `exact`, only when `p` is over painted text;
    /// otherwise the nearest painted text (for dragging past the end of a line or page).
    fn hit(&self, p: egui::Pos2, exact: bool) -> Option<TextPos> {
        let e = self
            .painted
            .iter()
            .filter(|e| e.rect.is_positive())
            .map(|e| (e.rect.distance_to_pos(p), e))
            .min_by(|a, b| a.0.total_cmp(&b.0))?
            .1;
        if exact && !e.rect.expand(3.0).contains(p) {
            return None;
        }
        let Some(Laid::Text { galley, prefix, .. }) = self.cache.get(&e.block) else { return None };
        let local = p.clamp(e.rect.min, e.rect.max - vec2(0.0, 1.0)) - e.origin;
        let c = galley.cursor_from_pos(local);
        Some(TextPos { block: e.block, ch: c.index.0.saturating_sub(*prefix) })
    }

    fn select_word(&mut self, at: TextPos) {
        let chars = self.block_chars(at.block);
        let is_word = |c: char| c.is_alphanumeric() || matches!(c, '\'' | '’' | '-' | '_');
        let mut a = at.ch.min(chars.len());
        let mut b = a;
        while a > 0 && is_word(chars[a - 1]) {
            a -= 1;
        }
        while b < chars.len() && is_word(chars[b]) {
            b += 1;
        }
        if a == b && b < chars.len() {
            b += 1;
        }
        self.selection = Some(TextSel { anchor: TextPos { block: at.block, ch: a }, cursor: TextPos { block: at.block, ch: b } });
    }

    /// The selected text, paragraphs separated by newlines.
    pub fn selected_text(&self) -> Option<String> {
        let sel = self.selection.filter(|s| !s.is_empty())?;
        let (a, b) = sel.ordered();
        let mut out = String::new();
        for block in a.block..=b.block.min(self.n().saturating_sub(1)) {
            let chars = self.block_chars(block);
            let from = if block == a.block { a.ch.min(chars.len()) } else { 0 };
            let to = if block == b.block { b.ch.min(chars.len()) } else { chars.len() };
            if !out.is_empty() && from < to {
                out.push('\n');
            }
            out.extend(&chars[from..to.max(from)]);
        }
        (!out.trim().is_empty()).then_some(out)
    }

    /// Dev aid for screenshots: selects the first painted paragraph.
    pub fn debug_select_first(&mut self) {
        if let Some(e) = self.painted.iter().find(|e| self.block_chars(e.block).len() > 20) {
            let len = self.block_chars(e.block).len();
            self.selection = Some(TextSel { anchor: TextPos { block: e.block, ch: 4 }, cursor: TextPos { block: e.block, ch: len - 6 } });
        }
    }

    // ----- visual mode (keyboard selection) ----------------------------------

    pub fn start_visual(&mut self, line: bool) {
        self.visual_start = Some(line);
        self.visual_moves.clear();
    }

    pub fn move_caret(&mut self, m: CaretMove, n: usize) {
        self.visual_moves.push((m, n));
    }

    pub fn end_visual(&mut self) {
        self.visual = None;
        self.visual_start = None;
        self.visual_moves.clear();
        self.selection = None;
    }

    pub fn in_visual(&self) -> bool {
        self.visual.is_some() || self.visual_start.is_some()
    }

    fn text_galley(&mut self, block: usize, st: &Style, ctx: &egui::Context) -> Option<Arc<Galley>> {
        match self.laid(block, st, ctx) {
            Laid::Text { galley, .. } => Some(galley.clone()),
            _ => None,
        }
    }

    /// Next (or previous) block that holds text.
    fn text_block(&self, from: usize, forward: bool) -> Option<usize> {
        let mut b = from;
        loop {
            b = if forward { b + 1 } else { b.checked_sub(1)? };
            if b >= self.n() {
                return None;
            }
            if matches!(self.book.blocks[b], Block::Text { .. }) {
                return Some(b);
            }
        }
    }

    fn step_caret(&mut self, c: TextPos, m: CaretMove, x: &mut Option<f32>, st: &Style, ctx: &egui::Context) -> TextPos {
        let chars = self.block_chars(c.block);
        let len = chars.len();
        let is_word = |ch: char| ch.is_alphanumeric() || matches!(ch, '\'' | '’' | '_');
        if !matches!(m, CaretMove::Up | CaretMove::Down) {
            *x = None;
        }
        match m {
            CaretMove::Left if c.ch > 0 => TextPos { ch: c.ch - 1, ..c },
            CaretMove::Left => self.text_block(c.block, false).map(|b| TextPos { block: b, ch: self.block_chars(b).len().saturating_sub(1) }).unwrap_or(c),
            CaretMove::Right if c.ch + 1 < len => TextPos { ch: c.ch + 1, ..c },
            CaretMove::Right => self.text_block(c.block, true).map(|b| TextPos { block: b, ch: 0 }).unwrap_or(c),
            CaretMove::WordFwd => {
                let mut i = c.ch;
                while i < len && is_word(chars[i]) {
                    i += 1;
                }
                while i < len && !is_word(chars[i]) {
                    i += 1;
                }
                if i < len { TextPos { ch: i, ..c } } else { self.text_block(c.block, true).map(|b| TextPos { block: b, ch: 0 }).unwrap_or(c) }
            }
            CaretMove::WordBack => {
                if c.ch == 0 {
                    return self.text_block(c.block, false).map(|b| {
                        let ch: Vec<char> = self.block_chars(b);
                        let mut i = ch.len();
                        while i > 0 && !is_word(ch[i - 1]) {
                            i -= 1;
                        }
                        while i > 0 && is_word(ch[i - 1]) {
                            i -= 1;
                        }
                        TextPos { block: b, ch: i }
                    }).unwrap_or(c);
                }
                let mut i = c.ch;
                while i > 0 && !is_word(chars[i - 1]) {
                    i -= 1;
                }
                while i > 0 && is_word(chars[i - 1]) {
                    i -= 1;
                }
                TextPos { ch: i, ..c }
            }
            CaretMove::ParaFwd => self.text_block(c.block, true).map(|b| TextPos { block: b, ch: 0 }).unwrap_or(TextPos { ch: len.saturating_sub(1), ..c }),
            CaretMove::ParaBack if c.ch > 0 => TextPos { ch: 0, ..c },
            CaretMove::ParaBack => self.text_block(c.block, false).map(|b| TextPos { block: b, ch: 0 }).unwrap_or(c),
            CaretMove::LineStart | CaretMove::LineEnd | CaretMove::Up | CaretMove::Down => {
                let Some(g) = self.text_galley(c.block, st, ctx) else { return c };
                let r = g.pos_from_cursor(CCursor::new(c.ch));
                match m {
                    CaretMove::LineStart => TextPos { ch: g.cursor_from_pos(vec2(-1.0e4, r.center().y)).index.0, ..c },
                    CaretMove::LineEnd => {
                        let e = g.cursor_from_pos(vec2(1.0e6, r.center().y)).index.0;
                        let e = if e > c.ch && chars.get(e.saturating_sub(1)).is_some_and(|ch| ch.is_whitespace()) { e - 1 } else { e };
                        TextPos { ch: e.min(len.saturating_sub(1)), ..c }
                    }
                    _ => {
                        let want_x = *x.get_or_insert(r.min.x);
                        let down = m == CaretMove::Down;
                        let y = if down { r.max.y + 1.0 } else { r.min.y - 1.0 };
                        if y >= 0.0 && y < g.size().y {
                            return TextPos { ch: g.cursor_from_pos(vec2(want_x, y)).index.0.min(len.saturating_sub(1)), ..c };
                        }
                        let Some(b) = self.text_block(c.block, down) else { return c };
                        let Some(g2) = self.text_galley(b, st, ctx) else { return c };
                        let y2 = if down { 1.0 } else { g2.size().y - 1.0 };
                        let l2 = self.block_chars(b).len();
                        TextPos { block: b, ch: g2.cursor_from_pos(vec2(want_x, y2)).index.0.min(l2.saturating_sub(1)) }
                    }
                }
            }
            CaretMove::Swap => c,
        }
    }

    /// Applies queued visual-mode keys (they need laid-out text, so they run in `ui`).
    fn process_visual(&mut self, st: &Style, ctx: &egui::Context) {
        if let Some(line) = self.visual_start.take() {
            // Start at the first text shown on screen.
            let start = self
                .painted
                .iter()
                .find(|e| e.rect.is_positive())
                .and_then(|e| self.hit(e.rect.left_top() + vec2(2.0, 2.0), false))
                .unwrap_or(TextPos { block: self.block, ch: 0 });
            let start = if matches!(self.book.blocks.get(start.block), Some(Block::Text { .. })) {
                start
            } else {
                self.text_block(start.block, true).map(|b| TextPos { block: b, ch: 0 }).unwrap_or(start)
            };
            let (a, c) = if line {
                (TextPos { block: start.block, ch: 0 }, TextPos { block: start.block, ch: self.block_chars(start.block).len().saturating_sub(1) })
            } else {
                (start, start)
            };
            self.visual = Some((a, c, None));
        }
        let Some((mut anchor, mut caret, mut x)) = self.visual else { return };
        let moves = std::mem::take(&mut self.visual_moves);
        if moves.is_empty() && self.selection.is_some() {
            return;
        }
        for (m, n) in moves {
            if m == CaretMove::Swap {
                std::mem::swap(&mut anchor, &mut caret);
                x = None;
                continue;
            }
            for _ in 0..n.min(10_000) {
                caret = self.step_caret(caret, m, &mut x, st, ctx);
            }
        }
        self.visual = Some((anchor, caret, x));
        // Vim selections include the character under the caret.
        let inc = |p: TextPos, v: &Self| TextPos { ch: (p.ch + 1).min(v.block_chars(p.block).len()), ..p };
        self.selection = Some(if caret >= anchor {
            TextSel { anchor, cursor: inc(caret, self) }
        } else {
            TextSel { anchor: inc(anchor, self), cursor: caret }
        });
        // Keep the caret on screen.
        let galley = self.text_galley(caret.block, st, ctx);
        let visible = galley.is_some_and(|g| {
            let r = g.pos_from_cursor(CCursor::new(caret.ch));
            self.painted.iter().any(|e| e.block == caret.block && e.rect.contains(r.translate(e.origin.to_vec2()).center()))
        });
        if !visible {
            self.reveal = Some((caret.block, caret.ch));
        }
    }

    pub fn selection_summary(&self, touch: bool) -> Option<String> {
        if self.in_visual() {
            let words = self.selected_text().map(|t| t.split_whitespace().count()).unwrap_or(0);
            return Some(format!("-- VISUAL --   {words} words · h j k l w b 0 $ move · y copies · Esc ends"));
        }
        let text = self.selected_text()?;
        let words = text.split_whitespace().count();
        let hint = if touch { "" } else { " · Ctrl+C copies" };
        Some(if words == 1 { format!("1 word selected{hint}") } else { format!("{words} words selected{hint}") })
    }

    /// Mouse gestures shared by both layouts: drag selects, double-click selects a
    /// word, triple-click a paragraph, a plain click turns pages or shows controls.
    #[allow(clippy::too_many_arguments)]
    fn pointer_input(&mut self, ui: &egui::Ui, resp: &egui::Response, rect: Rect, settings: &Settings, edge: f32, paged: bool, events: &mut ViewEvents) -> Option<Tap> {
        use egui::PointerButton::Primary;
        if !self.input_enabled {
            self.selecting = false;
            self.pending_tap = None;
            return None;
        }
        let now = ui.input(|i| i.time);
        let classify = |p: egui::Pos2| {
            let x = (p.x - rect.left()) / rect.width();
            if settings.text.click_to_turn && x < edge {
                Tap::Prev
            } else if settings.text.click_to_turn && x > 1.0 - edge {
                Tap::Next
            } else {
                Tap::Toggle
            }
        };
        if crate::input::touch_mode(ui.ctx()) {
            return self.touch_input(ui, resp, rect, paged, classify, events);
        }
        let mut tap = None;
        if resp.drag_started_by(Primary) {
            if let Some(p) = ui.input(|i| i.pointer.press_origin()).and_then(|o| self.hit(o, false)) {
                self.selection = Some(TextSel { anchor: p, cursor: p });
                self.selecting = true;
                self.pending_tap = None;
            }
        }
        if self.selecting {
            if let Some(pos) = resp.interact_pointer_pos() {
                if let (Some(p), Some(sel)) = (self.hit(pos, false), self.selection.as_mut()) {
                    sel.cursor = p;
                }
                // Dragging past the top or bottom scrolls (scroll layout).
                if !paged {
                    if pos.y < rect.top() + 24.0 {
                        self.pending_dy -= 14.0;
                        ui.ctx().request_repaint();
                    } else if pos.y > rect.bottom() - 24.0 {
                        self.pending_dy += 14.0;
                        ui.ctx().request_repaint();
                    }
                }
            }
            if !resp.dragged_by(Primary) {
                self.selecting = false;
            }
        }
        let pointer = resp.interact_pointer_pos();
        if resp.triple_clicked() {
            if let Some(p) = pointer.and_then(|p| self.hit(p, true)) {
                let len = self.block_chars(p.block).len();
                self.selection = Some(TextSel { anchor: TextPos { block: p.block, ch: 0 }, cursor: TextPos { block: p.block, ch: len } });
            }
            self.pending_tap = None;
        } else if resp.double_clicked() {
            if let Some(p) = pointer.and_then(|p| self.hit(p, true)) {
                self.select_word(p);
            }
            self.pending_tap = None;
        } else if resp.clicked() {
            if self.selection.is_some_and(|s| !s.is_empty()) {
                self.selection = None;
            } else if let Some(p) = pointer {
                self.selection = None;
                if self.hit(p, true).is_some() {
                    self.pending_tap = Some((p, now));
                } else {
                    tap = Some(classify(p));
                }
            }
        }
        if let Some((p, t)) = self.pending_tap {
            if now - t > 0.3 {
                self.pending_tap = None;
                tap = Some(classify(p));
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
            }
        }
        if let Some(h) = resp.hover_pos() {
            if self.selecting || self.hit(h, true).is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
        }
        // Right-click menu for the selection.
        self.selection_menu(resp, events);
        tap
    }

    /// The selection's menu: right-click, or a long press on a touch screen.
    fn selection_menu(&self, resp: &egui::Response, events: &mut ViewEvents) {
        if let Some(text) = self.selected_text() {
            resp.context_menu(|ui| {
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(text.clone());
                    ui.close();
                }
                let short: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(40).collect();
                if ui.button(format!("Search for “{short}”")).clicked() {
                    events.search = Some(short);
                    ui.close();
                }
            });
        }
    }

    /// Touch: a drag scrolls (and flicks keep it gliding) or, on pages,
    /// a sideways swipe turns the page; a tap acts at once; a long press
    /// selects a word and the finger then moves the selection's end.
    fn touch_input(&mut self, ui: &egui::Ui, resp: &egui::Response, rect: Rect, paged: bool, classify: impl Fn(egui::Pos2) -> Tap, events: &mut ViewEvents) -> Option<Tap> {
        use egui::PointerButton::Primary;
        let (pressed, down, latest, origin, velocity) =
            ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.latest_pos(), i.pointer.press_origin(), i.pointer.velocity()));
        if pressed && resp.hovered() {
            self.fling.stop();
            self.anim_dy = 0.0;
        }
        crate::input::wake_for_long_press(ui, resp);
        let mut tap = None;
        if resp.long_touched() {
            if let Some(p) = origin.and_then(|o| self.hit(o, true)) {
                self.select_word(p);
                self.selecting = true;
                self.touch_word = self.selection.zip(origin).map(|(s, o)| crate::input::TouchWord::new(s.anchor, s.cursor, o));
            }
        }
        if self.selecting {
            if let (Some(pos), true) = (latest, down) {
                let moved = self.touch_word.as_mut().is_some_and(|w| w.moved(pos));
                if let (true, Some(w), Some(p)) = (moved, self.touch_word, self.hit(pos, false)) {
                    let (anchor, cursor) = w.extend(p);
                    self.selection = Some(TextSel { anchor, cursor });
                }
                if !paged {
                    if pos.y < rect.top() + 48.0 {
                        self.pending_dy -= 14.0;
                    } else if pos.y > rect.bottom() - 48.0 {
                        self.pending_dy += 14.0;
                    }
                }
                ui.ctx().request_repaint();
            } else {
                self.selecting = false;
            }
        } else if resp.dragged_by(Primary) && !paged {
            self.pending_dy -= resp.drag_delta().y;
        }
        if let Some(d) = resp.total_drag_delta() {
            self.swipe = d;
        }
        if resp.drag_stopped() && !self.selecting {
            if paged {
                let d = std::mem::take(&mut self.swipe);
                if d.x.abs() > crate::input::SWIPE_MIN && d.x.abs() > 1.2 * d.y.abs() {
                    tap = Some(if d.x < 0.0 { Tap::Next } else { Tap::Prev });
                }
            } else {
                self.fling.start(vec2(0.0, velocity.y));
            }
        }
        if resp.clicked() && !resp.long_touched() {
            if self.selection.is_some_and(|s| !s.is_empty()) {
                self.selection = None;
            } else if let Some(p) = resp.interact_pointer_pos() {
                tap = Some(classify(p));
            }
        }
        self.pending_tap = None;
        self.selection_menu(resp, events);
        tap
    }

    // ----- paged mode -----------------------------------------------------

    fn section_of(&self, block: usize) -> usize {
        self.pg.sections.partition_point(|&s| s <= block).saturating_sub(1)
    }

    fn section_pages(&mut self, sec: usize, st: &Style, ctx: &egui::Context) -> Pages {
        if let Some(p) = self.pg.pages.get(&sec) {
            return p.clone();
        }
        let start = self.pg.sections[sec];
        let end = self.pg.sections.get(sec + 1).copied().unwrap_or(self.n());
        let pages = Arc::new(self.paginate(start, end, st, ctx));
        self.pg.pages.insert(sec, pages.clone());
        pages
    }

    /// Splits blocks `start..end` into pages, breaking paragraphs between lines.
    fn paginate(&mut self, start: usize, end: usize, st: &Style, ctx: &egui::Context) -> Vec<Vec<Slice>> {
        let page_h = (self.view_h - PAGE_TOP - PAGE_BOTTOM).max(st.line * 2.0);
        let mut pages: Vec<Vec<Slice>> = Vec::new();
        let mut page: Vec<Slice> = Vec::new();
        let mut cur = 0.0f32;
        for b in start..end {
            let is_heading = matches!(self.book.blocks[b], Block::Text { kind: BlockKind::Heading(_), .. });
            let (h, top, rows, is_text, is_space) = match self.laid(b, st, ctx) {
                Laid::Text { galley, top, height, .. } => {
                    let rows: Vec<f32> = galley.rows.iter().map(|r| *top + r.rect().max.y).collect();
                    (*height, *top, rows, true, false)
                }
                Laid::Space { height } => (*height, 0.0, Vec::new(), false, true),
                other => (other.height(), 0.0, Vec::new(), false, false),
            };
            let mut y = if b == 0 { TOP_PAD.min(h) } else { 0.0 };
            if is_space && cur == 0.0 {
                continue; // no blank space at the top of a page
            }
            // Keep a heading together with the first lines after it.
            if is_heading && cur > 0.0 && page_h - cur < h - y + st.line * 3.0 {
                pages.push(std::mem::take(&mut page));
                cur = 0.0;
            }
            loop {
                if cur == 0.0 && is_text && y < top {
                    y = top; // drop space above a paragraph at the top of a page
                }
                if is_text && rows.last().is_some_and(|&last| y >= last - 0.5) {
                    break; // only the space after the paragraph is left
                }
                let rem = page_h - cur;
                if h - y <= rem + 0.5 {
                    page.push(Slice { block: b, y0: y, y1: h });
                    cur += h - y;
                    break;
                }
                if is_text {
                    let limit = y + rem;
                    if let Some(&brk) = rows.iter().rev().find(|&&r| r <= limit + 0.5 && r > y + 0.5) {
                        page.push(Slice { block: b, y0: y, y1: brk });
                        y = brk;
                    } else if cur == 0.0 {
                        page.push(Slice { block: b, y0: y, y1: y + rem });
                        y += rem;
                    }
                } else if cur == 0.0 {
                    page.push(Slice { block: b, y0: y, y1: h });
                    pages.push(std::mem::take(&mut page));
                    cur = 0.0;
                    break;
                }
                pages.push(std::mem::take(&mut page));
                cur = 0.0;
            }
        }
        if !page.is_empty() || pages.is_empty() {
            pages.push(page);
        }
        pages
    }

    /// Finds the page showing `(block, y)`.
    fn locate(&mut self, block: usize, y: f32, st: &Style, ctx: &egui::Context) -> (usize, usize) {
        let sec = self.section_of(block);
        let pages = self.section_pages(sec, st, ctx);
        let idx = pages
            .iter()
            .rposition(|p| p.first().is_some_and(|f| (f.block, f.y0) <= (block, y + 0.5)))
            .unwrap_or(0);
        (sec, idx)
    }

    fn step_page(&mut self, forward: bool, step: usize, st: &Style, ctx: &egui::Context) -> bool {
        let pages = self.section_pages(self.pg.section, st, ctx);
        let start = self.pg.page - self.pg.page % step;
        if forward {
            if start + step < pages.len() {
                self.pg.page = start + step;
            } else if self.pg.section + 1 < self.pg.sections.len() {
                self.pg.section += 1;
                self.pg.page = 0;
            } else {
                return false;
            }
        } else if start >= step {
            self.pg.page = start - step;
        } else if start > 0 {
            self.pg.page = 0;
        } else if self.pg.section > 0 {
            self.pg.section -= 1;
            let prev = self.section_pages(self.pg.section, st, ctx);
            let last = prev.len().saturating_sub(1);
            self.pg.page = last - last % step;
        } else {
            return false;
        }
        true
    }

    /// The spread one turn away, without moving there.
    fn neighbor(&mut self, forward: bool, step: usize, st: &Style, ctx: &egui::Context) -> Option<(usize, usize)> {
        let here = (self.pg.section, self.pg.page);
        let moved = self.step_page(forward, step, st, ctx);
        let there = (self.pg.section, self.pg.page);
        (self.pg.section, self.pg.page) = here;
        moved.then_some(there)
    }

    #[allow(clippy::too_many_arguments)]
    fn ui_paged(&mut self, ui: &mut egui::Ui, rect: Rect, resp: egui::Response, st: &Style, settings: &Settings, two: bool, mut events: ViewEvents) -> ViewEvents {
        let ctx = ui.ctx().clone();
        let pad = (st.size * 3.2).min((rect.width() - st.col_w) / 2.0).max(16.0);
        let sheet_w = (st.col_w + 2.0 * pad).min(if two { rect.width() / 2.0 } else { rect.width() });
        if two != self.pg.two {
            self.pg.two = two;
            self.pg.slide = None;
            self.pg.flips.clear();
        }
        let step = if two { 2 } else { 1 };

        if let Some(a) = self.anchor.take() {
            let b = a.index.min(self.n() - 1);
            let y = self.h(b, st, &ctx) * a.frac;
            (self.pg.section, self.pg.page) = self.locate(b, y, st, &ctx);
        }
        if let Some((block, ch)) = self.reveal.take() {
            let block = block.min(self.n() - 1);
            let y = match self.laid(block, st, &ctx) {
                Laid::Text { galley, top, prefix, .. } => *top + galley.pos_from_cursor(CCursor::new(ch + *prefix)).min.y,
                _ => 0.0,
            };
            (self.pg.section, self.pg.page) = self.locate(block, y, st, &ctx);
        }

        // Page curl: the outer edge strips can be grabbed and dragged.
        let sheets = sheet_rects(rect, rect.center().x, two, sheet_w);
        let curl_on = settings.app.page_turn == PageTurn::Curl;
        if curl_on {
            let mut grab = self.pg.grab.take();
            // Grabbing waits until quick turns have landed.
            let (hovered, enabled) = (resp.hovered() && self.pg.flips.is_empty(), self.input_enabled && !self.selecting);
            let swipe = crate::input::touch_mode(&ctx);
            let event = crate::curl::update_grab(&ctx, &mut grab, &sheets, hovered, enabled, swipe, |f| self.neighbor(f, step, st, &ctx));
            self.pg.grab = grab;
            match event {
                crate::curl::GrabEvent::Tap(forward) if settings.text.click_to_turn => self.pg.turn += if forward { 1 } else { -1 },
                crate::curl::GrabEvent::Done((sec, page)) => (self.pg.section, self.pg.page) = (sec, page),
                _ => {}
            }
            let hover = if hovered && self.pg.grab.is_none() { ui.input(|i| i.pointer.hover_pos()) } else { None };
            match &self.pg.grab {
                Some(g) if g.active() => {
                    self.pg.slide = None;
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                Some(_) => {}
                None => {
                    if hover.and_then(|p| crate::curl::grab_zone(&sheets, p)).is_some() {
                        ctx.set_cursor_icon(egui::CursorIcon::Grab);
                    }
                    if let Some(c) = hover.and_then(|p| crate::curl::corner_zone(&sheets, p)) {
                        self.pg.peek = Some(c);
                    }
                }
            }
        } else {
            self.pg.grab = None;
        }
        let peeking = curl_on && self.pg.grab.is_none() && self.pg.peek.is_some() && {
            let hover = ui.input(|i| i.pointer.hover_pos());
            resp.hovered() && hover.and_then(|p| crate::curl::corner_zone(&sheets, p)) == self.pg.peek
        };
        let peek_amount = ctx.animate_bool_with_time(resp.id.with("curl-peek"), peeking, 0.15);
        if peek_amount == 0.0 && !peeking {
            self.pg.peek = None;
        }

        // Input: wheel and edge clicks turn pages, the centre toggles the controls.
        let held = self.pg.grab.as_ref().is_some_and(|g| g.holds());
        if resp.hovered() && !held {
            let (lines, zoom, now) = ui.input(|i| (crate::input::wheel_lines(i), i.zoom_delta(), i.time));
            if zoom != 1.0 {
                events.font_delta = self.font_zoom.feed(zoom);
            } else {
                self.pg.turn += self.wheel.feed(&lines, now);
            }
        }
        if !held {
            match self.pointer_input(ui, &resp, rect, settings, 0.25, true, &mut events) {
                Some(Tap::Prev) => self.pg.turn -= 1,
                Some(Tap::Next) => self.pg.turn += 1,
                Some(Tap::Toggle) => events.toggle_controls = true,
                None => {}
            }
        }
        if self.pg.turn != 0 && !held {
            let start = (self.pg.section, self.pg.page - self.pg.page % step);
            let forward = self.pg.turn > 0;
            let mut moved = false;
            for _ in 0..self.pg.turn.unsigned_abs() {
                let from = (self.pg.section, self.pg.page - self.pg.page % step);
                if self.step_page(forward, step, st, &ctx) {
                    moved = true;
                    if curl_on {
                        // Each turn sends off its own leaf.
                        self.pg.flips.turn(from, (self.pg.section, self.pg.page), forward);
                    }
                }
            }
            self.pg.turn = 0;
            if moved && settings.app.page_turn == PageTurn::Slide {
                let now = ui.input(|i| i.time);
                self.pg.slide = Some((start.0, start.1, if forward { 1.0 } else { -1.0 }, now));
            }
        }
        if !curl_on {
            self.pg.flips.clear();
        }

        // Current place for position(), progress and the status bar.
        let pages = self.section_pages(self.pg.section, st, &ctx);
        self.pg.page = self.pg.page.min(pages.len().saturating_sub(1));
        self.pg.page -= self.pg.page % step;
        self.pg.count = pages.len();
        let first = pages[self.pg.page].first().copied().unwrap_or(Slice { block: self.pg.sections[self.pg.section], y0: 0.0, y1: 0.0 });
        self.block = first.block;
        self.offset = first.y0;
        let h = self.h(first.block, st, &ctx);
        self.frac = (first.y0 / h.max(1.0)).clamp(0.0, 1.0);

        // Paint, sliding from the previous spread when a page was just turned.
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::BG);
        let now = ui.input(|i| i.time);
        let (sec, page) = (self.pg.section, self.pg.page);
        self.painted.clear();

        // Leaves in flight after quick turns.
        if curl_on && self.pg.flips.tick(now, (sec, page)) {
            let spreads = self.pg.flips.spreads();
            let leaves: Vec<(egui::Pos2, bool)> =self.pg.flips.progress().into_iter().map(|s| (crate::curl::auto_point(&sheets, s), false)).collect();
            // Paint the spread being shown last, so hit-testing matches it.
            let mut prims: Vec<Option<Vec<egui::epaint::ClippedPrimitive>>> = vec![None; spreads.len()];
            for (i, &(s, p)) in spreads.iter().enumerate().filter(|(_, sp)| **sp != (sec, page)) {
                prims[i] = Some(crate::curl::capture(&ctx, rect, |pa| self.paint_spread(pa, rect, 0.0, s, p, two, sheet_w, st, &ctx)));
            }
            self.painted.clear();
            let here = crate::curl::capture(&ctx, rect, |pa| self.paint_spread(pa, rect, 0.0, sec, page, two, sheet_w, st, &ctx));
            let refs: Vec<&[egui::epaint::ClippedPrimitive]> = prims.iter().map(|p| p.as_deref().unwrap_or(&here)).collect();
            crate::curl::paint_stack(&painter, rect, &refs, &leaves, &sheets, st.bg);
            ctx.request_repaint();
            return events;
        }

        // A page held by the mouse (or its corner lifted under the pointer).
        let held = match &self.pg.grab {
            Some(g) if g.active() => g.target.map(|t| (g.forward, g.top, g.p, t)),
            _ if !curl_on => None,
            _ => match (crate::curl::frozen_drag(&sheets), self.pg.peek) {
                (Some(p), _) => self.neighbor(true, step, st, &ctx).map(|t| (true, false, p, t)),
                (None, Some((forward, top))) if peek_amount > 0.0 => {
                    self.neighbor(forward, step, st, &ctx).map(|t| (forward, top, crate::curl::peek_point(&sheets, forward, top, peek_amount), t))
                }
                _ => None,
            },
        };
        if let Some((forward, top, p, (ts, tp))) = held {
            let other = crate::curl::capture(&ctx, rect, |pa| self.paint_spread(pa, rect, 0.0, ts, tp, two, sheet_w, st, &ctx));
            self.painted.clear();
            let here = crate::curl::capture(&ctx, rect, |pa| self.paint_spread(pa, rect, 0.0, sec, page, two, sheet_w, st, &ctx));
            if forward {
                crate::curl::paint_at(&painter, rect, &here, &other, &sheets, p, top, st.bg);
            } else {
                crate::curl::paint_at(&painter, rect, &other, &here, &sheets, p, top, st.bg);
            }
            return events;
        }

        match self.pg.slide {
            Some((fs, fp, dir, t0)) if now - t0 < SLIDE_SECS => {
                let t = ((now - t0) / SLIDE_SECS) as f32;
                let e = 1.0 - (1.0 - t).powi(3);
                let w = rect.width();
                self.paint_spread(&painter, rect, -dir * e * w, fs, fp, two, sheet_w, st, &ctx);
                self.paint_spread(&painter, rect, dir * (1.0 - e) * w, sec, page, two, sheet_w, st, &ctx);
                ctx.request_repaint();
            }
            _ => {
                self.pg.slide = None;
                self.paint_spread(&painter, rect, 0.0, sec, page, two, sheet_w, st, &ctx);
            }
        }
        events
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_spread(&mut self, painter: &egui::Painter, rect: Rect, x_off: f32, sec: usize, page: usize, two: bool, sheet_w: f32, st: &Style, ctx: &egui::Context) {
        let pages = self.section_pages(sec, st, ctx);
        let c = rect.center().x + x_off;
        let sheets: Vec<(Rect, usize)> = sheet_rects(rect, c, two, sheet_w).into_iter().zip(page..).collect();
        for (sheet, p) in &sheets {
            painter.rect_filled(*sheet, 0.0, st.bg);
            let Some(slices) = pages.get(*p) else { continue };
            let col_left = sheet.center().x - st.col_w / 2.0;
            let mut y = sheet.top() + PAGE_TOP;
            for s in slices {
                let hgt = s.y1 - s.y0;
                let clip = Rect::from_min_max(pos2(sheet.left(), y), pos2(sheet.right(), y + hgt)).intersect(rect);
                let pa = painter.with_clip_rect(clip);
                self.paint_block(s.block, &pa, col_left, sheet.center().x, y - s.y0, st, ctx);
                y += hgt;
            }
        }
        if two {
            // The spine between the two pages.
            let x = c;
            painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, st.fg.gamma_multiply(0.12)));
        }
    }
}

/// Page sheets of a spread centred at `c`: one, or two meeting at the spine.
fn sheet_rects(rect: Rect, c: f32, two: bool, sheet_w: f32) -> Vec<Rect> {
    if two {
        vec![
            Rect::from_min_size(pos2(c - sheet_w, rect.top()), vec2(sheet_w, rect.height())),
            Rect::from_min_size(pos2(c, rect.top()), vec2(sheet_w, rect.height())),
        ]
    } else {
        vec![Rect::from_center_size(pos2(c, rect.center().y), vec2(sheet_w, rect.height()))]
    }
}

/// The part of `sel` inside block `i` (whose text has `len` chars), as a char range.
fn sel_range_in_block(sel: &TextSel, i: usize, len: usize) -> Option<Range<usize>> {
    if sel.is_empty() {
        return None;
    }
    let (a, b) = sel.ordered();
    if i < a.block || i > b.block {
        return None;
    }
    let from = if i == a.block { a.ch } else { 0 };
    let to = if i == b.block { b.ch } else { len };
    (from < to).then_some(from.min(len)..to.min(len))
}

/// Paints selection rectangles behind the selected characters, row by row.
fn paint_selection(painter: &egui::Painter, galley: &Galley, origin: egui::Pos2, range: Range<usize>, color: Color32) {
    let mut base = 0usize;
    for pr in &galley.rows {
        let glyphs = &pr.row.glyphs;
        let end = base + glyphs.len();
        let a = range.start.max(base);
        let b = range.end.min(end);
        if a < b {
            let g0 = &glyphs[a - base];
            let g1 = &glyphs[b - 1 - base];
            let x0 = pr.pos.x + g0.pos.x;
            let x1 = pr.pos.x + g1.pos.x + g1.advance_width;
            let r = Rect::from_min_max(origin + vec2(x0, pr.pos.y), origin + vec2(x1, pr.pos.y + pr.row.size.y));
            painter.rect_filled(r, 2.0, color);
        }
        base = end + usize::from(pr.ends_with_newline);
    }
}

/// Re-builds `job` so that the word spaces of every full row are widened to
/// fill the line. Letters keep their normal spacing.
fn justify_spaces(job: &LayoutJob, galley: &Galley, wrap: f32) -> Option<LayoutJob> {
    let mut extra: HashMap<usize, f32> = HashMap::new();
    let mut base = 0usize;
    let n = galley.rows.len();
    for (ri, pr) in galley.rows.iter().enumerate() {
        let glyphs = &pr.row.glyphs;
        if ri + 1 < n && !pr.ends_with_newline {
            let first = glyphs.iter().position(|g| !g.chr.is_whitespace());
            let last = glyphs.iter().rposition(|g| !g.chr.is_whitespace());
            if let (Some(first), Some(last)) = (first, last) {
                let used = pr.pos.x + glyphs[last].pos.x + glyphs[last].advance_width;
                let slack = wrap - used - 0.5;
                let spaces: Vec<usize> = (first..last).filter(|&i| glyphs[i].chr == ' ').collect();
                if !spaces.is_empty() && slack > 0.5 && slack < wrap * 0.4 {
                    let per = slack / spaces.len() as f32;
                    for i in spaces {
                        extra.insert(base + i, per);
                    }
                }
            }
        }
        base += glyphs.len() + usize::from(pr.ends_with_newline);
    }
    if extra.is_empty() {
        return None;
    }
    // Widen each chosen space by starting the following word as a new section
    // whose `leading_space` is the extra width (egui adds leading space exactly,
    // while letter spacing would also widen the letters).
    let mut out = LayoutJob { text: String::new(), sections: Vec::new(), ..job.clone() };
    // egui's wrap test includes the trailing space; allow more than a space but
    // less than a space plus the shortest word, so no row gains or loses a word.
    let size = job.sections.first().map(|s| s.format.font_id.size).unwrap_or(16.0);
    out.wrap.max_width = wrap + size * 0.5;
    let mut ci = 0usize;
    let mut carry = 0.0f32;
    for sec in &job.sections {
        let text = &job.text[sec.byte_range.start.0..sec.byte_range.end.0];
        let mut leading = sec.leading_space + carry;
        carry = 0.0;
        let mut run = String::new();
        for c in text.chars() {
            if carry > 0.0 {
                // `c` starts the word after a widened space.
                if !run.is_empty() {
                    out.append(&run, leading, sec.format.clone());
                    run.clear();
                }
                leading = carry;
                carry = 0.0;
            }
            run.push(c);
            if let Some(per) = extra.get(&ci) {
                carry = *per;
            }
            ci += 1;
        }
        if !run.is_empty() {
            out.append(&run, leading, sec.format.clone());
        }
    }
    Some(out)
}

/// Splits small-caps text into runs: `(true, "ERE")` for lowercase letters
/// set as small capitals, `(false, ...)` for everything else.
fn small_caps_runs(text: &str) -> Vec<(bool, String)> {
    let mut runs: Vec<(bool, String)> = Vec::new();
    for c in text.chars() {
        let mut upper = c.to_uppercase();
        let (small, c) = match (c.is_lowercase(), upper.next(), upper.next()) {
            (true, Some(u), None) => (true, u),
            _ => (false, c),
        };
        match runs.last_mut() {
            Some((s, run)) if *s == small => run.push(c),
            _ => runs.push((small, c.to_string())),
        }
    }
    runs
}

fn char_to_byte_range(text: &str, r: Range<usize>) -> Option<Range<usize>> {
    let mut start = None;
    for (ci, (bi, _)) in text.char_indices().enumerate() {
        if ci == r.start {
            start = Some(bi);
        }
        if ci == r.end {
            return start.map(|s| s..bi);
        }
    }
    start.map(|s| s..text.len())
}

fn highlight(job: &mut LayoutJob, range: Range<usize>, bg: Color32) {
    use egui::text::ByteIndex as B;
    let mut out = Vec::with_capacity(job.sections.len() + 2);
    for sec in job.sections.drain(..) {
        let r = sec.byte_range.start.0..sec.byte_range.end.0;
        if r.end <= range.start || r.start >= range.end {
            out.push(sec);
            continue;
        }
        let mut first = true;
        if r.start < range.start {
            out.push(LayoutSection { byte_range: B(r.start)..B(range.start), ..sec.clone() });
            first = false;
        }
        let mut mid = sec.clone();
        mid.byte_range = B(r.start.max(range.start))..B(r.end.min(range.end));
        mid.format.background = bg;
        if !first {
            mid.leading_space = 0.0;
        }
        out.push(mid);
        if r.end > range.end {
            let mut after = sec.clone();
            after.byte_range = B(range.end)..B(r.end);
            after.leading_space = 0.0;
            out.push(after);
        }
    }
    job.sections = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn justified_rows_reach_the_edge_without_rewrapping() {
        let ctx = egui::Context::default();
        let wrap = 300.0;
        let text = "Так говорила в июле 1805 года известная Анна Павловна Шерер, фрейлина и приближенная императрицы Марии Феодоровны, встречая важного и чиновного князя Василия.";
        let mut job = LayoutJob::default();
        job.wrap.max_width = wrap;
        job.append(text, 20.0, TextFormat::simple(FontId::proportional(16.0), Color32::WHITE));
        let mut out = None;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let g1 = ui.fonts_mut(|f| f.layout_job(job.clone()));
            let j = justify_spaces(&job, &g1, wrap).expect("something to justify");
            let g2 = ui.fonts_mut(|f| f.layout_job(j));
            out = Some((g1, g2));
        });
        output.textures_delta.clear();
        let (g1, g2) = out.unwrap();
        assert_eq!(g1.rows.len(), g2.rows.len(), "justification must not re-wrap");
        for (a, b) in g1.rows.iter().zip(g2.rows.iter()) {
            assert_eq!(a.row.glyphs.len(), b.row.glyphs.len());
        }
        for pr in &g2.rows[..g2.rows.len() - 1] {
            let last = pr.row.glyphs.iter().rposition(|g| !g.chr.is_whitespace()).unwrap();
            let right = pr.pos.x + pr.row.glyphs[last].pos.x + pr.row.glyphs[last].advance_width;
            assert!((right - wrap).abs() < 1.5, "row ends at {right}, expected {wrap}");
        }
    }

    fn paged_book(paragraphs: usize) -> TextBook {
        use crate::book::{Span, SpanStyle, TocEntry};
        let mut blocks = Vec::new();
        let mut toc = Vec::new();
        for i in 0..paragraphs {
            if i % 40 == 0 {
                toc.push(TocEntry { title: format!("Chapter {}", i / 40 + 1), level: 0, target: blocks.len() });
                blocks.push(Block::Text { kind: BlockKind::Heading(2), spans: vec![Span { text: format!("Chapter {}", i / 40 + 1), style: SpanStyle::default() }] });
            }
            let text = "It is a truth universally acknowledged, that a single man in possession of a good fortune, must be in want of a wife. ".repeat(1 + i % 4);
            blocks.push(Block::Text { kind: BlockKind::Paragraph, spans: vec![Span { text, style: SpanStyle::default() }] });
        }
        TextBook { title: "t".into(), blocks, toc, ..Default::default() }
    }

    #[test]
    fn pages_cover_every_line_once() {
        let ctx = egui::Context::default();
        let mut view = TextView::new(paged_book(120), Position::default());
        let mut settings = Settings::default();
        settings.text.layout = crate::config::ViewLayout::Pages;
        settings.text.font = String::new();
        let input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 700.0))),
            ..Default::default()
        };
        for _ in 0..2 {
            let mut out = ctx.run_ui(input(), |ui| {
                crate::fonts::FontManager::new().install(ui.ctx(), "");
                view.ui(ui, &settings, false, false);
            });
            out.textures_delta.clear();
        }
        let mut out = ctx.run_ui(input(), |ui| {
            let rect = ui.max_rect();
            let st = view.style(&settings, rect, false, false);
            let ctx = ui.ctx().clone();
            let mut prev: Option<Slice> = None;
            for sec in 0..view.pg.sections.len() {
                let pages = view.section_pages(sec, &st, &ctx);
                assert!(!pages.is_empty());
                for page in pages.iter() {
                    let used: f32 = page.iter().map(|s| s.y1 - s.y0).sum();
                    assert!(used <= view.view_h - PAGE_TOP - PAGE_BOTTOM + 1.0, "page overflows: {used}");
                    for s in page {
                        assert!(s.y1 > s.y0);
                        if let Some(p) = prev {
                            assert!(s.block > p.block || (s.block == p.block && (s.y0 - p.y1).abs() < 0.6), "gap or overlap between {p:?} and {s:?}");
                        }
                        prev = Some(*s);
                    }
                }
            }
            assert_eq!(prev.unwrap().block, view.n() - 1);
        });
        out.textures_delta.clear();
    }

    #[test]
    fn selection_hits_painted_text_and_copies_it() {
        let ctx = egui::Context::default();
        let mut view = TextView::new(paged_book(10), Position::default());
        let mut settings = Settings::default();
        settings.text.font = String::new();
        settings.text.layout = crate::config::ViewLayout::Scroll;
        let input = || egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 700.0))), ..Default::default() };
        for _ in 0..3 {
            let mut out = ctx.run_ui(input(), |ui| {
                crate::fonts::FontManager::new().install(ui.ctx(), "");
                view.ui(ui, &settings, false, false);
            });
            out.textures_delta.clear();
        }
        // The first paragraph after the heading: hitting its top-left corner gives char 0.
        let e = view.painted.iter().find(|e| e.block == 1).expect("paragraph painted");
        let p = view.hit(e.origin + vec2(1.0, 2.0), true).expect("hit");
        assert_eq!(p, TextPos { block: 1, ch: 0 });
        assert!(view.hit(e.origin - vec2(400.0, 0.0), true).is_none(), "margins are not text");
        view.selection = Some(TextSel { anchor: TextPos { block: 1, ch: 0 }, cursor: TextPos { block: 2, ch: 5 } });
        let text = view.selected_text().unwrap();
        assert!(text.starts_with("It is a truth"));
        assert!(text.ends_with("
It is"), "{text:?}");
        view.select_word(TextPos { block: 1, ch: 9 });
        assert_eq!(view.selected_text().as_deref(), Some("truth"));
    }

    #[test]
    fn visual_mode_selects_with_motions() {
        let ctx = egui::Context::default();
        let mut view = TextView::new(paged_book(10), Position::default());
        let mut settings = Settings::default();
        settings.text.font = String::new();
        settings.text.layout = crate::config::ViewLayout::Scroll;
        let input = || egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 700.0))), ..Default::default() };
        let frame = |view: &mut TextView| {
            let mut out = ctx.run_ui(input(), |ui| {
                crate::fonts::FontManager::new().install(ui.ctx(), "");
                view.ui(ui, &settings, false, false);
            });
            out.textures_delta.clear();
        };
        frame(&mut view);
        frame(&mut view);
        view.start_visual(false);
        frame(&mut view);
        // The caret starts on the first text on screen: the heading "Chapter 1".
        assert_eq!(view.selected_text().as_deref(), Some("C"));
        view.move_caret(CaretMove::ParaFwd, 1);
        view.move_caret(CaretMove::WordFwd, 3);
        frame(&mut view);
        let t = view.selected_text().unwrap();
        assert!(t.starts_with("Chapter 1
It is a t"), "{t:?}");
        view.move_caret(CaretMove::Swap, 1);
        view.move_caret(CaretMove::Right, 2);
        frame(&mut view);
        assert!(view.selected_text().unwrap().starts_with("apter 1"));
        view.end_visual();
        assert!(view.selected_text().is_none() && !view.in_visual());
    }

    #[test]
    fn char_ranges_map_to_bytes() {
        assert_eq!(char_to_byte_range("aéb", 1..2), Some(1..3));
        assert_eq!(char_to_byte_range("aéb", 2..3), Some(3..4));
    }
}
