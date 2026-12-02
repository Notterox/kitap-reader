//! EPUB 2/3 loader: OPF spine + NCX / nav table of contents.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use anyhow::{Context as _, Result, anyhow};
use scraper::node::Element;

use super::html::{HtmlConverter, decode_data_uri};
use super::{TextBook, TocEntry, parent_dir, resolve_path};

type Archive = zip::ZipArchive<BufReader<File>>;

fn read_entry(zip: &mut Archive, name: &str) -> Option<Vec<u8>> {
    let mut f = zip.by_name(name).ok()?;
    let mut buf = Vec::with_capacity(f.size() as usize);
    f.read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Some archives store names with different case or a leading slash; fall back to a scan.
fn read_entry_lenient(zip: &mut Archive, name: &str) -> Option<Vec<u8>> {
    if let Some(data) = read_entry(zip, name) {
        return Some(data);
    }
    let wanted = name.trim_start_matches('/').to_lowercase();
    let actual = zip
        .file_names()
        .filter_map(Result::ok)
        .find(|n| n.trim_start_matches('/').to_lowercase() == wanted)?
        .into_owned();
    read_entry(zip, &actual)
}

fn xml_options<'a>() -> roxmltree::ParsingOptions<'a> {
    roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }
}

struct ManifestItem {
    href: String,
    media_type: String,
    properties: String,
}

pub fn load(path: &Path) -> Result<TextBook> {
    let file = File::open(path)?;
    let mut zip = zip::ZipArchive::new(BufReader::new(file)).context("not a valid EPUB (zip) file")?;

    // container.xml → OPF path
    let container = read_entry_lenient(&mut zip, "META-INF/container.xml")
        .ok_or_else(|| anyhow!("META-INF/container.xml is missing"))?;
    let container = super::decode_xml(&container);
    let cdoc = roxmltree::Document::parse_with_options(&container, xml_options())?;
    let opf_path = cdoc
        .descendants()
        .find(|n| n.tag_name().name() == "rootfile")
        .and_then(|n| n.attribute("full-path"))
        .ok_or_else(|| anyhow!("no rootfile in container.xml"))?
        .to_owned();
    let opf_dir = parent_dir(&opf_path).to_owned();

    let opf = read_entry_lenient(&mut zip, &opf_path).ok_or_else(|| anyhow!("OPF file {opf_path} missing"))?;
    let opf = super::decode_xml(&opf);
    let odoc = roxmltree::Document::parse_with_options(&opf, xml_options())?;

    let mut title = String::new();
    let mut authors = Vec::new();
    let mut manifest: HashMap<String, ManifestItem> = HashMap::new();
    let mut spine: Vec<String> = Vec::new();
    let mut ncx_id: Option<String> = None;
    let mut cover_id: Option<String> = None;

    for node in odoc.descendants() {
        match node.tag_name().name() {
            "title" if title.is_empty() => title = node.text().unwrap_or("").trim().to_owned(),
            "creator" => {
                if let Some(t) = node.text() {
                    let t = t.trim();
                    if !t.is_empty() {
                        authors.push(t.to_owned());
                    }
                }
            }
            "item" => {
                if let (Some(id), Some(href)) = (node.attribute("id"), node.attribute("href")) {
                    manifest.insert(
                        id.to_owned(),
                        ManifestItem {
                            href: resolve_path(&opf_dir, href),
                            media_type: node.attribute("media-type").unwrap_or("").to_owned(),
                            properties: node.attribute("properties").unwrap_or("").to_owned(),
                        },
                    );
                }
            }
            "meta" if node.attribute("name") == Some("cover") => cover_id = node.attribute("content").map(str::to_owned),
            "spine" => ncx_id = node.attribute("toc").map(str::to_owned),
            "itemref" => {
                if node.attribute("linear") != Some("no") {
                    if let Some(idref) = node.attribute("idref") {
                        spine.push(idref.to_owned());
                    }
                }
            }
            _ => {}
        }
    }

    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let mut chapter_start: HashMap<String, usize> = HashMap::new();
    let mut anchors: HashMap<String, usize> = HashMap::new();

    // Chapter documents in reading order.
    let mut chapter_data = Vec::new();
    for idref in &spine {
        let Some(item) = manifest.get(idref) else { continue };
        let is_html = item.media_type.contains("html") || item.media_type.is_empty() || item.href.ends_with("htm");
        if is_html {
            if let Some(data) = read_entry_lenient(&mut zip, &item.href) {
                chapter_data.push((item.href.clone(), super::decode_xml(&data)));
            }
        }
    }

    let blocks = {
        let zip_ref = &mut zip;
        let images_ref = &mut images;
        // The resolver needs to know the directory of the chapter being converted;
        // it reads it through a shared cell updated between chapters.
        let dir_cell = std::cell::RefCell::new(String::new());
        let mut resolver = |e: &Element| -> Option<String> {
            let src = e.attr("src").or_else(|| e.attr("href"))?;
            if src.starts_with("data:") {
                let key = format!("data:{}", images_ref.len());
                images_ref.insert(key.clone(), decode_data_uri(src)?);
                return Some(key);
            }
            let full = resolve_path(&dir_cell.borrow(), src.split('#').next().unwrap_or(src));
            if !images_ref.contains_key(&full) {
                let data = read_entry_lenient(zip_ref, &full)?;
                images_ref.insert(full.clone(), data);
            }
            Some(full)
        };
        let mut conv = HtmlConverter::new(&mut resolver);
        for (href, text) in chapter_data {
            *dir_cell.borrow_mut() = parent_dir(&href).to_owned();
            chapter_start.insert(href.clone(), conv.b.next_index());
            conv.anchors.clear();
            conv.convert(&text);
            for (id, idx) in conv.anchors.drain() {
                anchors.insert(format!("{href}#{id}"), idx);
            }
        }
        std::mem::take(&mut conv.b.blocks)
    };

    let mut book = TextBook {
        title,
        author: (!authors.is_empty()).then(|| authors.join(", ")),
        blocks,
        toc: Vec::new(),
        images,
        cover: None,
    };
    // EPUB 3 marks the cover with properties="cover-image", EPUB 2 with <meta name="cover">.
    let cover_href = manifest
        .values()
        .find(|m| m.properties.split_whitespace().any(|p| p == "cover-image"))
        .or_else(|| cover_id.as_ref().and_then(|id| manifest.get(id)))
        .filter(|m| m.media_type.starts_with("image/"))
        .map(|m| m.href.clone());
    if let Some(href) = cover_href {
        book.cover = read_entry_lenient(&mut zip, &href);
    }

    let target_of = |href: &str| -> Option<usize> {
        let (file, frag) = match href.split_once('#') {
            Some((f, frag)) => (f, Some(frag)),
            None => (href, None),
        };
        if let Some(frag) = frag {
            if let Some(i) = anchors.get(&format!("{file}#{frag}")) {
                return Some(*i);
            }
        }
        chapter_start.get(file).copied()
    };

    // EPUB 3 navigation document first, then EPUB 2 NCX.
    let nav = manifest.values().find(|m| m.properties.split_whitespace().any(|p| p == "nav"));
    if let Some(nav) = nav {
        if let Some(data) = read_entry_lenient(&mut zip, &nav.href) {
            book.toc = parse_nav(&super::decode_xml(&data), parent_dir(&nav.href), &target_of);
        }
    }
    if book.toc.is_empty() {
        let ncx = ncx_id
            .as_ref()
            .and_then(|id| manifest.get(id))
            .or_else(|| manifest.values().find(|m| m.media_type == "application/x-dtbncx+xml"));
        if let Some(ncx) = ncx {
            if let Some(data) = read_entry_lenient(&mut zip, &ncx.href) {
                book.toc = parse_ncx(&super::decode_xml(&data), parent_dir(&ncx.href), &target_of);
            }
        }
    }
    if book.toc.is_empty() {
        book.toc_from_headings();
    }
    Ok(book)
}

