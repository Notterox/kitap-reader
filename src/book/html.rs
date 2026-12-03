//! (X)HTML → blocks conversion, shared by EPUB, MOBI and plain HTML files.

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use base64::Engine as _;
use scraper::node::Element;
use scraper::{ElementRef, Html, Node, Selector};

use super::css::{Sheet, TextAlign, VAlign};
use super::{Block, BlockBuilder, BlockKind, SpanStyle, TextBook};

pub type ImageResolver<'r> = dyn FnMut(&Element) -> Option<String> + 'r;
pub type CssLoader<'r> = dyn FnMut(&str) -> Option<String> + 'r;

pub struct HtmlConverter<'r> {
    pub b: BlockBuilder,
    /// Element id → index of the block it starts.
    pub anchors: HashMap<String, usize>,
    resolve_image: &'r mut ImageResolver<'r>,
    kinds: Vec<BlockKind>,
    lists: Vec<Option<usize>>,
    style: SpanStyle,
    /// `text-transform: uppercase` is in effect.
    uppercase: bool,
    /// Folder of the document being converted, for its stylesheet links.
    pub doc_dir: String,
    load_css: Box<CssLoader<'r>>,
    /// Parsed stylesheets, by the list of files and `<style>` text a document
    /// uses; chapters of one book usually share them.
    sheets: HashMap<String, Rc<Sheet>>,
    sheet: Rc<Sheet>,
}

impl<'r> HtmlConverter<'r> {
    pub fn new(resolve_image: &'r mut ImageResolver<'r>) -> Self {
        Self {
            b: BlockBuilder::new(),
            anchors: HashMap::new(),
            resolve_image,
            kinds: Vec::new(),
            lists: Vec::new(),
            style: SpanStyle::default(),
            uppercase: false,
            doc_dir: String::new(),
            load_css: Box::new(|_| None),
            sheets: HashMap::new(),
            sheet: Rc::new(Sheet::default()),
        }
    }

    /// Lets `<link rel="stylesheet">` load CSS: `load(path)` gets the file's
    /// path resolved against [`Self::doc_dir`].
    pub fn with_css(mut self, load: impl FnMut(&str) -> Option<String> + 'r) -> Self {
        self.load_css = Box::new(load);
        self
    }

    /// The document's stylesheets, linked and inline, in document order.
    fn stylesheet(&mut self, doc: &Html) -> Rc<Sheet> {
        let mut parts: Vec<Result<String, String>> = Vec::new();
        for node in doc.root_element().descendants().filter_map(ElementRef::wrap) {
            let e = node.value();
            match e.name() {
                "link" if e.attr("rel").is_some_and(|r| r.to_ascii_lowercase().split_whitespace().any(|r| r == "stylesheet")) => {
                    if let Some(href) = e.attr("href") {
                        parts.push(Ok(super::resolve_path(&self.doc_dir, href)));
                    }
                }
                "style" => parts.push(Err(node.text().collect())),
                _ => {}
            }
        }
        if parts.is_empty() {
            return Rc::new(Sheet::default());
        }
        let key: String = parts.iter().map(|p| match p {
            Ok(path) => format!("file:{path}\0"),
            Err(text) => format!("style:{text}\0"),
        }).collect();
        if let Some(sheet) = self.sheets.get(&key) {
            return sheet.clone();
        }
        let mut css = String::new();
        for part in parts {
            match part {
                Ok(path) => css.extend((self.load_css)(&path)),
                Err(text) => css.push_str(&text),
            }
            css.push('\n');
        }
        let sheet = Rc::new(Sheet::parse(&css));
        self.sheets.insert(key, sheet.clone());
        sheet
    }

    /// Converts a whole document, appending to the blocks produced so far.
    pub fn convert(&mut self, html: &str) {
        let html = expand_self_closing(html);
        let doc = Html::parse_document(&html);
        self.sheet = self.stylesheet(&doc);
        self.kinds.clear();
        self.style = SpanStyle::default();
        self.uppercase = false;
        self.walk(doc.root_element());
        self.b.flush(BlockKind::Paragraph);
    }

    fn kind(&self) -> BlockKind {
        self.kinds.last().copied().unwrap_or(BlockKind::Paragraph)
    }

