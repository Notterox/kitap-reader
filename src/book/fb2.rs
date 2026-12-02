//! FictionBook 2 loader (.fb2 and zipped .fb2.zip / .fbz).

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use anyhow::{Context as _, Result, anyhow};
use base64::Engine as _;
use roxmltree::Node;

use super::{Block, BlockBuilder, BlockKind, SpanStyle, TextBook, TocEntry};

pub fn read_from_zip(path: &Path) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(file)).context("not a valid zip file")?;
    let name = zip
        .file_names()
        .filter_map(Result::ok)
        .find(|n| n.to_lowercase().ends_with(".fb2"))
        .ok_or_else(|| anyhow!("the archive does not contain an .fb2 file"))?
        .into_owned();
    let mut f = zip.by_name(&name)?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    Ok(buf)
}

pub fn load(bytes: &[u8]) -> Result<TextBook> {
    let text = super::decode_xml(bytes);
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(&text, opts).context("invalid FB2 (XML) document")?;
    let root = doc.root_element();

    let mut book = TextBook::default();
    let mut conv = Fb2Converter { b: BlockBuilder::new(), toc: Vec::new(), images: HashMap::new() };

    // Metadata
    if let Some(ti) = root.descendants().find(|n| n.has_tag_name_local("title-info")) {
        if let Some(t) = ti.children().find(|n| n.has_tag_name_local("book-title")) {
            book.title = node_text(t);
        }
        let authors: Vec<String> = ti
            .children()
            .filter(|n| n.has_tag_name_local("author"))
            .map(|a| {
                let part = |name: &str| a.children().find(|n| n.has_tag_name_local(name)).map(node_text).unwrap_or_default();
                let full = [part("first-name"), part("middle-name"), part("last-name")]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                if full.is_empty() { part("nickname") } else { full }
            })
            .filter(|s| !s.is_empty())
            .collect();
        if !authors.is_empty() {
            book.author = Some(authors.join(", "));
        }
        // Cover image first.
        if let Some(cover) = ti.children().find(|n| n.has_tag_name_local("coverpage")) {
            for img in cover.children().filter(|n| n.has_tag_name_local("image")) {
                conv.image(img);
            }
        }
    }

    // Binaries (images)
    for bin in root.children().filter(|n| n.has_tag_name_local("binary")) {
        if let (Some(id), Some(data)) = (bin.attribute("id"), bin.text()) {
            let clean: String = data.chars().filter(|c| !c.is_whitespace()).collect();
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(clean) {
                conv.images.insert(id.to_owned(), bytes);
            }
        }
    }

    for (i, body) in root.children().filter(|n| n.has_tag_name_local("body")).enumerate() {
        let is_notes = i > 0 || body.attribute("name").is_some_and(|n| n.contains("note"));
        if is_notes {
            conv.b.push_block(BlockKind::Paragraph, Block::Rule);
            if !body.children().any(|n| n.has_tag_name_local("title")) {
                conv.toc.push(TocEntry { title: "Notes".into(), level: 0, target: conv.b.next_index() });
            }
        }
        conv.section(body, 0, is_notes);
    }

    book.blocks = conv.b.blocks;
    book.toc = conv.toc;
    // Only keep images that are referenced.
    book.images = conv.images;
    Ok(book)
}

trait LocalName {
    fn has_tag_name_local(&self, name: &str) -> bool;
}

impl LocalName for Node<'_, '_> {
    fn has_tag_name_local(&self, name: &str) -> bool {
        self.is_element() && self.tag_name().name() == name
    }
}

