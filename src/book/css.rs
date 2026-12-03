//! The part of a book's CSS that describes the text itself: italics, bold,
//! small caps, superscripts, alignment and the like, which many EPUBs set
//! through classes (`<span class="ital">`) rather than tags. Fonts, sizes,
//! colours and margins are left out on purpose: those follow the reader's
//! settings.

use std::collections::HashMap;

use scraper::{ElementRef, Selector};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VAlign {
    Baseline,
    Super,
    Sub,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    /// `left`, `start` or `justify`: the reader's own alignment.
    Normal,
    Center,
    Right,
}

/// The properties Kitap uses; `None` means the CSS did not set it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Decls {
    pub italic: Option<bool>,
    pub bold: Option<bool>,
    pub small_caps: Option<bool>,
    pub uppercase: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub mono: Option<bool>,
    pub valign: Option<VAlign>,
    pub align: Option<TextAlign>,
    /// `text-indent: 0` (true) or a positive indent (false).
    pub no_indent: Option<bool>,
    pub hidden: Option<bool>,
}

impl Decls {
    fn merge(&mut self, o: &Decls) {
        macro_rules! take {
            ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f; } )* };
        }
        take!(italic, bold, small_caps, uppercase, underline, strike, mono, valign, align, no_indent, hidden);
    }

    fn is_empty(&self) -> bool {
        *self == Decls::default()
    }

    /// Reads one `name: value` declaration.
    fn set(&mut self, name: &str, value: &str) {
        let v = value;
        let has = |w: &str| v.split(|c: char| c.is_whitespace() || c == ',').any(|t| t == w);
        match name {
            "font-style" => self.italic = Some(has("italic") || has("oblique")),
            "font-weight" => {
                self.bold = match v.parse::<u32>() {
                    Ok(n) => Some(n >= 600),
                    Err(_) if has("bold") || has("bolder") => Some(true),
                    Err(_) if has("normal") || has("lighter") => Some(false),
                    Err(_) => None,
                }
            }
            "font-variant" | "font-variant-caps" => self.small_caps = Some(v.contains("small-caps")),
            "text-transform" => self.uppercase = Some(has("uppercase")),
            "text-decoration" | "text-decoration-line" => {
                if has("none") {
                    self.underline = Some(false);
                    self.strike = Some(false);
                } else {
                    if has("underline") {
                        self.underline = Some(true);
                    }
                    if has("line-through") {
                        self.strike = Some(true);
                    }
                }
            }
            "font-family" => {
                let mono = ["monospace", "courier", "consolas", "menlo", "mono"].iter().any(|m| v.contains(m));
                if mono {
                    self.mono = Some(true);
                } else if has("serif") || has("sans-serif") {
                    self.mono = Some(false);
                }
            }
            "font" => {
                // Shorthand: only the style and weight words matter here.
                if has("italic") || has("oblique") {
                    self.italic = Some(true);
                }
                if has("bold") || has("bolder") || has("700") || has("800") || has("900") {
                    self.bold = Some(true);
                }
                if has("small-caps") {
                    self.small_caps = Some(true);
                }
            }
            "vertical-align" => {
                self.valign = match v {
                    "super" | "top" | "text-top" => Some(VAlign::Super),
                    "sub" => Some(VAlign::Sub),
                    "baseline" => Some(VAlign::Baseline),
                    _ => None,
                }
            }
            "text-align" => {
                self.align = match v {
                    "center" | "-webkit-center" => Some(TextAlign::Center),
                    "right" | "end" => Some(TextAlign::Right),
                    "left" | "start" | "justify" => Some(TextAlign::Normal),
                    _ => None,
                }
            }
            "text-indent" => {
                let num: String = v.chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+')).collect();
                self.no_indent = num.parse::<f32>().ok().map(|n| n <= 0.0);
            }
            "display" => self.hidden = Some(v == "none"),
            _ => {}
        }
    }
}

