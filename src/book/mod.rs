//! Format-independent model for reflowable books (EPUB, FB2, MOBI, HTML, TXT).
//!
//! Every reflowable format is converted into a flat list of [`Block`]s which the
//! text view lays out itself. That keeps fonts, sizes, colors and margins fully
//! under the user's control, independent of the publisher's CSS.

pub mod css;
pub mod epub;
pub mod fb2;
pub mod html;
pub mod mobi;
pub mod txt;

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, bail};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SpanStyle {
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub sup: bool,
    pub sub: bool,
    pub strike: bool,
    pub underline: bool,
    pub small_caps: bool,
}

#[derive(Clone, Debug)]
pub struct Span {
    pub text: String,
    pub style: SpanStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph,
    /// 1 = book/part title ... 6 = minor heading.
    Heading(u8),
    Subtitle,
    Quote,
    Epigraph,
    Poem,
    Center,
    Right,
    Code,
    /// Paragraph without first-line indent (list items, table cells, notes, ...).
    Plain,
}

#[derive(Clone, Debug)]
pub enum Block {
    Text { kind: BlockKind, spans: Vec<Span> },
    Image { key: String },
    Rule,
    /// Vertical blank space (FB2 `<empty-line/>`).
    Gap,
}

impl Block {
    pub fn plain_text(&self) -> String {
        match self {
            Block::Text { spans, .. } => spans.iter().map(|s| s.text.as_str()).collect(),
            _ => String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TocEntry {
    pub title: String,
    pub level: usize,
    /// Block index (text books) or page index (PDF).
    pub target: usize,
}

#[derive(Default)]
pub struct TextBook {
    pub title: String,
    pub author: Option<String>,
    pub blocks: Vec<Block>,
    pub toc: Vec<TocEntry>,
    /// Encoded image data (png/jpeg/gif/...) referenced by [`Block::Image`].
    pub images: HashMap<String, Vec<u8>>,
    /// Encoded cover image, when the book has one.
    pub cover: Option<Vec<u8>>,
}

impl TextBook {
    /// Builds a table of contents from heading blocks (used when the format has none).
    pub fn toc_from_headings(&mut self) {
        self.toc = self
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| match b {
                Block::Text { kind: BlockKind::Heading(level), .. } => {
                    let title = b.plain_text().split_whitespace().collect::<Vec<_>>().join(" ");
                    (!title.is_empty()).then(|| TocEntry {
                        title: truncate(&title, 80),
                        level: (*level as usize).saturating_sub(1),
                        target: i,
                    })
                }
                _ => None,
            })
            .collect();
        // Normalise levels so the shallowest heading is level 0.
        if let Some(min) = self.toc.iter().map(|e| e.level).min() {
            for e in &mut self.toc {
                e.level -= min;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Pdf,
    /// Scanned pages, shown by the PDF view.
    Djvu,
    Epub,
    Fb2,
    Fb2Zip,
    Mobi,
    Html,
    Txt,
}

impl Format {
    pub fn detect(path: &Path) -> Option<Format> {
        let name = path.file_name()?.to_string_lossy().to_lowercase();
        let ext = path.extension()?.to_string_lossy().to_lowercase();
        Some(match ext.as_str() {
            "pdf" => Format::Pdf,
            "djvu" | "djv" => Format::Djvu,
            "epub" => Format::Epub,
            "fb2" => Format::Fb2,
            "fbz" => Format::Fb2Zip,
            "zip" if name.ends_with(".fb2.zip") => Format::Fb2Zip,
            "mobi" | "azw" | "azw3" | "prc" => Format::Mobi,
            "html" | "htm" | "xhtml" => Format::Html,
            "txt" | "text" => Format::Txt,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Pdf => "PDF",
            Format::Djvu => "DjVu",
            Format::Epub => "EPUB",
            Format::Fb2 | Format::Fb2Zip => "FB2",
            Format::Mobi => "MOBI",
            Format::Html => "HTML",
            Format::Txt => "TXT",
        }
    }

    pub const EXTENSIONS: &'static [&'static str] =
        &["pdf", "djvu", "djv", "epub", "fb2", "fbz", "zip", "mobi", "azw", "azw3", "prc", "html", "htm", "xhtml", "txt"];
}

pub fn load_text_book(path: &Path, format: Format) -> Result<TextBook> {
    let mut book = match format {
        Format::Epub => epub::load(path)?,
        Format::Fb2 => fb2::load(&std::fs::read(path)?)?,
        Format::Fb2Zip => fb2::load(&fb2::read_from_zip(path)?)?,
        Format::Mobi => mobi::load(path)?,
        Format::Html => {
            let text = decode_text(&std::fs::read(path)?);
            let dir = path.parent().map(Path::to_path_buf);
            html::load_standalone(&text, dir.as_deref())
        }
        Format::Txt => txt::load(&std::fs::read(path)?),
        Format::Pdf | Format::Djvu => bail!("{} is not a reflowable format", format.label()),
    };
    if book.title.trim().is_empty() {
        book.title = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    if book.blocks.is_empty() {
        bail!("the book contains no readable text");
    }
    if book.cover.is_none() {
        // A book that opens with a picture (before any text) uses it as its cover.
        for b in book.blocks.iter().take(4) {
            match b {
                Block::Image { key } => {
                    book.cover = book.images.get(key).cloned();
                    break;
                }
                Block::Text { .. } => break,
                _ => {}
            }
        }
    }
    Ok(book)
}

/// Decodes bytes of unknown encoding: BOM, then UTF-8, then a statistical guess.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        return enc.decode_without_bom_handling(&bytes[bom_len..]).0.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let mut det = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    det.feed(bytes, true);
    let enc = det.guess(None, chardetng::Utf8Detection::Allow);
    enc.decode_without_bom_handling(bytes).0.into_owned()
}

/// Decodes an XML document honouring the `encoding` of its XML declaration.
pub fn decode_xml(bytes: &[u8]) -> String {
    if encoding_rs::Encoding::for_bom(bytes).is_none() {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]).to_lowercase();
        if let Some(start) = head.find("encoding=") {
            let rest = &head[start + 9..];
            let quote = rest.chars().next().unwrap_or('"');
            let label: String = rest[1..].chars().take_while(|c| *c != quote).collect();
            if let Some(enc) = encoding_rs::Encoding::for_label(label.trim().as_bytes()) {
                if enc != encoding_rs::UTF_8 {
                    return enc.decode_without_bom_handling(bytes).0.into_owned();
                }
            }
        }
    }
    decode_text(bytes)
}

pub fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut t: String = s.chars().take(max_chars - 1).collect();
        t.push('…');
        t
    }
}

/// Accumulates inline text into paragraphs, collapsing whitespace like a browser.
pub struct BlockBuilder {
    pub blocks: Vec<Block>,
    spans: Vec<Span>,
    last_was_space: bool,
    pub preserve_whitespace: bool,
}

impl Default for BlockBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl BlockBuilder {
    pub fn new() -> Self {
        Self { blocks: Vec::new(), spans: Vec::new(), last_was_space: true, preserve_whitespace: false }
    }