fn node_text(n: Node) -> String {
    n.descendants()
        .filter(|d| d.is_text())
        .filter_map(|d| d.text())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn href_of(n: Node) -> Option<String> {
    n.attributes()
        .find(|a| a.name() == "href")
        .map(|a| a.value().trim_start_matches('#').to_owned())
}

struct Fb2Converter {
    b: BlockBuilder,
    toc: Vec<TocEntry>,
    images: HashMap<String, Vec<u8>>,
}

impl Fb2Converter {
    fn image(&mut self, n: Node) {
        if let Some(id) = href_of(n) {
            self.b.push_block(BlockKind::Paragraph, Block::Image { key: id });
        }
    }

    /// `body` or `section`.
    fn section(&mut self, node: Node, depth: usize, is_notes: bool) {
        for child in node.children().filter(Node::is_element) {
            match child.tag_name().name() {
                "title" => {
                    let title = node_text(child);
                    if !title.is_empty() && !(is_notes && depth > 1) {
                        self.toc.push(TocEntry { title: super::truncate(&title, 80), level: depth, target: self.b.next_index() });
                    }
                    let level = (depth + 1).min(6) as u8;
                    self.paragraphs(child, BlockKind::Heading(level));
                }
                "section" => self.section(child, depth + 1, is_notes),
                "epigraph" => self.paragraphs(child, BlockKind::Epigraph),
                "cite" => self.paragraphs(child, BlockKind::Quote),
                "poem" => self.paragraphs(child, BlockKind::Poem),
                "image" => self.image(child),
                "annotation" => self.paragraphs(child, BlockKind::Quote),
                _ => self.paragraph_like(child, BlockKind::Paragraph),
            }
        }
    }

    /// Container of paragraph-like children (title, epigraph, cite, poem, stanza).
    fn paragraphs(&mut self, node: Node, kind: BlockKind) {
        for child in node.children().filter(Node::is_element) {
            match child.tag_name().name() {
                "stanza" => {
                    self.paragraphs(child, kind);
                    self.b.push_block(kind, Block::Gap);
                }
                "title" if kind == BlockKind::Poem => self.paragraphs(child, BlockKind::Heading(5)),
                "epigraph" => self.paragraphs(child, BlockKind::Epigraph),
                "text-author" => self.paragraph_like(child, BlockKind::Subtitle),
                "image" => self.image(child),
                _ => self.paragraph_like(child, kind),
            }
        }
    }

    fn paragraph_like(&mut self, n: Node, kind: BlockKind) {
        match n.tag_name().name() {
            "p" | "v" | "text-author" | "date" => {
                let kind = if n.tag_name().name() == "date" { BlockKind::Subtitle } else { kind };
                self.inline(n, SpanStyle::default());
                self.b.flush(kind);
            }
            "subtitle" => {
                self.inline(n, SpanStyle::default());
                self.b.flush(BlockKind::Subtitle);
            }
            "empty-line" => self.b.push_block(kind, Block::Gap),
            "table" => {
                for row in n.children().filter(|c| c.has_tag_name_local("tr")) {
                    for (i, cell) in row.children().filter(Node::is_element).enumerate() {
                        if i > 0 {
                            self.b.push_text(" │ ", SpanStyle::default());
                        }
                        self.inline(cell, SpanStyle::default());
                    }
                    self.b.flush(BlockKind::Plain);
                }
            }
            "image" => self.image(n),
            "section" => self.section(n, 1, false),
            _ => {
                if n.children().any(|c| c.is_element()) {
                    self.paragraphs(n, kind);
                } else {
                    self.inline(n, SpanStyle::default());
                    self.b.flush(kind);
                }
            }
        }
    }

    fn inline(&mut self, n: Node, style: SpanStyle) {
        for child in n.children() {
            if child.is_text() {
                self.b.push_text(child.text().unwrap_or(""), style);
                continue;
            }
            if !child.is_element() {
                continue;
            }
            let mut s = style;
            match child.tag_name().name() {
                "strong" => s.bold = true,
                "emphasis" => s.italic = true,
                "strikethrough" => s.strike = true,
                "sup" => s.sup = true,
                "sub" => s.sub = true,
                "code" => s.mono = true,
                "a" => {
                    if child.attribute("type") == Some("note") {
                        s.sup = true;
                    }
                }
                "image" => {
                    // Inline images are rare; render them as their own block.
                    self.image(child);
                    continue;
                }
                _ => {}
            }
            self.inline(child, s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_fb2() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0" xmlns:l="http://www.w3.org/1999/xlink">
<description><title-info><author><first-name>Leo</first-name><last-name>Tolstoy</last-name></author>
<book-title>War and Peace</book-title></title-info></description>
<body><section><title><p>Chapter 1</p></title><p>Well, <emphasis>Prince</emphasis>.</p>
<poem><stanza><v>line one</v><v>line two</v></stanza></poem></section></body>
</FictionBook>"#;
        let book = load(xml.as_bytes()).unwrap();
        assert_eq!(book.title, "War and Peace");
        assert_eq!(book.author.as_deref(), Some("Leo Tolstoy"));
        assert_eq!(book.toc.len(), 1);
        assert_eq!(book.toc[0].title, "Chapter 1");
        assert_eq!(book.blocks[1].plain_text(), "Well, Prince.");
        assert!(matches!(book.blocks[2], Block::Text { kind: BlockKind::Poem, .. }));
    }

    #[test]
    fn decodes_windows_1251() {
        let (bytes, _, _) = encoding_rs::WINDOWS_1251.encode(
            "<?xml version=\"1.0\" encoding=\"windows-1251\"?><FictionBook><body><section><p>Привет</p></section></body></FictionBook>",
        );
        let book = load(&bytes).unwrap();
        assert_eq!(book.blocks[0].plain_text(), "Привет");
    }
}