fn parse_ncx(text: &str, dir: &str, target_of: &dyn Fn(&str) -> Option<usize>) -> Vec<TocEntry> {
    let Ok(doc) = roxmltree::Document::parse_with_options(text, xml_options()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let Some(nav_map) = doc.descendants().find(|n| n.tag_name().name() == "navMap") else {
        return out;
    };
    fn walk(
        node: roxmltree::Node,
        level: usize,
        dir: &str,
        target_of: &dyn Fn(&str) -> Option<usize>,
        out: &mut Vec<TocEntry>,
    ) {
        for child in node.children().filter(|c| c.tag_name().name() == "navPoint") {
            let label = child
                .descendants()
                .find(|n| n.tag_name().name() == "text")
                .and_then(|n| n.text())
                .unwrap_or("")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let src = child
                .children()
                .find(|n| n.tag_name().name() == "content")
                .and_then(|n| n.attribute("src"));
            if let Some(target) = src.and_then(|s| target_of(&resolve_href(dir, s))) {
                out.push(TocEntry { title: label, level, target });
            }
            walk(child, level + 1, dir, target_of, out);
        }
    }
    walk(nav_map, 0, dir, target_of, &mut out);
    out
}

fn parse_nav(text: &str, dir: &str, target_of: &dyn Fn(&str) -> Option<usize>) -> Vec<TocEntry> {
    use scraper::{ElementRef, Html, Selector};
    let doc = Html::parse_document(text);
    let Ok(sel) = Selector::parse("nav") else {
        return Vec::new();
    };
    let nav = doc
        .select(&sel)
        .find(|n| n.value().attrs().any(|(k, v)| k.ends_with("type") && v.split_whitespace().any(|t| t == "toc")))
        .or_else(|| doc.select(&sel).next());
    let Some(nav) = nav else {
        return Vec::new();
    };
    let mut out = Vec::new();
    fn walk(el: ElementRef, level: usize, dir: &str, target_of: &dyn Fn(&str) -> Option<usize>, out: &mut Vec<TocEntry>) {
        for child in el.children().filter_map(ElementRef::wrap) {
            match child.value().name() {
                "ol" | "ul" => walk(child, level, dir, target_of, out),
                "li" => {
                    let link = child.children().filter_map(ElementRef::wrap).find(|c| matches!(c.value().name(), "a" | "span"));
                    if let Some(a) = link {
                        let title = a.text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
                        if let Some(target) = a.value().attr("href").and_then(|h| target_of(&resolve_href(dir, h))) {
                            out.push(TocEntry { title, level, target });
                        }
                    }
                    for sub in child.children().filter_map(ElementRef::wrap) {
                        if matches!(sub.value().name(), "ol" | "ul") {
                            walk(sub, level + 1, dir, target_of, out);
                        }
                    }
                }
                _ => walk(child, level, dir, target_of, out),
            }
        }
    }
    walk(nav, 0, dir, target_of, &mut out);
    out
}

fn resolve_href(dir: &str, href: &str) -> String {
    match href.split_once('#') {
        Some((file, frag)) if file.is_empty() => format!("{dir}#{frag}"),
        Some((file, frag)) => format!("{}#{frag}", resolve_path(dir, file)),
        None => resolve_path(dir, href),
    }
}