/// Parses a declaration block (`font-style: italic; text-align: center`)
/// into normal and `!important` declarations.
pub fn parse_decls(block: &str) -> (Decls, Decls) {
    let mut normal = Decls::default();
    let mut important = Decls::default();
    for decl in split_top(block, ';') {
        let Some((name, value)) = decl.split_once(':') else { continue };
        let name = name.trim().to_ascii_lowercase();
        let mut value = value.trim().to_ascii_lowercase();
        let is_important = value.ends_with("!important");
        if is_important {
            value.truncate(value.len() - "!important".len());
        }
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
        if is_important { &mut important } else { &mut normal }.set(&name, value);
    }
    (normal, important)
}

struct Rule {
    selector: Selector,
    /// (ids, classes / attributes / pseudo-classes, types), packed.
    specificity: u32,
    decls: Decls,
    important: Decls,
}

/// The rules of all the stylesheets one document uses, indexed the way
/// browsers do it: by the id, class or tag in the selector's last part.
#[derive(Default)]
pub struct Sheet {
    rules: Vec<Rule>,
    by_id: HashMap<String, Vec<usize>>,
    by_class: HashMap<String, Vec<usize>>,
    by_tag: HashMap<String, Vec<usize>>,
    universal: Vec<usize>,
}

impl Sheet {
    pub fn parse(css: &str) -> Sheet {
        let mut sheet = Sheet::default();
        sheet.add_rules(&strip_comments(css));
        sheet
    }

    fn add_rules(&mut self, css: &str) {
        let mut rest = css;
        loop {
            rest = rest.trim_start();
            if rest.is_empty() {
                return;
            }
            if let Some(at) = rest.strip_prefix('@') {
                let brace = find_top(at, '{');
                let semi = find_top(at, ';');
                match (brace, semi) {
                    (Some(b), s) if s.is_none_or(|s| b < s) => {
                        let prelude = at[..b].to_ascii_lowercase();
                        let end = block_end(&at[b..]).map_or(at.len(), |e| b + e);
                        let body = &at[b + 1..end.saturating_sub(1).max(b + 1)];
                        // Rules inside @media and @supports apply; @font-face, @page
                        // and the like carry nothing Kitap uses.
                        let nested = prelude.starts_with("media") || prelude.starts_with("supports");
                        if nested && !prelude.contains("print") && !prelude.contains("amzn-mobi") {
                            self.add_rules(body);
                        }
                        rest = &at[end..];
                    }
                    (_, Some(s)) => rest = &at[s + 1..],
                    _ => return,
                }
                continue;
            }
            let Some(b) = find_top(rest, '{') else { return };
            let selectors = &rest[..b];
            let end = block_end(&rest[b..]).map_or(rest.len(), |e| b + e);
            let body = &rest[b + 1..end.saturating_sub(1).max(b + 1)];
            rest = &rest[end..];
            let (decls, important) = parse_decls(body);
            if decls.is_empty() && important.is_empty() {
                continue;
            }
            for sel in split_top(selectors, ',') {
                let sel = sel.trim();
                if sel.is_empty() {
                    continue;
                }
                let Ok(selector) = Selector::parse(sel) else { continue };
                let mut decls = decls;
                let mut important = important;
                // `p { text-indent: 0 }` is the book's paragraph style, which the
                // reader's own indent setting replaces. Rules aimed at particular
                // paragraphs (`p.noindent`, `h2 + p`) are kept.
                if !targets_some(sel) {
                    decls.no_indent = None;
                    important.no_indent = None;
                }
                let i = self.rules.len();
                self.rules.push(Rule { selector, specificity: specificity(sel), decls, important });
                match index_key(sel) {
                    Key::Id(k) => self.by_id.entry(k).or_default().push(i),
                    Key::Class(k) => self.by_class.entry(k).or_default().push(i),
                    Key::Tag(k) => self.by_tag.entry(k).or_default().push(i),
                    Key::Any => self.universal.push(i),
                }
            }
        }
    }

