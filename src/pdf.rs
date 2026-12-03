//! PDF support: a background thread parses the document and renders pages on
//! request with hayro (a pure-Rust PDF renderer), and extracts each page's
//! text layer for search and selection; [`PdfView`] lays pages out.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use egui::{Color32, ColorImage, Rect, Sense, Stroke, TextureHandle, TextureOptions, Vec2, pos2, vec2};
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache, InterpreterSettings,
    SoftMask, interpret_page,
};
use hayro::hayro_syntax::object::{Array, Dict, ObjectIdentifier, String as PdfString};
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::kurbo::{self, Affine, BezPath, Point};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};

use crate::book::TocEntry;
use crate::config::{PageTurn, Settings, ZoomMode};
use crate::filters::PdfFilter;
use crate::keys::{Action, CaretMove};
use crate::library::Position;
use crate::theme;

const PT_TO_SCREEN: f32 = 96.0 / 72.0;
/// Pan values that show the top / bottom of a page taller than the view
/// (clamped to its scroll range when drawn).
const TOP: Vec2 = Vec2::new(0.0, f32::NEG_INFINITY);
const BOTTOM: Vec2 = Vec2::new(0.0, f32::INFINITY);
const MAX_TEXTURE_PX: u32 = 8192;

pub struct DocInfo {
    pub page_sizes: Vec<[f32; 2]>,
    pub toc: Vec<TocEntry>,
    pub title: Option<String>,
    pub author: Option<String>,
}

/// One character of a page's text layer. `r` is its box in PDF points, origin
/// top-left; generated characters (spaces, line breaks) may have an empty box.
#[derive(Clone, Copy, Debug)]
pub struct PdfChar {
    pub c: char,
    pub r: [f32; 4],
}

impl PdfChar {
    fn has_box(&self) -> bool {
        self.r[2] > self.r[0] && self.r[3] > self.r[1]
    }
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub page: usize,
    /// Rectangles in PDF points, origin top-left: [x0, y0, x1, y1].
    pub rects: Vec<[f32; 4]>,
}

enum Req {
    Open { id: u64, path: PathBuf, reply: Sender<Result<DocInfo, String>> },
    Render { id: u64, page: usize, width_px: u32, filter: PdfFilter, generation: u64, visible: (usize, usize) },
    Search { id: u64, query: String, generation: u64 },
    Close { id: u64 },
    Text { id: u64, page: usize },
    /// Render page 1 (unfiltered) as the library cover thumbnail.
    Cover { id: u64, out: PathBuf },
}

pub enum Resp {
    Rendered { id: u64, page: usize, width_px: u32, generation: u64, image: ColorImage },
    Skipped { id: u64, page: usize, width_px: u32 },
    SearchDone { id: u64, generation: u64, hits: Vec<SearchHit> },
    Error { id: u64, msg: String },
    Text { id: u64, page: usize, chars: Vec<PdfChar> },
}

impl Resp {
    pub fn doc_id(&self) -> u64 {
        match self {
            Resp::Rendered { id, .. } | Resp::Skipped { id, .. } | Resp::SearchDone { id, .. } | Resp::Error { id, .. } | Resp::Text { id, .. } => *id,
        }
    }
}

pub struct PdfService {
    tx: Sender<Req>,
    rx: Receiver<Resp>,
    next_id: u64,
}

impl PdfService {
    pub fn start(ctx: egui::Context) -> Self {
        let (tx, worker_rx) = channel();
        let (worker_tx, rx) = channel();
        std::thread::Builder::new()
            .name("pdf".into())
            .spawn(move || worker(worker_rx, worker_tx, ctx))
            .expect("cannot spawn PDF thread");
        Self { tx, rx, next_id: 1 }
    }

    pub fn open(&mut self, path: &Path) -> Result<(u64, DocInfo), String> {
        let id = self.next_id;
        self.next_id += 1;
        let (reply, wait) = channel();
        self.tx
            .send(Req::Open { id, path: path.to_path_buf(), reply })
            .map_err(|_| "the PDF engine stopped".to_string())?;
        let info = wait
            .recv_timeout(Duration::from_secs(60))
            .map_err(|_| "the PDF engine did not answer".to_string())??;
        Ok((id, info))
    }

    pub fn make_cover(&self, id: u64, out: PathBuf) {
        let _ = self.tx.send(Req::Cover { id, out });
    }

    pub fn close(&self, id: u64) {
        let _ = self.tx.send(Req::Close { id });
    }

    fn send(&self, req: Req) {
        let _ = self.tx.send(req);
    }

    pub fn poll(&self) -> Vec<Resp> {
        self.rx.try_iter().collect()
    }
}

/// An open fixed-layout document: a PDF, or a DjVu scan shown the same way.
enum Doc {
    Pdf(Pdf),
    Djvu(crate::djvu::Djvu),
}

impl Doc {
    fn open(path: &Path) -> Result<Doc, String> {
        let data = std::fs::read(path).map_err(|e| format!("cannot read file: {e}"))?;
        if crate::djvu::is_djvu(&data) {
            return crate::djvu::Djvu::open(&data).map(Doc::Djvu);
        }
        Pdf::new(data).map(Doc::Pdf).map_err(|e| match e {
            LoadPdfError::Decryption(_) => "this PDF is password protected".to_string(),
            _ => "cannot open PDF: the file is damaged or not a PDF".to_string(),
        })
    }

    fn info(&self) -> DocInfo {
        match self {
            Doc::Pdf(pdf) => doc_info(pdf),
            Doc::Djvu(d) => d.info(),
        }
    }

    fn render(&self, page: usize, width_px: u32, settings: &InterpreterSettings) -> Option<(usize, usize, Vec<u8>)> {
        match self {
            Doc::Pdf(pdf) => render_page(pdf, page, width_px, settings),
            Doc::Djvu(d) => d.render(page, width_px, MAX_TEXTURE_PX),
        }
    }

    fn page_count(&self) -> usize {
        match self {
            Doc::Pdf(pdf) => pdf.pages().len(),
            Doc::Djvu(d) => d.page_count(),
        }
    }

    fn chars(&self, page: usize, settings: &InterpreterSettings) -> Vec<PdfChar> {
        match self {
            Doc::Pdf(pdf) => pdf.pages().get(page).map(|p| page_chars(p, settings)).unwrap_or_default(),
            Doc::Djvu(d) => d.page_chars(page),
        }
    }
}

fn worker(rx: Receiver<Req>, tx: Sender<Resp>, ctx: egui::Context) {
    let settings = InterpreterSettings::default();
    let mut doc: Option<(u64, Doc)> = None;
    let mut queue: VecDeque<Req> = VecDeque::new();

    loop {
        if queue.is_empty() {
            match rx.recv() {
                Ok(r) => queue.push_back(r),
                Err(_) => return,
            }
        }
        queue.extend(rx.try_iter());

        // The most recent visible range wins: renders far outside it are dropped.
        let latest_visible = queue.iter().rev().find_map(|r| match r {
            Req::Render { id, visible, .. } => Some((*id, *visible)),
            _ => None,
        });

        let Some(req) = queue.pop_front() else { continue };
        match req {
            Req::Open { id, path, reply } => {
                doc = None;
                match Doc::open(&path) {
                    Ok(d) => {
                        let info = d.info();
                        doc = Some((id, d));
                        let _ = reply.send(Ok(info));
                    }
                    Err(e) => {
                        let _ = reply.send(Err(e));
                    }
                }
            }
            Req::Close { id } => {
                if doc.as_ref().is_some_and(|(d, _)| *d == id) {
                    doc = None;
                }
            }
            Req::Render { id, page, width_px, filter, generation, .. } => {
                let Some((doc_id, pdf)) = doc.as_ref().filter(|(d, _)| *d == id) else { continue };
                if let Some((vid, (first, last))) = latest_visible {
                    if vid == *doc_id && (page + 1 < first || page > last + 1) {
                        let _ = tx.send(Resp::Skipped { id, page, width_px });
                        continue;
                    }
                }
                match pdf.render(page, width_px, &settings) {
                    Some((w, h, mut rgba)) => {
                        filter.apply(&mut rgba);
                        let image = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                        let _ = tx.send(Resp::Rendered { id, page, width_px, generation, image });
                    }
                    None => {
                        let _ = tx.send(Resp::Error { id, msg: format!("page {}: cannot render", page + 1) });
                        let _ = tx.send(Resp::Skipped { id, page, width_px });
                    }
                }
                ctx.request_repaint();
            }
            Req::Cover { id, out } => {
                let Some((_, pdf)) = doc.as_ref().filter(|(d, _)| *d == id) else { continue };
                let result = pdf
                    .render(0, crate::covers::WIDTH, &settings)
                    .ok_or_else(|| "cannot render page 1".to_string())
                    .and_then(|(w, h, rgba)| crate::covers::save_rgba(&rgba, w as u32, h as u32, &out));
                if let Err(e) = result {
                    log::warn!("cannot make PDF cover: {e}");
                }
            }
            Req::Text { id, page } => {
                let Some((_, pdf)) = doc.as_ref().filter(|(d, _)| *d == id) else { continue };
                let chars = pdf.chars(page, &settings);
                let _ = tx.send(Resp::Text { id, page, chars });
                ctx.request_repaint();
            }
            Req::Search { id, query, generation } => {
                let Some((_, pdf)) = doc.as_ref().filter(|(d, _)| *d == id) else { continue };
                let hits = search(pdf, &query, &settings);
                let _ = tx.send(Resp::SearchDone { id, generation, hits });
                ctx.request_repaint();
            }
        }
    }
}

/// Text from the document info dictionary or an outline title: UTF-16BE
/// with a byte-order mark, UTF-8 with one, or PDFDocEncoding (Latin-1 for
/// the printable range).
fn pdf_text(bytes: &[u8]) -> String {
    let s = if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        String::from_utf8_lossy(rest).into_owned()
    } else {
        bytes.iter().map(|&b| b as char).collect()
    };
    s.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_owned()
}

