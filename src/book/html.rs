//! (X)HTML → blocks conversion, shared by EPUB, MOBI and plain HTML files.

use std::collections::HashMap;
use std::path::Path;

use base64::Engine as _;
use scraper::node::Element;
use scraper::{ElementRef, Html, Node, Selector};

use super::{Block, BlockBuilder, BlockKind, SpanStyle, TextBook};

pub type ImageResolver<'r> = dyn FnMut(&Element) -> Option<String> + 'r;

pub struct HtmlConverter<'r> {
    pub b: BlockBuilder,
    /// Element id → index of the block it starts.
    pub anchors: HashMap<String, usize>,
    resolve_image: &'r mut ImageResolver<'r>,
    kinds: Vec<BlockKind>,
    lists: Vec<Option<usize>>,
    style: SpanStyle,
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
        }
    }

    /// Converts a whole document, appending to the blocks produced so far.
    pub fn convert(&mut self, html: &str) {
        let doc = Html::parse_document(html);
        self.kinds.clear();
        self.style = SpanStyle::default();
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

        let class = e.attr("class").unwrap_or("").to_ascii_lowercase();
        let css = e.attr("style").unwrap_or("").to_ascii_lowercase().replace(' ', "");
        let centered = e.attr("align").is_some_and(|a| a.eq_ignore_ascii_case("center"))
            || css.contains("text-align:center")
            || class.split_whitespace().any(|c| c == "center" || c == "centered");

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
                } else if centered {
                    BlockKind::Center
                } else {
                    parent
                })
            }
            _ => None,
        };

        let old_style = self.style;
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
        if css.contains("font-weight:bold") {
            self.style.bold = true;
        }
        if css.contains("font-style:italic") {
            self.style.italic = true;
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
        self.b.preserve_whitespace = old_pre;
    }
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
        let mut conv = HtmlConverter::new(&mut resolver);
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
