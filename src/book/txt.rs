//! Plain text loader with encoding detection and paragraph heuristics.

use super::{BlockBuilder, BlockKind, SpanStyle, TextBook, decode_text};

pub fn load(bytes: &[u8]) -> TextBook {
    let text = decode_text(bytes).replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = text.lines().collect();

    let non_empty: Vec<&&str> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
    let blank = lines.len() - non_empty.len();
    let avg_len = if non_empty.is_empty() {
        0.0
    } else {
        non_empty.iter().map(|l| l.chars().count()).sum::<usize>() as f32 / non_empty.len() as f32
    };
    // Hard-wrapped text (~70 columns with blank lines between paragraphs): join lines.
    let hard_wrapped = avg_len < 90.0 && blank * 5 >= non_empty.len().max(1) && non_empty.len() > 20;

    let mut b = BlockBuilder::new();
    let style = SpanStyle::default();
    for line in &lines {
        let t = line.trim();
        if t.is_empty() {
            b.flush(BlockKind::Paragraph);
            continue;
        }
        if is_heading(t) {
            b.flush(BlockKind::Paragraph);
            b.push_text(t, style);
            b.flush(BlockKind::Heading(2));
            continue;
        }
        if hard_wrapped {
            // An indented line inside a hard-wrapped paragraph starts a new paragraph.
            if line.starts_with([' ', '\t', '\u{3000}']) {
                b.flush(BlockKind::Paragraph);
            }
            b.push_text(t, style);
            b.push_text(" ", style);
        } else {
            b.push_text(t, style);
            b.flush(BlockKind::Paragraph);
        }
    }
    b.flush(BlockKind::Paragraph);

    let mut book = TextBook { blocks: b.blocks, ..Default::default() };
    book.toc_from_headings();
    book
}

fn is_heading(line: &str) -> bool {
    if line.chars().count() > 60 {
        return false;
    }
    let lower = line.to_lowercase();
    const WORDS: &[&str] = &[
        "chapter ", "part ", "book ", "prologue", "epilogue", "глава ", "часть ", "книга ", "пролог", "эпилог",
        "kapitel ", "chapitre ", "capitolo ", "capítulo ", "rozdział ",
    ];
    if WORDS.iter().any(|w| lower.starts_with(w) || lower == w.trim()) {
        return true;
    }
    // Lone roman numerals ("IV", "XII.") are typical chapter markers.
    let core = line.trim_end_matches('.');
    !core.is_empty() && core.len() <= 6 && core.chars().all(|c| "IVXLC".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_paragraph_per_line() {
        let book = load("Chapter 1\nFirst paragraph.\nSecond paragraph.\n".as_bytes());
        assert_eq!(book.blocks.len(), 3);
        assert_eq!(book.toc.len(), 1);
    }
}