    fn walk(&mut self, el: ElementRef) {
        let e = el.value();
        let name = e.name();
        if let Some(id) = e.id() {
            self.anchors.entry(id.to_owned()).or_insert(self.b.next_index());
        }
        if let Some(name_attr) = e.attr("name").filter(|_| name == "a") {
            self.anchors.entry(name_attr.to_owned()).or_insert(self.b.next_index());
        }
        match name {
            "head" | "script" | "style" | "title" | "noscript" | "template" | "button" | "input" => {
                return;
            }
            "br" => {
                self.b.line_break();
                return;
            }
            "hr" => {
                self.b.push_block(self.kind(), Block::Rule);
                return;
            }
            "img" | "image" => {
                if let Some(key) = (self.resolve_image)(e) {
                    self.b.push_block(self.kind(), Block::Image { key });
                }
                return;
            }
            "mbp:pagebreak" => {
                self.b.flush(self.kind());
                return;
            }
            _ => {}
        }

        let decls = self.sheet.compute(el, e.attr("style"));
        if decls.hidden == Some(true) {
            return;
        }
        let class = e.attr("class").unwrap_or("").to_ascii_lowercase();
        // The book's CSS decides alignment; without it, old `align` attributes
        // and the common class names still do.
        let align = decls.align.or_else(|| match e.attr("align").map(str::to_ascii_lowercase).as_deref() {
            Some("center") => Some(TextAlign::Center),
            Some("right") => Some(TextAlign::Right),
            _ if class.split_whitespace().any(|c| c == "center" || c == "centered") => Some(TextAlign::Center),
            _ => None,
        });

        let block_kind = match name {
            "h1" => Some(BlockKind::Heading(1)),
            "h2" => Some(BlockKind::Heading(2)),
            "h3" => Some(BlockKind::Heading(3)),
            "h4" => Some(BlockKind::Heading(4)),
            "h5" => Some(BlockKind::Heading(5)),
            "h6" => Some(BlockKind::Heading(6)),
            "blockquote" => Some(BlockKind::Quote),
            "pre" => Some(BlockKind::Code),
            "center" => Some(BlockKind::Center),
            "li" | "dt" | "dd" | "td" | "th" | "figcaption" | "caption" => Some(BlockKind::Plain),
            "p" | "div" | "section" | "article" | "body" | "main" | "tr" | "figure" | "aside"
            | "header" | "footer" | "nav" | "ul" | "ol" | "dl" | "table" | "address" | "html" => {
                let parent = self.kind();
                Some(if matches!(parent, BlockKind::Heading(_)) {
                    parent
                } else if class.contains("epigraph") {
                    BlockKind::Epigraph
                } else if class.contains("poem") || class.contains("verse") || class.contains("stanza") {
                    BlockKind::Poem
                } else {
                    let kind = match align {
                        Some(TextAlign::Center) => BlockKind::Center,
                        Some(TextAlign::Right) => BlockKind::Right,
                        Some(TextAlign::Normal) if matches!(parent, BlockKind::Center | BlockKind::Right) => BlockKind::Paragraph,
                        _ => parent,
                    };
                    // `p.noindent`, `h2 + p` and the like: no first-line indent.
                    if kind == BlockKind::Paragraph && decls.no_indent == Some(true) { BlockKind::Plain } else { kind }
                })
            }
            _ => None,
        };

        let old_style = self.style;
        let old_upper = self.uppercase;
        let old_pre = self.b.preserve_whitespace;
        match name {
            "b" | "strong" => self.style.bold = true,
            "i" | "em" | "cite" | "dfn" | "var" => self.style.italic = true,
            "code" | "tt" | "kbd" | "samp" => self.style.mono = true,
            "sup" => self.style.sup = true,
            "sub" => self.style.sub = true,
            "s" | "strike" | "del" => self.style.strike = true,
            "u" | "ins" => self.style.underline = true,
            "pre" => self.b.preserve_whitespace = true,
            _ => {}
        }
        let s = &mut self.style;
        for (field, value) in [
            (&mut s.italic, decls.italic),
            (&mut s.bold, decls.bold),
            (&mut s.small_caps, decls.small_caps),
            (&mut s.mono, decls.mono),
            (&mut s.underline, decls.underline),
            (&mut s.strike, decls.strike),
            (&mut self.uppercase, decls.uppercase),
        ] {
            if let Some(v) = value {
                *field = v;
            }
        }
        // vertical-align moves inline text only.
        if block_kind.is_none() {
            match decls.valign {
                Some(VAlign::Super) => (self.style.sup, self.style.sub) = (true, false),
                Some(VAlign::Sub) => (self.style.sup, self.style.sub) = (false, true),
                Some(VAlign::Baseline) => (self.style.sup, self.style.sub) = (false, false),
                None => {}
            }
        }

        if let Some(kind) = block_kind {
            self.b.flush(self.kind());
            self.kinds.push(kind);
        }
        match name {
            "ul" => self.lists.push(None),
            "ol" => self.lists.push(Some(0)),
            "li" => {
                let marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{n}. ")
                    }
                    _ => "• ".to_owned(),
                };
                self.b.push_text(&marker, SpanStyle::default());
            }
            _ => {}
        }

        for child in el.children() {
            match child.value() {
                Node::Text(t) if self.uppercase => self.b.push_text(&t.to_uppercase(), self.style),
                Node::Text(t) => self.b.push_text(t, self.style),
                Node::Element(_) => {
                    if let Some(c) = ElementRef::wrap(child) {
                        self.walk(c);
                    }
                }
                _ => {}
            }
        }

        if matches!(name, "ul" | "ol") {
            self.lists.pop();
        }
        if block_kind.is_some() {
            self.b.flush(self.kind());
            self.kinds.pop();
        }
        self.style = old_style;
        self.uppercase = old_upper;
        self.b.preserve_whitespace = old_pre;
    }
}

