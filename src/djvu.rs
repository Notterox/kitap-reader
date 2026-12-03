//! DjVu support through djvu-rs (pure Rust). A DjVu book is scanned page
//! images plus an optional hidden text layer, so it is shown by the PDF view:
//! this module gives it the same page sizes (in points), rendered pages,
//! character boxes and outline as a PDF.

use std::collections::HashMap;

use djvu_rs::djvu_render::{RenderOptions, render_pixmap};
use djvu_rs::text::{TextZone, TextZoneKind};
use djvu_rs::{DjVuBookmark, DjVuDocument, DjVuPage, Rotation};

use crate::book::TocEntry;
use crate::pdf::{DocInfo, PdfChar};

/// Decoded page layers kept in memory across renders.
const CACHE_BYTES: usize = 256 << 20;

pub struct Djvu {
    doc: DjVuDocument,
}

/// Whether the data starts like a DjVu file (`AT&TFORM`).
pub fn is_djvu(data: &[u8]) -> bool {
    data.starts_with(b"AT&TFORM")
}

impl Djvu {
    pub fn open(data: &[u8]) -> Result<Self, String> {
        let doc = DjVuDocument::parse(data).map_err(|e| format!("cannot open DjVu: {e}"))?;
        if doc.page_count() == 0 {
            return Err("this DjVu file has no pages".into());
        }
        Ok(Self { doc })
    }

    pub fn page_count(&self) -> usize {
        self.doc.page_count()
    }

    pub fn info(&self) -> DocInfo {
        let page_sizes = (0..self.page_count())
            .map(|i| match self.doc.page(i) {
                Ok(p) => {
                    let (w, h) = display_px(p);
                    let pt = 72.0 / dpi(p);
                    [(w as f32 * pt).max(1.0), (h as f32 * pt).max(1.0)]
                }
                Err(_) => [612.0, 792.0],
            })
            .collect();
        let meta = self.doc.metadata().ok().flatten();
        let clean = |s: Option<String>| s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let (title, author) = match meta {
            Some(m) => (clean(m.title), clean(m.author)),
            None => (None, None),
        };
        DocInfo { page_sizes, toc: self.outline(), title, author }
    }

    /// Renders a page `width_px` wide (at most `max_h` tall), straight RGBA.
    pub fn render(&self, page: usize, width_px: u32, max_h: u32) -> Option<(usize, usize, Vec<u8>)> {
        let p = self.doc.page(page).ok()?;
        let (dw, dh) = display_px(p);
        let (mut tw, mut th) = (width_px.max(1), ((dh as f32 * width_px as f32 / dw as f32).round() as u32).max(1));
        if th > max_h {
            (tw, th) = (((dw as f32 * max_h as f32 / dh as f32).round() as u32).max(1), max_h);
        }
        // djvu-rs's own scaling stretches the page by about 1% at fractional
        // scales (the text layer then misses the ink), and its bilinear
        // sampling makes letters blotchy. So the page is drawn at the scan's
        // size, or at exactly a half or a quarter of it with each 2x2 block
        // averaged, and scaled to the wanted size here.
        let mut opts = if tw * 4 <= dw {
            let mut o = RenderOptions::fit_to_width(p, dw / 2);
            o.aa = true;
            o
        } else if tw * 2 <= dw {
            let mut o = RenderOptions::fit_to_width(p, dw);
            o.aa = true;
            o
        } else {
            RenderOptions::fit_to_width(p, dw)
        };
        // Draw what decodes rather than failing the whole page.
        opts.permissive = true;
        let pixmap = render_pixmap(p, &opts).ok()?;
        self.doc.enforce_cache_budget(CACHE_BYTES, &[page]);
        // The view stretches the image over the page, so a picture up to a
        // quarter larger, or smaller when zoomed in past the scan, is used as
        // it is; the GPU's filtering does that last step well enough.
        if pixmap.width * 4 <= tw * 5 && pixmap.height <= max_h {
            return Some((pixmap.width as usize, pixmap.height as usize, pixmap.data));
        }
        let img = image::RgbaImage::from_raw(pixmap.width, pixmap.height, pixmap.data)?;
        let out = image::imageops::resize(&img, tw, th, image::imageops::FilterType::Triangle);
        Some((tw as usize, th as usize, out.into_raw()))
    }

    /// The page's hidden text, in points from the top-left corner. DjVu gives
    /// boxes per word (sometimes per letter); a word's box is shared out evenly
    /// among its letters.
    pub fn page_chars(&self, page: usize) -> Vec<PdfChar> {
        let Ok(p) = self.doc.page(page) else { return Vec::new() };
        let (dw, dh) = display_px(p);
        let Ok(Some(layer)) = p.text_layer_at_size(dw, dh) else { return Vec::new() };
        let mut out = Vec::new();
        let pt = 72.0 / dpi(p);
        for zone in &layer.zones {
            walk(zone, pt, &mut out);
        }
        while out.last().is_some_and(|c: &PdfChar| c.c == ' ' || c.c == '\n') {
            out.pop();
        }
        out
    }