    /// The declarations that apply to `el`, cascaded by specificity and source
    /// order, with its `style` attribute last.
    pub fn compute(&self, el: ElementRef, inline: Option<&str>) -> Decls {
        let mut out = Decls::default();
        let mut matched: Vec<usize> = Vec::new();
        if !self.rules.is_empty() {
            let e = el.value();
            let mut candidates: Vec<usize> = self.universal.clone();
            if let Some(v) = self.by_tag.get(&e.name().to_ascii_lowercase()) {
                candidates.extend_from_slice(v);
            }
            if let Some(v) = e.id().and_then(|id| self.by_id.get(&id.to_ascii_lowercase())) {
                candidates.extend_from_slice(v);
            }
            for class in e.classes() {
                if let Some(v) = self.by_class.get(&class.to_ascii_lowercase()) {
                    candidates.extend_from_slice(v);
                }
            }
            candidates.sort_unstable();
            candidates.dedup();
            matched = candidates.into_iter().filter(|&i| self.rules[i].selector.matches(&el)).collect();
            // Stable sort keeps source order among equal specificities.
            matched.sort_by_key(|&i| self.rules[i].specificity);
        }
        for &i in &matched {
            out.merge(&self.rules[i].decls);
        }
        let inline = inline.map(parse_decls);
        if let Some((normal, _)) = &inline {
            out.merge(normal);
        }
        for &i in &matched {
            out.merge(&self.rules[i].important);
        }
        if let Some((_, important)) = &inline {
            out.merge(important);
        }
        out
    }
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Walks `s`, calling `f(index, char, depth)` for characters outside quotes;
/// depth counts (), [] and {}. Stops when `f` returns true.
fn scan(s: &str, mut f: impl FnMut(usize, char, i32) -> bool) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            continue;
        }
        if f(i, c, depth) {
            return Some(i);
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn find_top(s: &str, ch: char) -> Option<usize> {
    scan(s, |_, c, d| c == ch && d == 0)
}

/// Given text starting at `{`, the index just past its matching `}`.
fn block_end(s: &str) -> Option<usize> {
    scan(s, |_, c, d| c == '}' && d == 1).map(|i| i + 1)
}

fn split_top(s: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    scan(s, |i, c, d| {
        if c == sep && d == 0 {
            parts.push(&s[start..i]);
            start = i + 1;
        }
        false
    });
    parts.push(&s[start..]);
    parts
}

/// Byte index where the selector's last compound part (after its last
/// combinator) starts.
fn last_compound(sel: &str) -> &str {
    let mut start = 0;
    let mut prev_combinator = false;
    scan(sel, |i, c, d| {
        if d == 0 && (c.is_whitespace() || matches!(c, '>' | '+' | '~')) {
            prev_combinator = true;
        } else if prev_combinator {
            start = i;
            prev_combinator = false;
        }
        false
    });
    &sel[start..]
}

fn ident(s: &str) -> String {
    s.chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '\\'))
        .filter(|&c| c != '\\')
        .collect::<String>()
        .to_ascii_lowercase()
}

enum Key {
    Id(String),
    Class(String),
    Tag(String),
    Any,
}

fn index_key(sel: &str) -> Key {
    let last = last_compound(sel);
    if let Some(i) = find_top(last, '#') {
        return Key::Id(ident(&last[i + 1..]));
    }
    if let Some(i) = find_top(last, '.') {
        return Key::Class(ident(&last[i + 1..]));
    }
    let tag = ident(last);
    if tag.is_empty() { Key::Any } else { Key::Tag(tag.rsplit('|').next().unwrap_or(&tag).to_owned()) }
}

/// Whether the selector picks out particular elements (a class, id,
/// attribute or pseudo-class on its last part, or a sibling combinator)
/// rather than every element of a type.
fn targets_some(sel: &str) -> bool {
    let last = last_compound(sel);
    scan(last, |_, c, d| d == 0 && matches!(c, '.' | '#' | '[' | ':')).is_some()
        || scan(sel, |_, c, d| d == 0 && matches!(c, '+' | '~')).is_some()
}