    /// Index the next block will get (used for anchors / TOC targets).
    pub fn next_index(&self) -> usize {
        self.blocks.len()
    }

    pub fn push_text(&mut self, text: &str, style: SpanStyle) {
        let mut out = String::with_capacity(text.len());
        if self.preserve_whitespace {
            out.push_str(&text.replace("\r\n", "\n"));
            self.last_was_space = text.ends_with(char::is_whitespace);
        } else {
            for c in text.chars() {
                if c.is_whitespace() && c != '\u{a0}' {
                    if !self.last_was_space {
                        out.push(' ');
                        self.last_was_space = true;
                    }
                } else if !c.is_control() || c == '\n' {
                    out.push(c);
                    self.last_was_space = false;
                }
            }
        }
        if out.is_empty() {
            return;
        }
        match self.spans.last_mut() {
            Some(last) if last.style == style => last.text.push_str(&out),
            _ => self.spans.push(Span { text: out, style }),
        }
    }

    pub fn line_break(&mut self) {
        // Drop the space before a line break.
        if let Some(last) = self.spans.last_mut() {
            if last.text.ends_with(' ') {
                last.text.pop();
            }
        }
        match self.spans.last_mut() {
            Some(last) => last.text.push('\n'),
            None => return,
        }
        self.last_was_space = true;
    }

    /// Finishes the current paragraph (if it has any visible text).
    pub fn flush(&mut self, kind: BlockKind) {
        let mut spans = std::mem::take(&mut self.spans);
        self.last_was_space = true;
        // Trim whitespace at both ends of the paragraph.
        while let Some(first) = spans.first_mut() {
            let t = first.text.trim_start_matches([' ', '\n', '\t']);
            if t.is_empty() {
                spans.remove(0);
            } else {
                first.text = t.to_owned();
                break;
            }
        }
        while let Some(last) = spans.last_mut() {
            let t = last.text.trim_end_matches([' ', '\n', '\t']);
            if t.is_empty() {
                spans.pop();
            } else {
                last.text = t.to_owned();
                break;
            }
        }
        if !spans.is_empty() {
            self.blocks.push(Block::Text { kind, spans });
        }
    }

    pub fn push_block(&mut self, kind_for_pending: BlockKind, block: Block) {
        self.flush(kind_for_pending);
        self.blocks.push(block);
    }
}

/// Resolves `href` relative to the directory `base_dir` inside an archive (forward slashes).
pub fn resolve_path(base_dir: &str, href: &str) -> String {
    let href = percent_decode(href);
    let mut parts: Vec<&str> = if href.starts_with('/') {
        Vec::new()
    } else {
        base_dir.split('/').filter(|p| !p.is_empty()).collect()
    };
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

pub fn parent_dir(path: &str) -> &str {
    path.rfind('/').map(|i| &path[..i]).unwrap_or("")
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_paths() {
        assert_eq!(resolve_path("OEBPS/text", "../images/a%20b.png"), "OEBPS/images/a b.png");
        assert_eq!(resolve_path("", "chapter.xhtml"), "chapter.xhtml");
        assert_eq!(resolve_path("a/b", "./c.xhtml"), "a/b/c.xhtml");
    }

    #[test]
    fn builder_collapses_whitespace() {
        let mut b = BlockBuilder::new();
        b.push_text("  Hello \n  ", SpanStyle::default());
        b.push_text("world  ", SpanStyle { bold: true, ..Default::default() });
        b.flush(BlockKind::Paragraph);
        assert_eq!(b.blocks.len(), 1);
        assert_eq!(b.blocks[0].plain_text(), "Hello world");
    }

    #[test]
    fn detects_formats() {
        assert_eq!(Format::detect(Path::new("a.FB2.zip")), Some(Format::Fb2Zip));
        assert_eq!(Format::detect(Path::new("a.zip")), None);
        assert_eq!(Format::detect(Path::new("a.Epub")), Some(Format::Epub));
    }
}