fn doc_info(pdf: &Pdf) -> DocInfo {
    let pages = pdf.pages();
    let page_sizes = pages
        .iter()
        .map(|p| {
            let (w, h) = p.render_dimensions();
            [w.max(1.0), h.max(1.0)]
        })
        .collect();
    let meta = pdf.metadata();
    let text = |b: &Option<Box<[u8]>>| b.as_deref().map(pdf_text).filter(|s| !s.is_empty());
    DocInfo { page_sizes, toc: outline(pdf), title: text(&meta.title), author: text(&meta.author) }
}

/// The document outline (bookmarks) as contents entries.
fn outline(pdf: &Pdf) -> Vec<TocEntry> {
    let xref = pdf.xref();
    let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else { return Vec::new() };
    let page_index: HashMap<ObjectIdentifier, usize> =
        pdf.pages().iter().enumerate().filter_map(|(i, p)| p.raw().obj_id().map(|id| (id, i))).collect();
    let mut toc = Vec::new();
    let Some(first) = catalog.get::<Dict<'_>>("Outlines").and_then(|o| o.get::<Dict<'_>>("First")) else { return toc };

    fn walk(item: Dict<'_>, level: usize, catalog: &Dict<'_>, pages: &HashMap<ObjectIdentifier, usize>, toc: &mut Vec<TocEntry>, seen: &mut HashSet<ObjectIdentifier>) {
        let mut cur = Some(item);
        while let Some(it) = cur {
            if toc.len() > 20_000 || it.obj_id().is_some_and(|id| !seen.insert(id)) {
                return;
            }
            let title = it.get::<PdfString<'_>>("Title").map(|s| pdf_text(s.as_bytes())).unwrap_or_default();
            let dest = it.get::<Dict<'_>>("A").filter(|a| a.get::<hayro::hayro_syntax::object::Name<'_>>("S").is_some_and(|s| s.as_str() == "GoTo"));
            let page = match dest {
                Some(action) => dest_page(&action, "D", catalog, pages),
                None => dest_page(&it, "Dest", catalog, pages),
            };
            if let Some(page) = page {
                toc.push(TocEntry { title, level, target: page });
            }
            if level < 12 {
                if let Some(child) = it.get::<Dict<'_>>("First") {
                    walk(child, level + 1, catalog, pages, toc, seen);
                }
            }
            cur = it.get::<Dict<'_>>("Next");
        }
    }
    walk(first, 0, &catalog, &page_index, &mut toc, &mut HashSet::new());
    toc
}

/// The page a destination (`key` in `dict`) points at: an explicit
/// `[page /XYZ ...]` array, or a name looked up in the catalog's `/Dests` or
/// `/Names /Dests` tree.
fn dest_page(dict: &Dict<'_>, key: &str, catalog: &Dict<'_>, pages: &HashMap<ObjectIdentifier, usize>) -> Option<usize> {
    let from_array = |a: &Array<'_>| a.raw_iter().next().and_then(|first| first.as_obj_ref()).and_then(|r| pages.get(&ObjectIdentifier::from(r)).copied());
    if let Some(a) = dict.get::<Array<'_>>(key) {
        return from_array(&a);
    }
    let name: Vec<u8> = if let Some(n) = dict.get::<hayro::hayro_syntax::object::Name<'_>>(key) {
        n.as_str().as_bytes().to_vec()
    } else {
        dict.get::<PdfString<'_>>(key)?.as_bytes().to_vec()
    };
    fn resolve<'a>(d: &Dict<'a>, name: &str) -> Option<Array<'a>> {
        d.get::<Array<'a>>(name).or_else(|| d.get::<Dict<'a>>(name)?.get::<Array<'a>>("D"))
    }
    if let (Some(d), Ok(n)) = (catalog.get::<Dict<'_>>("Dests"), std::str::from_utf8(&name)) {
        if let Some(a) = resolve(&d, n) {
            return from_array(&a);
        }
    }
    let tree = catalog.get::<Dict<'_>>("Names")?.get::<Dict<'_>>("Dests")?;
    let found = name_tree_lookup(&tree, &name, 0)?;
    from_array(&found)
}

/// Finds `name` in a PDF name tree; values are destination arrays or
/// dictionaries with a `/D` array.
fn name_tree_lookup<'a>(node: &Dict<'a>, name: &[u8], depth: usize) -> Option<Array<'a>> {
    if depth > 32 {
        return None;
    }
    use hayro::hayro_syntax::object::Object;
    if let Some(names) = node.get::<Array<'a>>("Names") {
        // [key1 value1 key2 value2 ...]; values may be arrays or dicts with /D.
        let items: Vec<Object<'a>> = names.iter::<Object<'a>>().collect();
        for pair in items.chunks_exact(2) {
            if let Object::String(key) = &pair[0] {
                if key.as_bytes() == name {
                    return match &pair[1] {
                        Object::Array(a) => Some(a.clone()),
                        Object::Dict(d) => d.get::<Array<'a>>("D"),
                        _ => None,
                    };
                }
            }
        }
    }
    let kids = node.get::<Array<'a>>("Kids")?;
    kids.iter::<Dict<'a>>().find_map(|kid| name_tree_lookup(&kid, name, depth + 1))
}

/// Renders a page `width_px` wide (at most `MAX_TEXTURE_PX` tall) on white,
/// returning straight RGBA.
fn render_page(pdf: &Pdf, page: usize, width_px: u32, settings: &InterpreterSettings) -> Option<(usize, usize, Vec<u8>)> {
    let pages = pdf.pages();
    let p = pages.get(page)?;
    let (w, h) = p.render_dimensions();
    let mut scale = width_px as f32 / w.max(1.0);
    if h * scale > MAX_TEXTURE_PX as f32 {
        scale = MAX_TEXTURE_PX as f32 / h.max(1.0);
    }
    let cache = RenderCache::new();
    let pixmap = hayro::render(
        p,
        &cache,
        settings,
        &RenderSettings::default(),
        &PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE },
    );
    // The background is opaque, so premultiplied and straight RGBA are equal.
    Some((pixmap.width() as usize, pixmap.height() as usize, pixmap.data_as_u8_slice().to_vec()))
}

/// Collects a page's text with character boxes (PDF points, origin top-left),
/// inserting spaces and line breaks where the glyph positions call for them.
struct TextCollector {
    chars: Vec<PdfChar>,
    /// Baseline and right edge of the last glyph, and its em height.
    last: Option<(Point, f64, f64)>,
}

impl TextCollector {
    fn push_glyph(&mut self, text: &str, transform: Affine, advance: f64) {
        // Glyph space is 1000 units per em; use the em box from descender to ascender.
        let corners = [(0.0, -200.0), (advance, -200.0), (advance, 800.0), (0.0, 800.0)].map(|(x, y)| transform * Point::new(x, y));
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for c in corners {
            x0 = x0.min(c.x);
            y0 = y0.min(c.y);
            x1 = x1.max(c.x);
            y1 = y1.max(c.y);
        }
        let origin = transform * Point::ORIGIN;
        let em = (y1 - y0).max(0.1);
        if let Some((prev, prev_right, prev_em)) = self.last {
            let line_gap = (origin.y - prev.y).abs() > 0.5 * em.max(prev_em) || origin.x + 0.5 * em < prev.x - 2.0 * prev_em;
            if line_gap {
                if self.chars.last().is_some_and(|c| c.c != '\n') {
                    self.chars.push(PdfChar { c: '\n', r: [0.0; 4] });
                }
            } else if x0 - prev_right > 0.15 * em && self.chars.last().is_some_and(|c| !c.c.is_whitespace()) {
                self.chars.push(PdfChar { c: ' ', r: [0.0; 4] });
            }
        }
        let mut cs = text.chars();
        if let Some(first) = cs.next() {
            self.chars.push(PdfChar { c: first, r: [x0 as f32, y0 as f32, x1 as f32, y1 as f32] });
            // Ligatures and other multi-character glyphs share the glyph's box.
            for c in cs {
                self.chars.push(PdfChar { c, r: [x0 as f32, y0 as f32, x1 as f32, y1 as f32] });
            }
        }
        self.last = Some((origin, x1, em));
    }
}

impl<'a> Device<'a> for TextCollector {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        // Invisible text (OCR layers of scanned PDFs) counts too.
        for g in run.glyphs() {
            let text = match g.as_unicode() {
                Some(hayro::hayro_interpret::hayro_cmap::BfString::Char(c)) => c.to_string(),
                Some(hayro::hayro_interpret::hayro_cmap::BfString::String(s)) => s,
                None => continue,
            };
            let advance = match &**g {
                Glyph::Outline(o) => o.advance_width(),
                Glyph::Type3(t) => t.advance_width(),
            }
            .filter(|a| a.is_finite() && *a > 0.0)
            .unwrap_or(500.0) as f64;
            self.push_glyph(&text, props.transform * g.transform(), advance);
        }
    }
}

fn page_chars(page: &Page<'_>, settings: &InterpreterSettings) -> Vec<PdfChar> {
    let cache = InterpreterCache::new();
    let transform = page.initial_transform(true).to_kurbo();
    let (w, h) = page.render_dimensions();
    let bbox = kurbo::Rect::new(0.0, 0.0, w as f64, h as f64);
    let mut ctx = Context::new(transform, bbox, &cache, page.xref(), settings.clone());
    let mut collector = TextCollector { chars: Vec::new(), last: None };
    interpret_page(page, &mut ctx, &mut collector);
    collector.chars
}

fn is_newline(c: char) -> bool {
    c == '\n' || c == '\r'
}

/// The line holding char `i`, as [start, end) without its line break.
fn line_bounds(chars: &[PdfChar], i: usize) -> (usize, usize) {
    let len = chars.len();
    let mut a = i.min(len);
    while a > 0 && !is_newline(chars[a - 1].c) {
        a -= 1;
    }
    let mut b = i.min(len);
    while b < len && !is_newline(chars[b].c) {
        b += 1;
    }
    (a, b)
}

fn next_line_start(chars: &[PdfChar], i: usize) -> Option<usize> {
    let mut j = line_bounds(chars, i).1;
    while j < chars.len() && is_newline(chars[j].c) {
        j += 1;
    }
    (j < chars.len()).then_some(j)
}

fn prev_line_start(chars: &[PdfChar], i: usize) -> Option<usize> {
    let mut j = line_bounds(chars, i).0;
    if j == 0 {
        return None;
    }
    while j > 0 && is_newline(chars[j - 1].c) {
        j -= 1;
    }
    if j == 0 {
        return None;
    }
    Some(line_bounds(chars, j - 1).0)
}