    fn outline(&self) -> Vec<TocEntry> {
        // Bookmarks point at pages by number (`#12`, `#page=12`) or by the
        // page file's id in the bundle (`#p0012.djvu`).
        let ids: HashMap<String, usize> = self
            .doc
            .component_directory()
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.kind == 'P')
            .enumerate()
            .map(|(i, c)| (c.id, i))
            .collect();
        let mut toc = Vec::new();
        fn walk_marks(marks: &[DjVuBookmark], level: usize, ids: &HashMap<String, usize>, n: usize, toc: &mut Vec<TocEntry>) {
            for m in marks {
                if toc.len() > 20_000 {
                    return;
                }
                if let Some(target) = bookmark_page(&m.url, ids).filter(|&p| p < n) {
                    toc.push(TocEntry { title: m.title.trim().to_owned(), level, target });
                }
                if level < 12 {
                    walk_marks(&m.children, level + 1, ids, n, toc);
                }
            }
        }
        walk_marks(self.doc.bookmarks(), 0, &ids, self.page_count(), &mut toc);
        toc
    }
}

fn dpi(p: &DjVuPage) -> f32 {
    match p.dpi() {
        // Some encoders leave the resolution out; 300 is the usual scan.
        0 => 300.0,
        d => d as f32,
    }
}

/// Page size in pixels as shown, after the page's own rotation.
fn display_px(p: &DjVuPage) -> (u32, u32) {
    let (w, h) = (p.width() as u32, p.height() as u32);
    match p.rotation() {
        Rotation::Cw90 | Rotation::Ccw90 => (h.max(1), w.max(1)),
        Rotation::None | Rotation::Rot180 => (w.max(1), h.max(1)),
    }
}

fn bookmark_page(url: &str, ids: &HashMap<String, usize>) -> Option<usize> {
    let frag = url.trim().strip_prefix('#')?;
    if let Some(&i) = ids.get(frag) {
        return Some(i);
    }
    let digits = frag.strip_prefix("page").map(|r| r.trim_start_matches(['=', '_'])).unwrap_or(frag);
    let n: usize = digits.trim().trim_start_matches('+').parse().ok()?;
    Some(n.saturating_sub(1))
}

fn push_sep(out: &mut Vec<PdfChar>, c: char) {
    let none = [0.0; 4];
    if c == '\n' {
        while out.last().is_some_and(|l| l.c == ' ') {
            out.pop();
        }
        if out.last().is_some_and(|l| l.c != '\n') {
            out.push(PdfChar { c, r: none });
        }
    } else if out.last().is_some_and(|l| l.c != ' ' && l.c != '\n') {
        out.push(PdfChar { c, r: none });
    }
}

fn walk(z: &TextZone, pt: f32, out: &mut Vec<PdfChar>) {
    let leaf = matches!(z.kind, TextZoneKind::Word | TextZoneKind::Character) || z.children.is_empty();
    if leaf {
        word(z, pt, out);
        return;
    }
    for child in &z.children {
        walk(child, pt, out);
        let word_level = matches!(child.kind, TextZoneKind::Word | TextZoneKind::Character);
        push_sep(out, if word_level { ' ' } else { '\n' });
    }
}