/// Elements that never have content, so `<br/>` and `<br>` mean the same.
const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

/// Rewrites XHTML's empty elements (`<em/>`, `<a id="x"/>`) as `<em></em>`.
/// EPUB chapters are XHTML, but the HTML parser treats `<em/>` as an opening
/// tag, which would make the rest of the chapter italic.
pub fn expand_self_closing(src: &str) -> std::borrow::Cow<'_, str> {
    if !src.contains("/>") {
        return std::borrow::Cow::Borrowed(src);
    }
    let bytes = src.as_bytes();
    let mut out = String::with_capacity(src.len() + 64);
    let mut last = 0;
    let mut i = 0;
    while let Some(off) = src[i..].find('<') {
        let start = i + off;
        // Skip comments, CDATA, doctypes and processing instructions whole.
        let rest = &src[start..];
        let skip_to = if rest.starts_with("<!--") {
            rest.find("-->").map(|e| e + 3)
        } else if rest.starts_with("<![CDATA[") {
            rest.find("]]>").map(|e| e + 3)
        } else if rest.starts_with("<!") || rest.starts_with("<?") || rest.starts_with("</") {
            rest.find('>').map(|e| e + 1)
        } else {
            None
        };
        if rest.starts_with("<!") || rest.starts_with("<?") || rest.starts_with("</") {
            i = start + skip_to.unwrap_or(rest.len());
            continue;
        }
        // Tag name.
        let name_len = rest[1..].find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_'))).unwrap_or(rest.len() - 1);
        if name_len == 0 {
            i = start + 1;
            continue;
        }
        let name = &rest[1..1 + name_len];
        // Find the tag's end, stepping over quoted attribute values.
        let mut j = start + 1 + name_len;
        let mut quote = None;
        while j < bytes.len() {
            match (quote, bytes[j]) {
                (Some(q), b) if b == q => quote = None,
                (None, b'"') | (None, b'\'') => quote = Some(bytes[j]),
                (None, b'>') => break,
                _ => {}
            }
            j += 1;
        }
        if j >= bytes.len() {
            break;
        }
        let tag = &src[start..j];
        if tag.ends_with('/') && !VOID.contains(&name.to_ascii_lowercase().as_str()) {
            out.push_str(&src[last..start]);
            out.push_str(tag[..tag.len() - 1].trim_end());
            out.push_str("></");
            out.push_str(name);
            out.push('>');
            last = j + 1;
        }
        i = j + 1;
    }
    if last == 0 {
        return std::borrow::Cow::Borrowed(src);
    }
    out.push_str(&src[last..]);
    std::borrow::Cow::Owned(out)
}

/// Decodes a `data:image/...;base64,...` URI.
pub fn decode_data_uri(src: &str) -> Option<Vec<u8>> {
    let rest = src.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    if meta.ends_with(";base64") {
        base64::engine::general_purpose::STANDARD
            .decode(data.trim().replace(['\n', '\r', ' '], ""))
            .ok()
    } else {
        None
    }
}