/// CSS specificity, counted from the selector's text.
fn specificity(sel: &str) -> u32 {
    let (mut a, mut b, mut c) = (0u32, 0u32, 0u32);
    let mut at_compound_start = true;
    let mut prev = ' ';
    scan(sel, |_, ch, d| {
        match ch {
            '#' => a += 1,
            '.' | '[' if d == 0 || ch == '.' => b += 1,
            ':' if prev != ':' && prev != '(' => b += 1,
            ' ' | '>' | '+' | '~' | '(' | ',' => at_compound_start = true,
            ch if at_compound_start && (ch.is_alphabetic() || ch == '_') && !matches!(prev, '.' | '#' | ':' | '-') => {
                c += 1;
                at_compound_start = false;
            }
            _ => {}
        }
        if !matches!(ch, ' ' | '>' | '+' | '~' | '(' | ',') {
            at_compound_start = false;
        }
        prev = ch;
        false
    });
    (a.min(255) << 16) | (b.min(255) << 8) | c.min(255)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scraper::Html;

    fn first<'a>(doc: &'a Html, sel: &str) -> ElementRef<'a> {
        doc.select(&Selector::parse(sel).unwrap()).next().unwrap()
    }

    #[test]
    fn specificity_counts() {
        assert_eq!(specificity("p"), 1);
        assert_eq!(specificity("p.a"), 0x101);
        assert_eq!(specificity("#x p.a.b"), 0x10201);
        assert_eq!(specificity("div > p:first-child"), 0x102);
        assert_eq!(specificity("h2 + p"), 2);
        assert_eq!(specificity("*"), 0);
    }

    #[test]
    fn cascade_and_index() {
        let css = r#"
            /* comment { } */
            @charset "utf-8";
            @font-face { font-family: X; src: url("a;b.otf"); }
            p { text-indent: 0; font-style: normal }
            .ital, .x::first-letter { font-style: italic }
            p.normal { font-style: normal }
            span.sc { font-variant: small-caps; text-transform: uppercase }
            h2 + p { text-indent: 0 }
            .right { text-align: right !important }
            @media print { .ital { font-weight: bold } }
            @media amzn-kf8, screen { .b { font-weight: 700 } }
        "#;
        let sheet = Sheet::parse(css);
        let doc = Html::parse_document(
            r#"<html><body><h2>H</h2><p id="a" class="ital b">x</p><p class="ital normal">y</p>
               <p class="right" style="text-align:left">z</p><span class="sc">s</span></body></html>"#,
        );
        let a = sheet.compute(first(&doc, "#a"), None);
        assert_eq!(a.italic, Some(true));
        assert_eq!(a.bold, Some(true), "@media screen applies, print does not");
        assert_eq!(a.no_indent, Some(true), "h2 + p targets the first paragraph");
        let y = sheet.compute(first(&doc, ".normal"), None);
        assert_eq!(y.italic, Some(false), "p.normal beats .ital");
        assert_eq!(y.no_indent, None, "bare `p` indent rules are the reader's to decide");
        let z = first(&doc, ".right");
        assert_eq!(sheet.compute(z, z.value().attr("style")).align, Some(TextAlign::Right), "!important beats inline");
        let sc = sheet.compute(first(&doc, ".sc"), None);
        assert_eq!((sc.small_caps, sc.uppercase), (Some(true), Some(true)));
    }

    #[test]
    fn declarations() {
        let (d, _) = parse_decls("font-weight: 600; vertical-align: super; display: none; font-family: 'Courier New', monospace");
        assert_eq!(d.bold, Some(true));
        assert_eq!(d.valign, Some(VAlign::Super));
        assert_eq!(d.hidden, Some(true));
        assert_eq!(d.mono, Some(true));
        let (d, _) = parse_decls("text-indent: 1.5em; font: italic 1em serif; text-decoration: underline line-through");
        assert_eq!(d.no_indent, Some(false));
        assert_eq!(d.italic, Some(true));
        assert_eq!((d.underline, d.strike), (Some(true), Some(true)));
    }
}
