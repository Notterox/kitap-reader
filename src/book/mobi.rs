//! MOBI / AZW / PRC loader (unencrypted books only). The text is HTML-like
//! markup, so it goes through the shared HTML converter.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, anyhow, bail};
use scraper::node::Element;

use super::TextBook;
use super::html::HtmlConverter;

pub fn load(path: &Path) -> Result<TextBook> {
    let m = mobi::Mobi::from_path(path).map_err(|e| anyhow!("cannot read MOBI file: {e:?}"))?;
    if !matches!(m.encryption(), mobi::headers::Encryption::No) {
        bail!("this MOBI book is DRM-protected");
    }
    let html = m.content_as_string_lossy();
    let records: Vec<Vec<u8>> = m.image_records().iter().map(|r| r.content.to_vec()).collect();

    let mut images: HashMap<String, Vec<u8>> = HashMap::new();
    let blocks = {
        let mut resolver = |e: &Element| -> Option<String> {
            let idx: usize = e.attr("recindex")?.trim().parse().ok()?;
            let key = format!("rec{idx}");
            if !images.contains_key(&key) {
                images.insert(key.clone(), records.get(idx.checked_sub(1)?)?.clone());
            }
            Some(key)
        };
        let mut conv = HtmlConverter::new(&mut resolver);
        conv.convert(&html);
        conv.b.blocks
    };
    let mut book = TextBook { title: m.title(), author: m.author(), blocks, toc: Vec::new(), images, cover: None };
    book.toc_from_headings();
    Ok(book)
}