pub fn document_title(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("title").ok()?;
    let t = doc.select(&sel).next()?.text().collect::<String>();
    let t = t.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// Loads a single HTML file from disk; images are looked up relative to `dir`.
pub fn load_standalone(html: &str, dir: Option<&Path>) -> TextBook {
    let mut images = HashMap::new();
    let blocks = {
        let mut resolver = |e: &Element| -> Option<String> {
            let src = e.attr("src").or_else(|| e.attr("href"))?;
            if images.contains_key(src) {
                return Some(src.to_owned());
            }
            let data = if src.starts_with("data:") {
                decode_data_uri(src)?
            } else {
                std::fs::read(dir?.join(super::percent_decode(src))).ok()?
            };
            images.insert(src.to_owned(), data);
            Some(src.to_owned())
        };
        let mut conv = HtmlConverter::new(&mut resolver)
            .with_css(|path| std::fs::read_to_string(dir?.join(path)).ok());
        conv.convert(html);
        conv.b.blocks
    };
    let mut book = TextBook {
        title: document_title(html).unwrap_or_default(),
        author: None,
        blocks,
        toc: Vec::new(),
        images,
        cover: None,
    };
    book.toc_from_headings();
    book
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_xhtml_elements_do_not_leak_styles() {
        assert_eq!(expand_self_closing(r#"<p>a<em/>b</p><a id="x" title="a/>b"/><br/>"#), r#"<p>a<em></em>b</p><a id="x" title="a/>b"></a><br/>"#);
        assert_eq!(expand_self_closing("<!-- <em/> --><p>x</p>"), "<!-- <em/> --><p>x</p>");
        // The bug this fixes: everything after <em/> came out italic.
        let book = load_standalone("<html><body><p>one<em/></p><p>two</p></body></html>", None);
        let Block::Text { spans, .. } = &book.blocks[1] else { panic!("expected text") };
        assert!(spans.iter().all(|s| !s.style.italic), "{spans:?}");
    }

    #[test]
    fn applies_the_books_css() {
        let html = r#"<html><head><style>
                .ital { font-style: italic } .sc { font-variant: small-caps }
                .noind { text-indent: 0 } p { text-indent: 0 }
                .sig { text-align: right } div.c { text-align: center } .c p.l { text-align: left }
                .hide { display: none } .fn { vertical-align: super } .up { text-transform: uppercase }
            </style></head><body>
            <p>Plain <span class="ital">slanted</span><span class="fn">1</span>.</p>
            <p class="noind"><span class="sc">Mr</span> <span class="up">Lockwood</span></p>
            <p class="sig">Ellen Dean</p>
            <div class="c"><p>Centred</p><p class="l">Left</p></div>
            <p class="hide">Hidden</p>
            </body></html>"#;
        let book = load_standalone(html, None);
        let kinds: Vec<_> = book.blocks.iter().map(|b| match b { Block::Text { kind, .. } => *kind, _ => panic!() }).collect();
        // Bare `p { text-indent: 0 }` is ignored; the hidden paragraph is gone.
        assert_eq!(kinds, [BlockKind::Paragraph, BlockKind::Plain, BlockKind::Right, BlockKind::Center, BlockKind::Paragraph]);
        let Block::Text { spans, .. } = &book.blocks[0] else { panic!() };
        assert!(spans.iter().any(|s| s.text == "slanted" && s.style.italic));
        assert!(spans.iter().any(|s| s.text == "1" && s.style.sup));
        let Block::Text { spans, .. } = &book.blocks[1] else { panic!() };
        assert!(spans[0].style.small_caps);
        assert_eq!(book.blocks[1].plain_text(), "Mr LOCKWOOD");
    }

    #[test]
    fn converts_basic_html() {
        let html = "<html><head><title>T</title></head><body><h1 id='c1'>Chapter <i>One</i></h1>\
                    <p>Hello <b>bold</b> world.<br/>Next line</p><ul><li>a</li><li>b</li></ul></body></html>";
        let book = load_standalone(html, None);
        assert_eq!(book.title, "T");
        assert_eq!(book.blocks.len(), 4);
        assert!(matches!(book.blocks[0], Block::Text { kind: BlockKind::Heading(1), .. }));
        assert_eq!(book.blocks[1].plain_text(), "Hello bold world.\nNext line");
        assert_eq!(book.blocks[2].plain_text(), "• a");
        assert_eq!(book.toc.len(), 1);
        assert_eq!(book.toc[0].title, "Chapter One");
    }
}