/// A word's letters; with letter zones inside, each keeps its own box.
fn word(z: &TextZone, pt: f32, out: &mut Vec<PdfChar>) {
    if z.kind == TextZoneKind::Word && z.children.iter().any(|c| c.kind == TextZoneKind::Character) {
        for c in &z.children {
            word(c, pt, out);
        }
        return;
    }
    let text: Vec<char> = z.text.trim().chars().filter(|c| !c.is_control()).collect();
    if text.is_empty() {
        return;
    }
    let r = &z.rect;
    let (x0, y0) = (r.x as f32 * pt, r.y as f32 * pt);
    let (w, y1) = (r.width as f32 * pt, (r.y + r.height) as f32 * pt);
    let step = w / text.len() as f32;
    for (i, &c) in text.iter().enumerate() {
        if c.is_whitespace() {
            push_sep(out, ' ');
            continue;
        }
        let a = x0 + step * i as f32;
        out.push(PdfChar { c, r: [a, y0, a + step, y1] });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_targets() {
        let ids = HashMap::from([("p0003.djvu".to_owned(), 2)]);
        assert_eq!(bookmark_page("#p0003.djvu", &ids), Some(2));
        assert_eq!(bookmark_page("#12", &ids), Some(11));
        assert_eq!(bookmark_page("#page=5", &ids), Some(4));
        assert_eq!(bookmark_page("#+3", &ids), Some(2));
        assert_eq!(bookmark_page("https://example.com", &ids), None);
    }

    /// `KITAP_TEST_DJVU="a.djvu;b.djvu" cargo test --release djvu_report -- --nocapture`
    /// prints page counts, outline, metadata, text and render times.
    #[test]
    fn djvu_report() {
        let Ok(paths) = std::env::var("KITAP_TEST_DJVU") else { return };
        for path in paths.split(';') {
            let data = std::fs::read(path).expect("read");
            let t = std::time::Instant::now();
            let d = match Djvu::open(&data) {
                Ok(d) => d,
                Err(e) => {
                    println!("{path}: {e}");
                    continue;
                }
            };
            let info = d.info();
            println!("\n{path}: {} pages, opened in {} ms", d.page_count(), t.elapsed().as_millis());
            println!("  title {:?}, author {:?}, {} outline entries, page 1 {:?} pt", info.title, info.author, info.toc.len(), info.page_sizes[0]);
            for e in info.toc.iter().take(5) {
                println!("  toc: {} -> page {}", e.title, e.target + 1);
            }
            let n = d.page_count();
            let mut times = Vec::new();
            for &i in &[0, n / 3, n / 2, n * 2 / 3, n - 1] {
                for width in [700, 1000, 1600, 2400] {
                    let t = std::time::Instant::now();
                    let r = d.render(i, width, 8192);
                    times.push(t.elapsed().as_secs_f32() * 1000.0);
                    if r.is_none() {
                        println!("  page {}: render failed", i + 1);
                    }
                    if width == 1000 && i == n / 2 {
                        if let (Ok(out), Some((w, h, mut rgba))) = (std::env::var("KITAP_TEST_DJVU_OUT"), r) {
                            // Outline the text layer's letter boxes in red.
                            let s = w as f32 / d.info().page_sizes[i][0];
                            for c in d.page_chars(i).iter().filter(|c| c.r[2] > c.r[0]) {
                                let [x0, y0, x1, y1] = c.r.map(|v| (v * s) as usize);
                                for x in x0..x1.min(w) {
                                    for y in [y0.min(h - 1), y1.min(h - 1)] {
                                        rgba[(y * w + x) * 4..][..3].copy_from_slice(&[255, 0, 0]);
                                    }
                                }
                            }
                            let name = std::path::Path::new(path).file_stem().unwrap().to_string_lossy().into_owned();
                            image::save_buffer(format!("{out}/{name}-p{}.png", i + 1), &rgba, w as u32, h as u32, image::ColorType::Rgba8).unwrap();
                        }
                    }
                }
            }
            times.sort_by(f32::total_cmp);
            println!("  render ms (700, 1000, 1600, 2400 px): median {:.0}, max {:.0}", times[times.len() / 2], times[times.len() - 1]);
            let t = std::time::Instant::now();
            let mut chars = 0;
            let mut sample = String::new();
            for i in 0..n {
                let c = d.page_chars(i);
                chars += c.len();
                if i == n / 2 {
                    sample = c.iter().take(160).map(|c| c.c).collect();
                }
            }
            println!("  text: {chars} chars on {n} pages in {} ms; page {}: {sample:?}", t.elapsed().as_millis(), n / 2 + 1);
        }
    }
}

#[cfg(test)]
mod outline_tests {
    use djvu_rs::DjVuBookmark;

    /// Adds bookmarks to a real bundled DjVu with djvu-rs's own editor and
    /// checks they come back as contents entries. Needs `KITAP_TEST_DJVU`.
    #[test]
    fn bookmarks_become_contents() {
        let Ok(paths) = std::env::var("KITAP_TEST_DJVU") else { return };
        let data = std::fs::read(paths.split(';').next().unwrap()).unwrap();
        let mut doc = djvu_rs::djvu_mut::DjVuDocumentMut::from_bytes(&data).unwrap();
        let mark = |title: &str, url: &str, children| DjVuBookmark { title: title.into(), url: url.into(), children };
        doc.set_bookmarks(&[
            mark("Title page", "#1", vec![]),
            mark("Stave one", "#page=5", vec![mark("Marley's ghost", "#9", vec![])]),
        ])
        .unwrap();
        let d = super::Djvu::open(&doc.into_bytes()).unwrap();
        let toc: Vec<(String, usize, usize)> = d.info().toc.into_iter().map(|e| (e.title, e.level, e.target)).collect();
        assert_eq!(toc, [("Title page".into(), 0, 0), ("Stave one".into(), 0, 4), ("Marley's ghost".into(), 1, 8)]);
    }
}