fn char_x(chars: &[PdfChar], i: usize) -> f32 {
    chars[..=i.min(chars.len() - 1)].iter().rev().find(|c| c.has_box()).map(|c| c.r[0]).unwrap_or(0.0)
}

/// The char of the line starting at `start` closest to `x`.
fn closest_in_line(chars: &[PdfChar], start: usize, x: f32) -> usize {
    let (a, b) = line_bounds(chars, start);
    (a..b)
        .filter(|&i| chars[i].has_box())
        .min_by(|&i, &j| {
            let d = |k: usize| ((chars[k].r[0] + chars[k].r[2]) / 2.0 - x).abs();
            d(i).total_cmp(&d(j))
        })
        .unwrap_or(a)
}

/// Case-insensitive search over the pages' text layers; line breaks match
/// spaces. Each hit's boxes are merged per line.
fn search(doc: &Doc, query: &str, settings: &InterpreterSettings) -> Vec<SearchHit> {
    let fold = |c: char| if c == '\n' { ' ' } else { c.to_lowercase().next().unwrap_or(c) };
    let needle: Vec<char> = query.chars().map(fold).collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for i in 0..doc.page_count() {
        let chars = doc.chars(i, settings);
        let hay: Vec<char> = chars.iter().map(|c| fold(c.c)).collect();
        let mut start = 0;
        while start + needle.len() <= hay.len() {
            if hay[start..start + needle.len()] == needle[..] {
                let mut rects: Vec<[f32; 4]> = Vec::new();
                for ch in chars[start..start + needle.len()].iter().filter(|c| c.has_box()) {
                    match rects.last_mut() {
                        // Same line: widen the box.
                        Some(r) if (ch.r[1] - r[1]).abs() < 0.5 * (r[3] - r[1]) => {
                            r[0] = r[0].min(ch.r[0]);
                            r[2] = r[2].max(ch.r[2]);
                            r[1] = r[1].min(ch.r[1]);
                            r[3] = r[3].max(ch.r[3]);
                        }
                        _ => rects.push(ch.r),
                    }
                }
                if !rects.is_empty() {
                    hits.push(SearchHit { page: i, rects });
                    if hits.len() >= 5000 {
                        return hits;
                    }
                }
                start += needle.len();
            } else {
                start += 1;
            }
        }
    }
    hits
}

// ---------------------------------------------------------------------------

struct PageTexture {
    tex: TextureHandle,
    width_px: u32,
    generation: u64,
}

#[derive(Default)]
struct Layout {
    key: Option<(u32, u32, u64, u32)>,
    scale: f32,
    tops: Vec<f32>,
    sizes: Vec<Vec2>,
    total_h: f32,
    max_w: f32,
}

pub struct PdfSearch {
    pub query: String,
    pub hits: Vec<SearchHit>,
    pub current: Option<usize>,
    pub running: bool,
    generation: u64,
    forward: bool,
}

pub struct PdfView {
    pub id: u64,
    pub info: DocInfo,
    pub zoom: ZoomMode,
    scroll: Vec2,
    textures: HashMap<usize, PageTexture>,
    pending: HashSet<(usize, u32)>,
    filter: PdfFilter,
    generation: u64,
    layout: Layout,
    anchor: Option<Position>,
    view: Vec2,
    pub search: Option<PdfSearch>,
    search_gen: u64,
    pub current_page: usize,
    pub errors: Vec<String>,
    /// Keyboard scrolling still to animate.
    anim: Vec2,
    smooth: bool,
    // Paged mode.
    paged: bool,
    two: bool,
    page_zoom: ZoomMode,
    page_scale: f32,
    pan: Vec2,
    turn: i32,
    wheel: crate::input::WheelPager,
    /// When the wheel last turned a page: its smooth scrolling should not
    /// then move the new page.
    wheel_turned_at: f64,
    /// The next backward turn shows the page's bottom (scrolling up into it).
    back_to_bottom: bool,
    /// A page of the most common size, to decide on one or two pages per
    /// spread for the whole document.
    typical_page: Option<usize>,
    slide: Option<(usize, f32, f64)>,
    /// A page held by the mouse (page-curl mode); the target is the spread start.
    grab: Option<crate::curl::Grab<usize>>,
    /// Corner under the mouse, lifted a little: (forward, top).
    peek: Option<(bool, bool)>,
    /// Page rects of the spread drawn last frame (for grabbing).
    sheets: Vec<Rect>,
    /// Page-curl turns in flight, by spread start.
    flips: crate::curl::Flips<usize>,
    // Text layer and selection.
    text: HashMap<usize, std::sync::Arc<Vec<PdfChar>>>,
    text_requested: HashSet<usize>,
    painted: Vec<(usize, Rect, f32)>,
    /// (page, char index) at both ends.
    pub selection: Option<((usize, usize), (usize, usize))>,
    selecting: bool,
    panning: bool,
    pending_tap: Option<(egui::Pos2, f64)>,
    /// Touch: a flicked scroll still gliding.
    fling: crate::input::Fling,
    /// Touch: how far the current drag has gone (egui forgets it when the finger lifts).
    swipe: Vec2,
    /// Touch: the word a long press selected, where the finger was, and
    /// whether it has moved off since (then it extends the selection).
    touch_word: Option<crate::input::TouchWord<(usize, usize)>>,
    /// False while the window is being moved or resized (see `App::block_pointer`).
    pub input_enabled: bool,
    /// Keyboard selection: (anchor, caret, remembered x for up/down), as (page, char).
    visual: Option<((usize, usize), (usize, usize), Option<f32>)>,
    visual_start: Option<bool>,
    visual_moves: Vec<(CaretMove, usize)>,
    view_rect: Rect,
}

pub struct ViewEvents {
    pub toggle_controls: bool,
    pub search: Option<String>,
}

enum Tap {
    Prev,
    Next,
    Toggle,
}

impl PdfView {
    pub fn new(id: u64, info: DocInfo, zoom: ZoomMode, position: Position) -> Self {
        Self {
            id,
            info,
            zoom,
            scroll: Vec2::ZERO,
            textures: HashMap::new(),
            pending: HashSet::new(),
            filter: PdfFilter::day(),
            generation: 0,
            layout: Layout::default(),
            anchor: Some(position),
            view: Vec2::ZERO,
            search: None,
            search_gen: 0,
            current_page: position.index,
            errors: Vec::new(),
            anim: Vec2::ZERO,
            smooth: true,
            paged: false,
            two: false,
            page_zoom: ZoomMode::FitPage,
            page_scale: 1.0,
            pan: TOP,
            turn: 0,
            wheel: Default::default(),
            wheel_turned_at: f64::NEG_INFINITY,
            back_to_bottom: false,
            typical_page: None,
            slide: None,
            grab: None,
            peek: None,
            sheets: Vec::new(),
            flips: Default::default(),
            text: HashMap::new(),
            text_requested: HashSet::new(),
            painted: Vec::new(),
            selection: None,
            selecting: false,
            panning: false,
            pending_tap: None,
            fling: Default::default(),
            swipe: Vec2::ZERO,
            touch_word: None,
            input_enabled: true,
            visual: None,
            visual_start: None,
            visual_moves: Vec::new(),
            view_rect: Rect::NOTHING,
        }
    }

    pub fn page_count(&self) -> usize {
        self.info.page_sizes.len()
    }

    fn page_at(&self, y: f32) -> usize {
        let tops = &self.layout.tops;
        if tops.is_empty() {
            return 0;
        }
        match tops.binary_search_by(|t| t.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Less)) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
        .min(tops.len() - 1)
    }

    pub fn position(&self) -> Position {
        if let Some(a) = self.anchor {
            return a;
        }
        if self.paged {
            return Position { index: self.current_page, frac: 0.0 };
        }
        let p = self.page_at(self.scroll.y);
        let (top, h) = (self.layout.tops.get(p).copied().unwrap_or(0.0), self.layout.sizes.get(p).map(|s| s.y).unwrap_or(1.0));
        Position { index: p, frac: ((self.scroll.y - top) / h.max(1.0)).clamp(0.0, 1.0) }
    }

    pub fn set_position(&mut self, pos: Position) {
        self.anchor = Some(Position { index: pos.index.min(self.page_count().saturating_sub(1)), frac: pos.frac });
        self.anim = Vec2::ZERO;
    }

    pub fn progress(&self) -> f32 {
        let n = self.page_count().max(1);
        if n == 1 {
            return 0.0;
        }
        let p = self.position();
        ((p.index as f32 + p.frac) / (n - 1) as f32).clamp(0.0, 1.0)
    }

    pub fn location(&self) -> String {
        format!("p. {} of {}", self.current_page + 1, self.page_count())
    }

    pub fn goto_page(&mut self, page: usize) {
        self.set_position(Position { index: page, frac: 0.0 });
    }

    pub fn seek_fraction(&mut self, f: f32) {
        let n = self.page_count();
        let x = f.clamp(0.0, 1.0) * n.saturating_sub(1) as f32;
        self.set_position(Position { index: x.floor() as usize, frac: x.fract() });
    }

    pub fn set_zoom(&mut self, zoom: ZoomMode) {
        let pos = self.position();
        self.zoom = match zoom {
            ZoomMode::Custom(z) => ZoomMode::Custom(z.clamp(0.25, 5.0)),
            z => z,
        };
        self.anchor = Some(pos);
    }

    fn effective_zoom(&self) -> f32 {
        self.layout.scale / PT_TO_SCREEN
    }

    pub fn zoom_label(&self) -> String {
        let z = if self.paged { self.page_scale / PT_TO_SCREEN } else { self.effective_zoom() };
        format!("{:.0}%", z * 100.0)
    }

    /// See [`crate::textview::TextView::set_initial_layout`].
    pub fn set_initial_layout(&mut self, paged: bool) {
        self.paged = paged;
    }

    /// The zoom mode in effect (paged mode keeps its own, fit-page by default).
    pub fn active_zoom(&self) -> ZoomMode {
        if self.paged { self.page_zoom } else { self.zoom }
    }

    /// Pages shown in paged mode (first, last), for the status bar.
    pub fn shown_pages(&self) -> Option<(usize, usize)> {
        self.paged.then(|| {
            let p = self.spread_pages(self.current_page);
            (p[0], *p.last().unwrap())
        })
    }

    fn zoom_by(&mut self, factor: f32) {
        let z = self.effective_zoom() * factor;
        self.set_zoom(ZoomMode::Custom(z));
    }

    /// The current chapter in the outline (index into `info.toc`).
    pub fn current_toc(&self) -> Option<usize> {
        let page = self.current_page;
        self.info.toc.iter().enumerate().filter(|(_, e)| e.target <= page).map(|(i, _)| i).last()
    }

    pub fn handle(&mut self, action: Action, n: usize, step: f32) -> bool {
        let n_f = n as f32;
        let view_h = self.view.y.max(100.0);
        if self.paged {
            let z = self.page_scale / PT_TO_SCREEN;
            match action {
                Action::ScrollDown | Action::ScrollRight | Action::PageDown | Action::HalfPageDown => self.turn += n as i32,
                Action::ScrollUp | Action::ScrollLeft | Action::PageUp | Action::HalfPageUp => self.turn -= n as i32,
                Action::ZoomIn => self.page_zoom = ZoomMode::Custom((z * 1.15f32.powi(n as i32)).min(5.0)),
                Action::ZoomOut => self.page_zoom = ZoomMode::Custom((z / 1.15f32.powi(n as i32)).max(0.25)),
                Action::ZoomReset => self.page_zoom = ZoomMode::Custom(1.0),
                Action::FitWidth => self.page_zoom = ZoomMode::FitWidth,
                Action::FitPage => self.page_zoom = ZoomMode::FitPage,
                _ => return self.handle_jump(action),
            }
            self.pan = TOP;
            return true;
        }
        match action {
            Action::ScrollDown => self.anim.y += step * n_f,
            Action::ScrollUp => self.anim.y -= step * n_f,
            Action::ScrollLeft => self.anim.x -= step * n_f,
            Action::ScrollRight => self.anim.x += step * n_f,
            Action::HalfPageDown => self.anim.y += view_h * 0.5 * n_f,
            Action::HalfPageUp => self.anim.y -= view_h * 0.5 * n_f,
            Action::PageDown | Action::PageUp => {
                // Scroll to the top of the next / previous page (animated).
                if let Some(a) = self.anchor.take() {
                    self.apply_anchor(a);
                }
                let target_y = self.scroll.y + self.anim.y;
                let cur = self.page_at(target_y + 1.0);
                let target = if action == Action::PageDown {
                    (cur + n).min(self.page_count().saturating_sub(1))
                } else {
                    let top = self.layout.tops.get(cur).copied().unwrap_or(0.0);
                    let back = if target_y - top > 12.0 { n - 1 } else { n };
                    cur.saturating_sub(back)
                };
                if let Some(top) = self.layout.tops.get(target) {
                    let gap = if target > 0 { 8.0 } else { 0.0 };
                    self.anim.y = top - gap - self.scroll.y;
                } else {
                    self.goto_page(target);
                }
            }
            Action::ZoomIn => {
                for _ in 0..n {
                    self.zoom_by(1.15);
                }
            }
            Action::ZoomOut => {
                for _ in 0..n {
                    self.zoom_by(1.0 / 1.15);
                }
            }
            Action::ZoomReset => self.set_zoom(ZoomMode::Custom(1.0)),
            Action::FitWidth => self.set_zoom(ZoomMode::FitWidth),
            Action::FitPage => self.set_zoom(ZoomMode::FitPage),
            _ => return self.handle_jump(action),
        }
        true
    }

    fn handle_jump(&mut self, action: Action) -> bool {
        match action {
            Action::Top => self.goto_page(0),
            Action::Bottom => self.set_position(Position { index: self.page_count().saturating_sub(1), frac: 1.0 }),
            Action::Goto(p) => self.goto_page(p.saturating_sub(1)),
            Action::NextChapter => {
                let cur = self.current_page;
                if let Some(e) = self.info.toc.iter().find(|e| e.target > cur) {
                    let t = e.target;
                    self.goto_page(t);
                }
            }
            Action::PrevChapter => {
                let cur = self.current_page;
                if let Some(e) = self.info.toc.iter().rev().find(|e| e.target < cur) {
                    let t = e.target;
                    self.goto_page(t);
                }
            }
            _ => return false,
        }
        true
    }

    fn scroll_by(&mut self, d: Vec2) {
        if let Some(a) = self.anchor.take() {
            self.apply_anchor(a);
        }
        self.scroll += d;
        self.clamp_scroll();
    }

    fn clamp_scroll(&mut self) {
        let max_y = (self.layout.total_h - self.view.y).max(0.0);
        let max_x = ((self.layout.max_w + 32.0) - self.view.x).max(0.0) / 2.0;
        self.scroll.y = self.scroll.y.clamp(0.0, max_y);
        self.scroll.x = self.scroll.x.clamp(-max_x, max_x);
    }

    fn apply_anchor(&mut self, a: Position) {
        if self.layout.tops.is_empty() {
            return;
        }
        let i = a.index.min(self.layout.tops.len() - 1);
        let gap = if a.frac == 0.0 && i > 0 { 8.0 } else { 0.0 };
        self.scroll.y = self.layout.tops[i] + self.layout.sizes[i].y * a.frac - gap;
        self.clamp_scroll();
    }

    fn relayout(&mut self, view: Vec2, gap: f32) {
        let zoom_key = match self.zoom {
            ZoomMode::FitWidth => 0,
            ZoomMode::FitPage => 1,
            ZoomMode::Custom(z) => (z * 10_000.0) as u64 + 2,
        };
        let key = (view.x.round() as u32, view.y.round() as u32, zoom_key, gap.round() as u32);
        if self.layout.key == Some(key) {
            return;
        }
        let pos = if self.layout.key.is_some() { Some(self.position()) } else { None };
        let max_w_pt = self.info.page_sizes.iter().map(|s| s[0]).fold(1.0, f32::max);
        let max_h_pt = self.info.page_sizes.iter().map(|s| s[1]).fold(1.0, f32::max);
        let margin = 24.0;
        let fit_w = ((view.x - 2.0 * margin).max(100.0)) / max_w_pt;
        let scale = match self.zoom {
            ZoomMode::FitWidth => fit_w,
            ZoomMode::FitPage => fit_w.min((view.y - 2.0 * gap).max(100.0) / max_h_pt),
            ZoomMode::Custom(z) => z * PT_TO_SCREEN,
        };
        let mut tops = Vec::with_capacity(self.page_count());
        let mut sizes = Vec::with_capacity(self.page_count());
        let mut y = gap;
        let mut max_w: f32 = 0.0;
        for s in &self.info.page_sizes {
            let size = vec2(s[0] * scale, s[1] * scale).round();
            tops.push(y);
            sizes.push(size);
            y += size.y + gap;
            max_w = max_w.max(size.x);
        }
        self.layout = Layout { key: Some(key), scale, tops, sizes, total_h: y, max_w };
        if self.anchor.is_none() {
            self.anchor = pos;
        }
    }

    pub fn start_search(&mut self, query: &str, forward: bool, service: &PdfService) {
        if query.is_empty() {
            self.search = None;
            return;
        }
        if let Some(s) = &mut self.search {
            if s.query == query && !s.running {
                s.forward = forward;
                self.step_search(forward);
                return;
            }
        }
        self.search_gen += 1;
        self.search = Some(PdfSearch { query: query.to_owned(), hits: Vec::new(), current: None, running: true, generation: self.search_gen, forward });
        service.send(Req::Search { id: self.id, query: query.to_owned(), generation: self.search_gen });
    }

    /// `n` / `N`: next match in the original search direction (or reverse).
    pub fn step_search(&mut self, same_direction: bool) {
        let page = self.current_page;
        let Some(s) = &mut self.search else { return };
        if s.hits.is_empty() {
            return;
        }
        let forward = s.forward == same_direction;
        let next = match s.current {
            Some(c) if forward => (c + 1) % s.hits.len(),
            Some(c) => (c + s.hits.len() - 1) % s.hits.len(),
            None if forward => s.hits.iter().position(|h| h.page >= page).unwrap_or(0),
            None => s.hits.iter().rposition(|h| h.page <= page).unwrap_or(s.hits.len() - 1),
        };
        s.current = Some(next);
        let hit = s.hits[next].clone();
        self.reveal_hit(&hit);
    }

    fn reveal_hit(&mut self, hit: &SearchHit) {
        let Some(h) = self.info.page_sizes.get(hit.page).map(|s| s[1]) else { return };
        let y = hit.rects.first().map(|r| r[1]).unwrap_or(0.0);
        let frac = ((y / h) - 0.15).max(0.0);
        self.set_position(Position { index: hit.page, frac });
    }

    pub fn search_status(&self) -> Option<String> {
        let s = self.search.as_ref()?;
        Some(if s.running {
            format!("searching “{}”…", s.query)
        } else if s.hits.is_empty() {
            format!("“{}” not found", s.query)
        } else {
            format!("“{}” {} of {}", s.query, s.current.map(|c| c + 1).unwrap_or(0), s.hits.len())
        })
    }

    pub fn on_response(&mut self, resp: Resp, ctx: &egui::Context) {
        match resp {
            Resp::Rendered { page, width_px, generation, image, .. } => {
                self.pending.remove(&(page, width_px));
                if generation != self.generation {
                    return;
                }
                let tex = ctx.load_texture(format!("pdf-{}-{page}", self.id), image, TextureOptions::LINEAR);
                self.textures.insert(page, PageTexture { tex, width_px, generation });
            }
            Resp::Skipped { page, width_px, .. } => {
                self.pending.remove(&(page, width_px));
            }
            Resp::SearchDone { generation, hits, .. } => {
                if let Some(s) = &mut self.search {
                    if s.generation == generation {
                        s.hits = hits;
                        s.running = false;
                        let fwd = s.forward;
                        s.forward = fwd;
                        self.step_search(true);
                    }
                }
            }
            Resp::Error { msg, .. } => self.errors.push(msg),
            Resp::Text { page, chars, .. } => {
                self.text.insert(page, std::sync::Arc::new(chars));
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, service: &PdfService, settings: &Settings) -> ViewEvents {
        let mut events = ViewEvents { toggle_controls: false, search: None };
        let filter = settings.pdf_filter();
        if filter != self.filter {
            self.filter = filter;
            self.generation += 1;
            self.pending.clear();
        }

        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        self.view = rect.size();
        self.smooth = settings.app.smooth_scroll;
        let paged = settings.pdf.layout == crate::config::ViewLayout::Pages;
        if paged != self.paged {
            let pos = self.position();
            self.paged = paged;
            self.anchor = Some(Position { index: pos.index, frac: if paged { 0.0 } else { pos.frac } });
            self.slide = None;
            self.anim = Vec2::ZERO;
        }
        if paged {
            return self.ui_paged(ui, rect, resp, service, settings, events);
        }
        self.relayout(rect.size(), settings.pdf.page_gap);
        if let Some(a) = self.anchor.take() {
            self.apply_anchor(a);
        }
        if self.anim != Vec2::ZERO {
            let mv = if !self.smooth || self.anim.length() < 0.5 {
                self.anim
            } else {
                let dt = ui.input(|i| i.stable_dt).clamp(0.001, 0.05);
                self.anim * (1.0 - (-dt * 18.0).exp())
            };
            let before = self.scroll;
            self.scroll_by(mv);
            self.anim -= mv;
            if self.scroll == before {
                self.anim = Vec2::ZERO;
            }
            ui.ctx().request_repaint();
        }

        // Mouse: wheel scrolls, Ctrl+wheel zooms, drag pans, click toggles controls.
        if resp.hovered() || resp.dragged() {
            let (delta, zoom) = ui.input(|i| (i.smooth_scroll_delta * settings.app.wheel_speed, i.zoom_delta()));
            if zoom != 1.0 {
                self.zoom_by(zoom);
                if let Some(a) = self.anchor.take() {
                    self.relayout(rect.size(), settings.pdf.page_gap);
                    self.apply_anchor(a);
                }
            } else if delta != Vec2::ZERO {
                self.scroll_by(-delta);
            }
        }
        self.view_rect = rect;
        self.process_visual(service);
        let glide = self.fling.step(ui.ctx());
        if glide != Vec2::ZERO {
            self.scroll_by(-glide);
        }
        if let Some(pan) = self.pointer_input(ui, &resp, rect, settings, 0.2, false, &mut events) {
            match pan {
                Ok(d) => self.scroll_by(-d),
                Err(Tap::Prev) => {
                    self.handle(Action::PageUp, 1, 0.0);
                }
                Err(Tap::Next) => {
                    self.handle(Action::PageDown, 1, 0.0);
                }
                Err(Tap::Toggle) => events.toggle_controls = true,
            }
        }
        self.painted.clear();

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::BG);
        if self.layout.tops.is_empty() {
            return events;
        }

        let ppp = ui.ctx().pixels_per_point();
        let first = self.page_at(self.scroll.y);
        let mut last = first;
        while last + 1 < self.layout.tops.len() && self.layout.tops[last + 1] < self.scroll.y + rect.height() {
            last += 1;
        }
        self.current_page = self.page_at(self.scroll.y + rect.height() * 0.3);
        let scale = self.layout.scale;
        for page in first..=last {
            let size = self.layout.sizes[page];
            let x = rect.center().x - size.x / 2.0 - self.scroll.x;
            let y = rect.top() + self.layout.tops[page] - self.scroll.y;
            self.draw_page(&painter, service, page, Rect::from_min_size(pos2(x, y), size), scale, ppp, (first, last));
        }
        // Prefetch the next page.
        if last + 1 < self.page_count() {
            let want_px = ((self.layout.sizes[last + 1].x * ppp).round() as u32).clamp(16, MAX_TEXTURE_PX);
            self.request(service, last + 1, want_px, (first, last));
        }
        // Keep GPU memory bounded.
        self.textures.retain(|p, _| *p + 6 >= first && *p <= last + 6);
        events
    }

    fn request(&mut self, service: &PdfService, page: usize, want_px: u32, visible: (usize, usize)) {
        let have = self.textures.get(&page).is_some_and(|t| t.width_px == want_px && t.generation == self.generation);
        if !have && !self.pending.contains(&(page, want_px)) {
            self.pending.insert((page, want_px));
            service.send(Req::Render { id: self.id, page, width_px: want_px, filter: self.filter, generation: self.generation, visible });
        }
    }

    /// Draws one page (texture, or a placeholder while it renders) plus search highlights.
    #[allow(clippy::too_many_arguments)]
    fn draw_page(&mut self, painter: &egui::Painter, service: &PdfService, page: usize, page_rect: Rect, scale: f32, ppp: f32, visible: (usize, usize)) {
        painter.rect_filled(page_rect.translate(vec2(0.0, 3.0)).expand(1.0), 2.0, Color32::from_black_alpha(90));
        painter.rect_filled(page_rect, 0.0, theme::rgb(self.filter.page_color()));
        let want_px = ((page_rect.width() * ppp).round() as u32).clamp(16, MAX_TEXTURE_PX);
        if let Some(t) = self.textures.get(&page) {
            painter.image(t.tex.id(), page_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        self.request(service, page, want_px, visible);
        self.painted.push((page, page_rect, scale));
        if let (Some((_, caret, _)), Some(chars)) = (self.visual, self.text.get(&page)) {
            if caret.0 == page {
                // Caret: left edge of the character under it (or right edge of the one before).
                let boxed = chars.get(caret.1).filter(|c| c.has_box()).map(|c| (c.r, false)).or_else(|| {
                    chars[..caret.1.min(chars.len())].iter().rev().find(|c| c.has_box()).map(|c| (c.r, true))
                });
                if let Some((r, after)) = boxed {
                    let x = page_rect.left() + if after { r[2] } else { r[0] } * scale;
                    let (t, b) = (page_rect.top() + r[1] * scale, page_rect.top() + r[3] * scale);
                    painter.line_segment([pos2(x, t), pos2(x, b)], Stroke::new(2.0, Color32::from_rgb(90, 150, 255)));
                }
            }
        }
        if !self.text.contains_key(&page) && self.text_requested.insert(page) {
            service.send(Req::Text { id: self.id, page });
        }
        if let (Some(range), Some(chars)) = (self.sel_range_on(page), self.text.get(&page)) {
            // Merge each line's characters into one box: overlapping translucent boxes
            // would show darker seams.
            let color = Color32::from_rgba_unmultiplied(70, 130, 230, 90);
            let mut runs: Vec<[f32; 4]> = Vec::new();
            for ch in chars[range.start.min(chars.len())..range.end.min(chars.len())].iter().filter(|c| c.has_box()) {
                let r = ch.r;
                match runs.last_mut() {
                    Some(l) if (r[1] - l[1]).abs() < (l[3] - l[1]) * 0.5 && r[0] >= l[0] - 1.0 => {
                        l[1] = l[1].min(r[1]);
                        l[2] = l[2].max(r[2]);
                        l[3] = l[3].max(r[3]);
                    }
                    _ => runs.push(r),
                }
            }
            for r in runs {
                let rr = Rect::from_min_max(page_rect.min + vec2(r[0] * scale, r[1] * scale), page_rect.min + vec2(r[2] * scale, r[3] * scale));
                painter.rect_filled(rr, 1.0, color);
            }
        }
        if let Some(s) = &self.search {
            for (hi, hit) in s.hits.iter().enumerate().filter(|(_, h)| h.page == page) {
                let color = if s.current == Some(hi) {
                    Color32::from_rgba_unmultiplied(255, 200, 60, 110)
                } else {
                    Color32::from_rgba_unmultiplied(255, 220, 120, 60)
                };
                for r in &hit.rects {
                    let hr = Rect::from_min_max(page_rect.min + vec2(r[0] * scale, r[1] * scale), page_rect.min + vec2(r[2] * scale, r[3] * scale)).expand(1.5);
                    painter.rect_filled(hr, 2.0, color);
                }
            }
        }
    }

    // ----- text selection -------------------------------------------------

    fn ordered_sel(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, b) = self.selection?;
        (a != b).then(|| if a <= b { (a, b) } else { (b, a) })
    }

    /// Selected characters on `page` as an index range.
    fn sel_range_on(&self, page: usize) -> Option<std::ops::Range<usize>> {
        let (a, b) = self.ordered_sel()?;
        if page < a.0 || page > b.0 {
            return None;
        }
        let from = if page == a.0 { a.1 } else { 0 };
        let to = if page == b.0 { b.1 } else { usize::MAX };
        Some(from..to)
    }

    /// (page, char index) under `p`; with `exact` only when over a character.
    fn hit(&self, p: egui::Pos2, exact: bool) -> Option<(usize, usize)> {
        let (page, rect, scale) = *self
            .painted
            .iter()
            .min_by(|a, b| a.1.distance_to_pos(p).total_cmp(&b.1.distance_to_pos(p)))?;
        if exact && !rect.contains(p) {
            return None;
        }
        let chars = self.text.get(&page)?;
        let q = (p - rect.min) / scale;
        let mut best: Option<(f32, usize)> = None;
        for (i, c) in chars.iter().enumerate().filter(|(_, c)| c.has_box()) {
            let dx = if q.x < c.r[0] { c.r[0] - q.x } else if q.x > c.r[2] { q.x - c.r[2] } else { 0.0 };
            let dy = if q.y < c.r[1] { c.r[1] - q.y } else if q.y > c.r[3] { q.y - c.r[3] } else { 0.0 };
            let d = dx + dy * 3.0;
            if best.is_none_or(|(bd, _)| d < bd) {
                best = Some((d, i));
            }
        }
        let (d, i) = best?;
        if exact && d > 3.0 {
            return None;
        }
        // Past the middle of a character the selection includes it.
        let c = chars[i];
        let after = q.x > (c.r[0] + c.r[2]) / 2.0;
        Some((page, if exact { i } else { i + usize::from(after) }))
    }

    fn select_where(&mut self, at: (usize, usize), stop: impl Fn(char) -> bool) {
        let Some(chars) = self.text.get(&at.0) else { return };
        let mut a = at.1.min(chars.len());
        let mut b = a;
        while a > 0 && !stop(chars[a - 1].c) {
            a -= 1;
        }
        while b < chars.len() && !stop(chars[b].c) {
            b += 1;
        }
        self.selection = Some(((at.0, a), (at.0, b)));
    }

    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.ordered_sel()?;
        let mut out = String::new();
        for page in a.0..=b.0 {
            let Some(chars) = self.text.get(&page) else { continue };
            let from = if page == a.0 { a.1.min(chars.len()) } else { 0 };
            let to = if page == b.0 { b.1.min(chars.len()) } else { chars.len() };
            if page > a.0 && !out.ends_with('\n') {
                out.push('\n');
            }
            out.extend(chars[from..to.max(from)].iter().map(|c| c.c));
        }
        let out = out.replace("\r\n", "\n").replace('\r', "\n");
        (!out.trim().is_empty()).then_some(out)
    }

    /// Dev aid for screenshots: selects part of the first painted page's text.
    pub fn debug_select_first(&mut self) {
        if let Some(&(page, _, _)) = self.painted.first() {
            let n = self.text.get(&page).map(|t| t.len()).unwrap_or(0);
            if n > 10 {
                self.selection = Some(((page, 9), (page, n.min(260))));
            }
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

    /// Text of `page`, asking the worker for it when missing.
    fn page_text(&mut self, page: usize, service: &PdfService) -> Option<std::sync::Arc<Vec<PdfChar>>> {
        if page >= self.page_count() {
            return None;
        }
        if let Some(t) = self.text.get(&page) {
            return Some(t.clone());
        }
        if self.text_requested.insert(page) {
            service.send(Req::Text { id: self.id, page });
        }
        None
    }

    fn step_caret(&mut self, c: (usize, usize), m: CaretMove, x: &mut Option<f32>, service: &PdfService) -> (usize, usize) {
        let Some(chars) = self.page_text(c.0, service) else { return c };
        let len = chars.len();
        if len == 0 {
            return c;
        }
        let is_word = |ch: char| ch.is_alphanumeric() || matches!(ch, '\'' | '’' | '_');
        if !matches!(m, CaretMove::Up | CaretMove::Down | CaretMove::ParaFwd | CaretMove::ParaBack) {
            *x = None;
        }
        let i = c.1.min(len - 1);
        match m {
            CaretMove::Left if i > 0 => (c.0, i - 1),
            CaretMove::Right if i + 1 < len => (c.0, i + 1),
            CaretMove::Left => match c.0.checked_sub(1).and_then(|p| self.page_text(p, service).map(|t| (p, t))) {
                Some((p, t)) if !t.is_empty() => (p, t.len() - 1),
                _ => c,
            },
            CaretMove::Right => match self.page_text(c.0 + 1, service) {
                Some(t) if !t.is_empty() => (c.0 + 1, 0),
                _ => c,
            },
            CaretMove::WordFwd => {
                let mut j = i;
                while j < len && is_word(chars[j].c) {
                    j += 1;
                }
                while j < len && !is_word(chars[j].c) {
                    j += 1;
                }
                if j < len { (c.0, j) } else { self.step_caret((c.0, len - 1), CaretMove::Right, x, service) }
            }
            CaretMove::WordBack => {
                let mut j = i;
                while j > 0 && !is_word(chars[j - 1].c) {
                    j -= 1;
                }
                while j > 0 && is_word(chars[j - 1].c) {
                    j -= 1;
                }
                (c.0, j)
            }
            CaretMove::LineStart => (c.0, line_bounds(&chars, i).0),
            CaretMove::LineEnd => {
                let (a, b) = line_bounds(&chars, i);
                (c.0, b.saturating_sub(1).max(a))
            }
            CaretMove::Up | CaretMove::Down | CaretMove::ParaFwd | CaretMove::ParaBack => {
                let down = matches!(m, CaretMove::Down | CaretMove::ParaFwd);
                let lines = if matches!(m, CaretMove::ParaFwd | CaretMove::ParaBack) { 5 } else { 1 };
                let want_x = *x.get_or_insert_with(|| char_x(&chars, i));
                let mut cur = c;
                for _ in 0..lines {
                    let Some(t) = self.page_text(cur.0, service) else { break };
                    let target = if down { next_line_start(&t, cur.1) } else { prev_line_start(&t, cur.1) };
                    cur = match target {
                        Some(s) => (cur.0, closest_in_line(&t, s, want_x)),
                        None => {
                            let p = if down { cur.0 + 1 } else { match cur.0.checked_sub(1) { Some(p) => p, None => break } };
                            match self.page_text(p, service) {
                                Some(t2) if !t2.is_empty() => {
                                    let s = if down { 0 } else { line_bounds(&t2, t2.len() - 1).0 };
                                    (p, closest_in_line(&t2, s, want_x))
                                }
                                _ => break,
                            }
                        }
                    };
                }
                cur
            }
            CaretMove::Swap => c,
        }
    }

    fn process_visual(&mut self, service: &PdfService) {
        if let Some(line) = self.visual_start {
            // Start at the first text visible on screen.
            let view = self.view_rect;
            let Some(&(page, prect, scale)) = self.painted.iter().find(|(_, r, _)| r.intersects(view)) else { return };
            let Some(chars) = self.page_text(page, service) else { return };
            self.visual_start = None;
            let top = ((view.top() + 40.0 - prect.top()) / scale).max(0.0);
            let i = chars.iter().position(|c| c.has_box() && c.r[1] >= top).unwrap_or(0);
            let (a, b) = line_bounds(&chars, i);
            self.visual = Some(if line { ((page, a), (page, b.saturating_sub(1).max(a)), None) } else { ((page, i), (page, i), None) });
        }
        let Some((mut anchor, mut caret, mut x)) = self.visual else { return };
        let moves = std::mem::take(&mut self.visual_moves);
        for (m, n) in &moves {
            if *m == CaretMove::Swap {
                std::mem::swap(&mut anchor, &mut caret);
                x = None;
                continue;
            }
            for _ in 0..(*n).min(10_000) {
                caret = self.step_caret(caret, *m, &mut x, service);
            }
        }
        self.visual = Some((anchor, caret, x));
        let inc = |p: (usize, usize)| (p.0, p.1 + 1);
        self.selection = Some(if caret >= anchor { (anchor, inc(caret)) } else { (inc(anchor), caret) });
        if moves.is_empty() {
            return;
        }
        // Keep the caret on screen.
        let Some(r) = self.text.get(&caret.0).and_then(|t| t.get(caret.1)).map(|c| c.r) else { return };
        let on_screen = self.painted.iter().any(|(p, prect, scale)| {
            *p == caret.0 && self.view_rect.shrink2(vec2(0.0, 48.0)).contains(pos2(prect.center().x, prect.top() + (r[1] + r[3]) / 2.0 * scale))
        });
        if !on_screen {
            let h = self.info.page_sizes.get(caret.0).map(|s| s[1]).unwrap_or(1.0);
            let frac = if self.paged { 0.0 } else { (r[1] / h - 0.3 * self.view.y / (h * self.layout.scale.max(0.01))).max(0.0) };
            self.anchor = Some(Position { index: caret.0, frac });
        }
    }

    pub fn selection_summary(&self, touch: bool) -> Option<String> {
        if self.in_visual() {
            let words = self.selected_text().map(|t| t.split_whitespace().count()).unwrap_or(0);
            return Some(format!("-- VISUAL --   {words} words · h j k l w b 0 $ move · y copies · Esc ends"));
        }
        let words = self.selected_text()?.split_whitespace().count();
        let hint = if touch { "" } else { " · Ctrl+C copies" };
        Some(if words == 1 { format!("1 word selected{hint}") } else { format!("{words} words selected{hint}") })
    }

    /// Drag on text selects, drag elsewhere (or with the middle button) pans;
    /// double-click selects a word, triple-click a line, a click turns pages or
    /// shows the controls. Returns a pan delta or a tap.
    #[allow(clippy::too_many_arguments)]
    fn pointer_input(&mut self, ui: &egui::Ui, resp: &egui::Response, rect: Rect, settings: &Settings, edge: f32, swipe: bool, events: &mut ViewEvents) -> Option<Result<Vec2, Tap>> {
        use egui::PointerButton::{Middle, Primary};
        if !self.input_enabled {
            self.selecting = false;
            self.panning = false;
            self.pending_tap = None;
            return None;
        }
        if crate::input::touch_mode(ui.ctx()) {
            return self.touch_input(ui, resp, rect, settings, edge, swipe, events);
        }
        let now = ui.input(|i| i.time);
        let mut out = None;
        if resp.drag_started_by(Primary) {
            let origin = ui.input(|i| i.pointer.press_origin());
            if let Some(p) = origin.and_then(|o| self.hit(o, true)) {
                self.selection = Some((p, p));
                self.selecting = true;
            } else {
                self.panning = true;
            }
            self.pending_tap = None;
        }
        if resp.dragged_by(Middle) || (self.panning && resp.dragged_by(Primary)) {
            out = Some(Ok(resp.drag_delta()));
        }
        if self.selecting {
            if let Some(pos) = resp.interact_pointer_pos() {
                if let (Some(p), Some(sel)) = (self.hit(pos, false), self.selection.as_mut()) {
                    sel.1 = p;
                }
                if pos.y < rect.top() + 24.0 {
                    out = Some(Ok(vec2(0.0, 14.0)));
                    ui.ctx().request_repaint();
                } else if pos.y > rect.bottom() - 24.0 {
                    out = Some(Ok(vec2(0.0, -14.0)));
                    ui.ctx().request_repaint();
                }
            }
        }
        if !resp.dragged() {
            self.selecting = false;
            self.panning = false;
        }
        let pointer = resp.interact_pointer_pos();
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
        if resp.triple_clicked() {
            if let Some(p) = pointer.and_then(|p| self.hit(p, true)) {
                self.select_where(p, |c| c == '\n' || c == '\r');
            }
            self.pending_tap = None;
        } else if resp.double_clicked() {
            if let Some(p) = pointer.and_then(|p| self.hit(p, true)) {
                self.select_where(p, |c| !(c.is_alphanumeric() || matches!(c, '\'' | '’' | '-' | '_')));
            }
            self.pending_tap = None;
        } else if resp.clicked() {
            if self.ordered_sel().is_some() {
                self.selection = None;
            } else if let Some(p) = pointer {
                self.selection = None;
                if self.hit(p, true).is_some() {
                    self.pending_tap = Some((p, now));
                } else {
                    out = Some(Err(classify(p)));
                }
            }
        }
        if let Some((p, t)) = self.pending_tap {
            if now - t > 0.3 {
                self.pending_tap = None;
                out = Some(Err(classify(p)));
            } else {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
            }
        }
        if let Some(h) = resp.hover_pos() {
            if self.selecting || self.hit(h, true).is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
            }
        }
        self.selection_menu(resp, events);
        out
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

    /// Touch: a drag pans (and flicks keep scrolling); with `swipe` (pages
    /// that fit the width) a sideways swipe turns the page instead. A tap
    /// acts at once; a long press selects a word, and the finger then moves
    /// the selection's end.
    #[allow(clippy::too_many_arguments)]
    fn touch_input(&mut self, ui: &egui::Ui, resp: &egui::Response, rect: Rect, settings: &Settings, edge: f32, swipe: bool, events: &mut ViewEvents) -> Option<Result<Vec2, Tap>> {
        use egui::PointerButton::Primary;
        let (pressed, down, latest, origin, velocity) =
            ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.latest_pos(), i.pointer.press_origin(), i.pointer.velocity()));
        if pressed && resp.hovered() {
            self.fling.stop();
            self.anim = Vec2::ZERO;
        }
        crate::input::wake_for_long_press(ui, resp);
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
        let mut out = None;
        self.panning = false;
        if resp.long_touched() {
            if let Some(p) = origin.and_then(|o| self.hit(o, true)) {
                self.select_where(p, |c| !(c.is_alphanumeric() || matches!(c, '\'' | '’' | '-' | '_')));
                self.selecting = true;
                self.touch_word = self.selection.zip(origin).map(|((a, b), o)| crate::input::TouchWord::new(a, b, o));
            }
        }
        if self.selecting {
            if let (Some(pos), true) = (latest, down) {
                let moved = self.touch_word.as_mut().is_some_and(|w| w.moved(pos));
                if let (true, Some(w), Some(p)) = (moved, self.touch_word, self.hit(pos, false)) {
                    self.selection = Some(w.extend(p));
                }
                if pos.y < rect.top() + 48.0 {
                    out = Some(Ok(vec2(0.0, 14.0)));
                } else if pos.y > rect.bottom() - 48.0 {
                    out = Some(Ok(vec2(0.0, -14.0)));
                }
                ui.ctx().request_repaint();
            } else {
                self.selecting = false;
            }
        } else if resp.dragged_by(Primary) && !swipe {
            out = Some(Ok(resp.drag_delta()));
        }
        if let Some(d) = resp.total_drag_delta() {
            self.swipe = d;
        }
        if resp.drag_stopped() && !self.selecting {
            let d = std::mem::take(&mut self.swipe);
            if swipe {
                if d.x.abs() > crate::input::SWIPE_MIN && d.x.abs() > 1.2 * d.y.abs() {
                    out = Some(Err(if d.x < 0.0 { Tap::Next } else { Tap::Prev }));
                }
            } else if !self.paged {
                self.fling.start(velocity);
            }
        }
        if resp.clicked() && !resp.long_touched() {
            if self.ordered_sel().is_some() {
                self.selection = None;
            } else if let Some(p) = resp.interact_pointer_pos() {
                out = Some(Err(classify(p)));
            }
        }
        self.pending_tap = None;
        self.selection_menu(resp, events);
        out
    }

    // ----- paged mode -----------------------------------------------------

    /// First page of the spread containing `p`: the cover stands alone, then 2-3, 4-5, ...
    fn spread_start(&self, p: usize) -> usize {
        if !self.two || p == 0 || p % 2 == 1 { p } else { p - 1 }
    }

    fn spread_pages(&self, start: usize) -> Vec<usize> {
        let n = self.page_count();
        if self.two && start > 0 && start + 1 < n { vec![start, start + 1] } else { vec![start.min(n.saturating_sub(1))] }
    }

    fn turn_page(&mut self, forward: bool) -> bool {
        let n = self.page_count();
        let start = self.spread_start(self.current_page);
        let width = self.spread_pages(start).len();
        let next = if forward {
            if start + width >= n {
                return false;
            }
            start + width
        } else {
            if start == 0 {
                return false;
            }
            self.spread_start(start - 1)
        };
        self.current_page = next;
        self.pan = TOP;
        true
    }

    /// Start of the spread one turn away, if it has the same page layout as
    /// the current one (the curl can't fold a lone cover into a pair).
    fn curl_neighbor(&mut self, forward: bool) -> Option<usize> {
        let (here, pan) = (self.current_page, self.pan);
        let moved = self.turn_page(forward);
        let there = self.current_page;
        (self.current_page, self.pan) = (here, pan);
        (moved && self.same_layout(here, there)).then_some(there)
    }

    /// Whether two spreads have the same number of pages, of about the same
    /// size. Scans differ by a few points from page to page; the curl still
    /// looks right for those.
    fn same_layout(&self, a: usize, b: usize) -> bool {
        let (a, b) = (self.spread_pages(a), self.spread_pages(b));
        let close = |p: f32, q: f32| (p - q).abs() <= 0.05 * p.max(q);
        a.len() == b.len()
            && a.iter().zip(&b).all(|(&x, &y)| {
                let (sx, sy) = (self.info.page_sizes[x], self.info.page_sizes[y]);
                close(sx[0], sy[0]) && close(sx[1], sy[1])
            })
    }

    /// The page with the median width and height (the cover and odd pages
    /// like fold-outs don't decide the layout).
    fn typical_page(&mut self) -> usize {
        let n = self.page_count();
        *self.typical_page.get_or_insert_with(|| {
            let mut idx: Vec<usize> = (1.min(n.saturating_sub(1))..n).collect();
            idx.sort_by(|&a, &b| {
                let (sa, sb) = (self.info.page_sizes[a], self.info.page_sizes[b]);
                (sa[0] * sa[1]).total_cmp(&(sb[0] * sb[1]))
            });
            idx.get(idx.len() / 2).copied().unwrap_or(0)
        })
    }

    fn spread_scale(&self, pages: &[usize], view: Vec2) -> f32 {
        let m = 16.0;
        let gap = 6.0 * (pages.len() as f32 - 1.0);
        let w: f32 = pages.iter().map(|&p| self.info.page_sizes[p][0]).sum::<f32>().max(1.0);
        let h = pages.iter().map(|&p| self.info.page_sizes[p][1]).fold(1.0, f32::max);
        let fit_w = (view.x - 2.0 * m - gap).max(50.0) / w;
        match self.page_zoom {
            ZoomMode::FitWidth => fit_w,
            ZoomMode::FitPage => fit_w.min((view.y - 2.0 * m).max(50.0) / h),
            ZoomMode::Custom(z) => z * PT_TO_SCREEN,
        }
    }

    /// Draws the spread starting at `start`, shifted by `x_off`; returns the
    /// page rects, left to right.
    #[allow(clippy::too_many_arguments)]
    fn draw_spread(&mut self, painter: &egui::Painter, service: &PdfService, rect: Rect, start: usize, x_off: f32, ppp: f32) -> Vec<Rect> {
        let pages = self.spread_pages(start);
        let scale = self.spread_scale(&pages, rect.size());
        let sizes: Vec<Vec2> = pages.iter().map(|&p| vec2(self.info.page_sizes[p][0], self.info.page_sizes[p][1]) * scale).collect();
        let gap = 6.0;
        let total = vec2(sizes.iter().map(|s| s.x).sum::<f32>() + gap * (sizes.len() as f32 - 1.0), sizes.iter().map(|s| s.y).fold(0.0, f32::max));
        // Pages larger than the view scroll within this range; TOP / BOTTOM
        // (infinite pan) land on its ends.
        let room = ((total - rect.size()) / 2.0 + vec2(16.0, 16.0)).max(Vec2::ZERO);
        let origin = rect.center() - total / 2.0 - self.pan.clamp(-room, room) + vec2(x_off, 0.0);
        let visible = (pages[0], *pages.last().unwrap());
        let mut x = origin.x;
        let mut rects = Vec::with_capacity(pages.len());
        for (i, &p) in pages.iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, origin.y + (total.y - sizes[i].y) / 2.0), sizes[i].round());
            self.draw_page(painter, service, p, r, scale, ppp, visible);
            rects.push(r);
            x += sizes[i].x + gap;
        }
        rects
    }

    fn ui_paged(&mut self, ui: &mut egui::Ui, rect: Rect, resp: egui::Response, service: &PdfService, settings: &Settings, mut events: ViewEvents) -> ViewEvents {
        let n = self.page_count();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme::BG);
        if n == 0 {
            return events;
        }
        // Two pages when that doesn't make them much smaller than one page alone.
        let two = settings.app.two_pages && n > 2 && {
            let p = self.typical_page();
            let single = self.spread_scale(&[p], rect.size());
            let pair = self.spread_scale(&[p, p], rect.size());
            pair >= single * 0.8
        };
        if two != self.two {
            self.two = two;
            self.slide = None;
        }
        if let Some(a) = self.anchor.take() {
            self.current_page = a.index.min(n - 1);
            self.pan = TOP;
        }
        self.current_page = self.spread_start(self.current_page.min(n - 1));

        // Input.
        let pages = self.spread_pages(self.current_page);
        let scale = self.spread_scale(&pages, rect.size());
        self.page_scale = scale;
        let content = vec2(
            pages.iter().map(|&p| self.info.page_sizes[p][0]).sum::<f32>() * scale,
            pages.iter().map(|&p| self.info.page_sizes[p][1]).fold(0.0, f32::max) * scale,
        );
        let room = ((content - rect.size()) / 2.0 + vec2(16.0, 16.0)).max(Vec2::ZERO);

        // Page curl: the outer edge strips can be grabbed and dragged.
        let curl_on = settings.app.page_turn == PageTurn::Curl;
        let sheets = std::mem::take(&mut self.sheets);
        if curl_on && !sheets.is_empty() {
            let ctx = ui.ctx().clone();
            let mut grab = self.grab.take();
            // Grabbing waits until quick turns have landed.
            let (hovered, enabled) = (resp.hovered() && self.flips.is_empty(), self.input_enabled && !self.selecting);
            // Touch: a swipe turns the page unless the page is zoomed wider than the view (then it pans).
            let swipe = crate::input::touch_mode(&ctx) && content.x <= rect.width() + 1.0;
            let event = crate::curl::update_grab(&ctx, &mut grab, &sheets, hovered, enabled, swipe, |f| self.curl_neighbor(f));
            self.grab = grab;
            match event {
                crate::curl::GrabEvent::Tap(forward) if settings.text.click_to_turn => self.turn += if forward { 1 } else { -1 },
                crate::curl::GrabEvent::Done(start) => {
                    self.current_page = start;
                    self.pan = TOP;
                }
                _ => {}
            }
            let hover = if hovered && self.grab.is_none() { ui.input(|i| i.pointer.hover_pos()) } else { None };
            match &self.grab {
                Some(g) if g.active() => {
                    self.slide = None;
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                Some(_) => {}
                None => {
                    if hover.and_then(|p| crate::curl::grab_zone(&sheets, p)).is_some() {
                        ctx.set_cursor_icon(egui::CursorIcon::Grab);
                    }
                    if let Some(c) = hover.and_then(|p| crate::curl::corner_zone(&sheets, p)) {
                        self.peek = Some(c);
                    }
                }
            }
        } else if !curl_on {
            self.grab = None;
        }
        let peeking = curl_on && self.grab.is_none() && self.peek.is_some() && resp.hovered() && {
            let hover = ui.input(|i| i.pointer.hover_pos());
            hover.and_then(|p| crate::curl::corner_zone(&sheets, p)) == self.peek
        };
        let peek_amount = ui.ctx().animate_bool_with_time(resp.id.with("curl-peek"), peeking, 0.15);
        if peek_amount == 0.0 && !peeking {
            self.peek = None;
        }
        let held = self.grab.as_ref().is_some_and(|g| g.holds());

        if (resp.hovered() || resp.dragged()) && !held {
            let (delta, lines, zoom, now) =
                ui.input(|i| (i.smooth_scroll_delta * settings.app.wheel_speed, crate::input::wheel_lines(i), i.zoom_delta(), i.time));
            if zoom != 1.0 {
                self.page_zoom = ZoomMode::Custom((scale * zoom / PT_TO_SCREEN).clamp(0.25, 5.0));
            } else if room.y > 0.0 {
                // A page taller than the view scrolls; at its bottom (or top)
                // the next notch turns the page.
                let dir: f32 = lines.iter().sum();
                let pan_y = self.pan.y.clamp(-room.y, room.y);
                let at_edge = (dir > 0.0 && pan_y >= room.y - 0.5) || (dir < 0.0 && pan_y <= -room.y + 0.5);
                if at_edge {
                    let t = self.wheel.feed(&lines, now);
                    if t != 0 {
                        self.turn += t;
                        self.back_to_bottom = t < 0;
                        self.wheel_turned_at = now;
                    }
                } else {
                    if dir != 0.0 {
                        self.wheel.reset();
                    }
                    // The rest of a notch that turned the page doesn't scroll the new one.
                    if now - self.wheel_turned_at > 0.3 {
                        self.pan.y = pan_y - delta.y;
                    }
                }
            } else {
                self.turn += self.wheel.feed(&lines, now);
            }
        }
        self.view_rect = rect;
        self.process_visual(service);
        let mut tap = None;
        if !held {
            let swipe = content.x <= rect.width() + 1.0;
            match self.pointer_input(ui, &resp, rect, settings, 0.25, swipe, &mut events) {
                Some(Ok(d)) => self.pan -= d,
                Some(Err(t)) => tap = Some(t),
                None => {}
            }
        }
        self.painted.clear();
        self.pan = self.pan.clamp(-room, room);
        match tap {
            Some(Tap::Prev) => self.turn -= 1,
            Some(Tap::Next) => self.turn += 1,
            Some(Tap::Toggle) => events.toggle_controls = true,
            None => {}
        }
        let now = ui.input(|i| i.time);
        if self.turn != 0 && !held {
            let start = self.current_page;
            let forward = self.turn > 0;
            let (mut moved, mut slide) = (false, settings.app.page_turn == PageTurn::Slide);
            for _ in 0..self.turn.unsigned_abs() {
                let from = self.current_page;
                if self.turn_page(forward) {
                    moved = true;
                    let to = self.current_page;
                    if curl_on && self.same_layout(from, to) {
                        // Each turn sends off its own leaf.
                        self.flips.turn(from, to, forward);
                    } else if curl_on {
                        // The cover can't fold into a pair: slide instead.
                        self.flips.clear();
                        slide = true;
                    }
                }
            }
            self.turn = 0;
            if moved && !forward && std::mem::take(&mut self.back_to_bottom) {
                self.pan = BOTTOM;
            }
            self.back_to_bottom = false;
            if moved && slide {
                self.slide = Some((start, if forward { 1.0 } else { -1.0 }, now));
            }
        }
        if !curl_on {
            self.flips.clear();
        }

        let ppp = ui.ctx().pixels_per_point();
        let cur = self.current_page;

        // Leaves in flight after quick turns.
        let flipping = curl_on && !sheets.is_empty() && self.flips.tick(now, cur);
        if flipping {
            let ctx = ui.ctx().clone();
            let spreads = self.flips.spreads();
            let leaves: Vec<(egui::Pos2, bool)> = self.flips.progress().into_iter().map(|s| (crate::curl::auto_point(&sheets, s), false)).collect();
            // Paint the spread being shown last, so hit-testing matches it.
            let mut prims: Vec<Option<Vec<egui::epaint::ClippedPrimitive>>> = vec![None; spreads.len()];
            for (i, &start) in spreads.iter().enumerate().filter(|(_, s)| **s != cur) {
                prims[i] = Some(crate::curl::capture(&ctx, rect, |pa| {
                    self.draw_spread(pa, service, rect, start, 0.0, ppp);
                }));
            }
            self.painted.clear();
            let mut rects = Vec::new();
            let here = crate::curl::capture(&ctx, rect, |pa| rects = self.draw_spread(pa, service, rect, cur, 0.0, ppp));
            let refs: Vec<&[egui::epaint::ClippedPrimitive]> = prims.iter().map(|p| p.as_deref().unwrap_or(&here)).collect();
            crate::curl::paint_stack(&painter, rect, &refs, &leaves, &rects, theme::rgb(self.filter.page_color()));
            self.sheets = rects;
            self.slide = None;
            ctx.request_repaint();
        }

        // A page held by the mouse (or its corner lifted under the pointer).
        let grabbed = match &self.grab {
            _ if flipping => None,
            Some(g) if g.active() => g.target.map(|t| (g.forward, g.top, g.p, t)),
            _ if !curl_on || sheets.is_empty() => None,
            _ => match (crate::curl::frozen_drag(&sheets), self.peek) {
                (Some(p), _) => self.curl_neighbor(true).map(|t| (true, false, p, t)),
                (None, Some((forward, top))) if peek_amount > 0.0 => {
                    self.curl_neighbor(forward).map(|t| (forward, top, crate::curl::peek_point(&sheets, forward, top, peek_amount), t))
                }
                _ => None,
            },
        };
        if let Some((forward, top, p, target)) = grabbed {
            let ctx = ui.ctx().clone();
            let pan = std::mem::replace(&mut self.pan, TOP);
            let other = crate::curl::capture(&ctx, rect, |pa| {
                self.draw_spread(pa, service, rect, target, 0.0, ppp);
            });
            self.pan = pan;
            self.painted.clear();
            let mut rects = Vec::new();
            let here = crate::curl::capture(&ctx, rect, |pa| rects = self.draw_spread(pa, service, rect, cur, 0.0, ppp));
            let paper = theme::rgb(self.filter.page_color());
            if forward {
                crate::curl::paint_at(&painter, rect, &here, &other, &rects, p, top, paper);
            } else {
                crate::curl::paint_at(&painter, rect, &other, &here, &rects, p, top, paper);
            }
            self.sheets = rects;
            return events;
        }

        match self.slide {
            _ if flipping => {}
            Some((from, dir, t0)) if now - t0 < 0.16 => {
                self.painted.clear();
                let t = ((now - t0) / 0.16) as f32;
                let e = 1.0 - (1.0 - t).powi(3);
                let w = rect.width();
                let pan = std::mem::replace(&mut self.pan, TOP);
                self.draw_spread(&painter, service, rect, from, -dir * e * w, ppp);
                self.pan = pan;
                self.sheets = self.draw_spread(&painter, service, rect, cur, dir * (1.0 - e) * w, ppp);
                ui.ctx().request_repaint();
            }
            _ => {
                self.slide = None;
                self.painted.clear();
                self.sheets = self.draw_spread(&painter, service, rect, cur, 0.0, ppp);
            }
        }
        // Prefetch the next spread.
        let next = cur + self.spread_pages(cur).len();
        if next < n {
            for p in self.spread_pages(next) {
                let w = self.info.page_sizes[p][0] * scale;
                let want_px = ((w * ppp).round() as u32).clamp(16, MAX_TEXTURE_PX);
                self.request(service, p, want_px, (cur, next + 1));
            }
        }
        self.textures.retain(|p, _| *p + 6 >= cur && *p <= cur + 8);
        events
    }
}

#[cfg(test)]
mod hayro_tests {
    /// Outline check against a real PDF; set KITAP_TEST_PDF to run it.
    #[test]
    fn outline_from_real_pdf() {
        let Ok(path) = std::env::var("KITAP_TEST_PDF") else { return };
        let pdf = hayro::hayro_syntax::Pdf::new(std::fs::read(path).unwrap()).unwrap();
        let toc = super::outline(&pdf);
        for e in toc.iter().take(6) {
            println!("{:>2} {}{} -> p{}", e.level, "  ".repeat(e.level), e.title, e.target + 1);
        }
        println!("{} entries", toc.len());
        assert!(!toc.is_empty());
    }
}
