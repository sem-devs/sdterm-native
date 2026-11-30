//! A small Markdown reader for the notes pane: headings, lists with check boxes, quotes, code and
//! the inline marks people actually use (bold, italic, code, links). It does not try to be all of
//! CommonMark; whatever it does not know is shown as the text it is.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading { level: u8, text: String },
    Paragraph(String),
    /// A list item. `line` is its line in the source, so a check box can be flipped there.
    Item { depth: usize, marker: String, text: String, check: Option<bool>, line: usize },
    Quote(String),
    Code(String),
    Rule,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Bold,
    Italic,
    Code,
    Strike,
    Link(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub range: Range<usize>,
    pub mark: Mark,
}

fn indent_of(line: &str) -> usize {
    let spaces = line.chars().take_while(|c| *c == ' ').count() + 4 * line.chars().take_while(|c| *c == '\t').count();
    spaces / 2
}

/// A list item: how deep it is, its marker ("•" or "3."), its check box if it has one, its text.
fn item_of(line: &str) -> Option<(usize, String, Option<bool>, String)> {
    let depth = indent_of(line);
    let rest = line.trim_start();
    let (marker, after) = if let Some(after) = ["- ", "* ", "+ "].iter().find_map(|m| rest.strip_prefix(m)) {
        ("\u{2022}".to_string(), after)
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let after = rest[digits..].strip_prefix(". ").or_else(|| rest[digits..].strip_prefix(") "))?;
        (format!("{}.", &rest[..digits]), after)
    };
    let (check, text) = if let Some(t) = after.strip_prefix("[ ] ") {
        (Some(false), t)
    } else if let Some(t) = after.strip_prefix("[x] ").or_else(|| after.strip_prefix("[X] ")) {
        (Some(true), t)
    } else {
        (None, after)
    };
    Some((depth, marker, check, text.trim().to_string()))
}

fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.len() >= 3 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '*') || t.chars().all(|c| c == '_'))
}

fn heading_of(line: &str) -> Option<(u8, &str)> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) {
        line[hashes..].strip_prefix(' ').map(|t| (hashes as u8, t.trim()))
    } else {
        None
    }
}

pub fn parse(src: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut code: Option<Vec<&str>> = None;
    let flush = |paragraph: &mut Vec<String>, blocks: &mut Vec<Block>| {
        if !paragraph.is_empty() {
            blocks.push(Block::Paragraph(paragraph.join(" ")));
            paragraph.clear();
        }
    };
    for (line_no, line) in src.lines().enumerate() {
        if let Some(lines) = code.as_mut() {
            if line.trim_start().starts_with("```") {
                blocks.push(Block::Code(lines.join("\n")));
                code = None;
            } else {
                lines.push(line);
            }
            continue;
        }
        if line.trim_start().starts_with("```") {
            flush(&mut paragraph, &mut blocks);
            code = Some(Vec::new());
        } else if line.trim().is_empty() {
            flush(&mut paragraph, &mut blocks);
        } else if let Some((level, text)) = heading_of(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading { level, text: text.to_string() });
        } else if is_rule(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Rule);
        } else if let Some((depth, marker, check, text)) = item_of(line) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Item { depth, marker, text, check, line: line_no });
        } else if let Some(quote) = line.trim_start().strip_prefix('>') {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Quote(quote.trim().to_string()));
        } else {
            paragraph.push(line.trim().to_string());
        }
    }
    // A code block nobody closed still shows what was written.
    if let Some(lines) = code {
        blocks.push(Block::Code(lines.join("\n")));
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

/// The text of a line with its marks taken out, and where each mark applies in what is left.
pub fn inline(text: &str) -> (String, Vec<Span>) {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut spans = Vec::new();
    let mut i = 0;
    // The first index at or after `from` where `pat` starts.
    let find = |from: usize, pat: &[char]| -> Option<usize> {
        (from..chars.len().saturating_sub(pat.len() - 1)).find(|&j| chars[j..j + pat.len()] == *pat)
    };
    while i < chars.len() {
        let c = chars[i];
        let mut handled = false;
        // A backslash makes the mark after it an ordinary character.
        if c == '\\' && chars.get(i + 1).is_some_and(|n| matches!(n, '*' | '_' | '`' | '[' | ']' | '\\' | '~')) {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '~' && chars.get(i + 1) == Some(&'~') {
            if let Some(end) = find(i + 2, &['~', '~']).filter(|&e| e > i + 2) {
                let start = out.len();
                out.extend(&chars[i + 2..end]);
                spans.push(Span { range: start..out.len(), mark: Mark::Strike });
                i = end + 2;
                continue;
            }
        }
        if c == '`' {
            if let Some(end) = find(i + 1, &['`']).filter(|&e| e > i + 1) {
                let start = out.len();
                out.extend(&chars[i + 1..end]);
                spans.push(Span { range: start..out.len(), mark: Mark::Code });
                i = end + 1;
                handled = true;
            }
        } else if c == '*' && chars.get(i + 1) == Some(&'*') {
            if let Some(end) = find(i + 2, &['*', '*']).filter(|&e| e > i + 2) {
                let start = out.len();
                out.extend(&chars[i + 2..end]);
                spans.push(Span { range: start..out.len(), mark: Mark::Bold });
                i = end + 2;
                handled = true;
            }
        } else if (c == '*' || c == '_') && chars.get(i + 1).is_some_and(|n| !n.is_whitespace()) {
            // `_` inside a word (snake_case) is not an emphasis mark.
            let word_inside = c == '_' && i > 0 && chars[i - 1].is_alphanumeric();
            if !word_inside {
                if let Some(end) = find(i + 1, &[c]).filter(|&e| e > i + 1 && !chars[e - 1].is_whitespace()) {
                    let start = out.len();
                    out.extend(&chars[i + 1..end]);
                    spans.push(Span { range: start..out.len(), mark: Mark::Italic });
                    i = end + 1;
                    handled = true;
                }
            }
        } else if c == '[' {
            if let Some(close) = find(i + 1, &[']']).filter(|&e| chars.get(e + 1) == Some(&'(')) {
                if let Some(end) = find(close + 2, &[')']) {
                    let label: String = chars[i + 1..close].iter().collect();
                    let url: String = chars[close + 2..end].iter().collect();
                    let start = out.len();
                    out.push_str(&label);
                    spans.push(Span { range: start..out.len(), mark: Mark::Link(url) });
                    i = end + 1;
                    handled = true;
                }
            }
        }
        if !handled {
            out.push(c);
            i += 1;
        }
    }
    (out, spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_lists_quotes_and_rules() {
        let blocks = parse("# Title\n\nSome text\nover two lines\n\n- one\n  - nested\n1. first\n> said\n---\n");
        assert_eq!(blocks[0], Block::Heading { level: 1, text: "Title".into() });
        assert_eq!(blocks[1], Block::Paragraph("Some text over two lines".into()));
        assert_eq!(
            blocks[2],
            Block::Item { depth: 0, marker: "\u{2022}".into(), text: "one".into(), check: None, line: 5 }
        );
        assert!(matches!(&blocks[3], Block::Item { depth: 1, text, .. } if text == "nested"));
        assert!(matches!(&blocks[4], Block::Item { marker, .. } if marker == "1."));
        assert_eq!(blocks[5], Block::Quote("said".into()));
        assert_eq!(blocks[6], Block::Rule);
    }

    #[test]
    fn a_hash_without_a_space_is_text() {
        assert_eq!(parse("#hashtag"), vec![Block::Paragraph("#hashtag".into())]);
        assert_eq!(parse("####### seven"), vec![Block::Paragraph("####### seven".into())]);
    }

    #[test]
    fn code_blocks_keep_their_lines_and_unclosed_ones_still_show() {
        assert_eq!(parse("```rust\nlet a = 1;\n\nlet b = 2;\n```\nafter"), vec![
            Block::Code("let a = 1;\n\nlet b = 2;".into()),
            Block::Paragraph("after".into())
        ]);
        assert_eq!(parse("```\nnever closed"), vec![Block::Code("never closed".into())]);
    }

    #[test]
    fn check_boxes_are_read_on_their_own_line_only() {
        let src = "- [ ] a\n- [x] b\ntext [ ] stays";
        let blocks = parse(src);
        assert!(matches!(&blocks[0], Block::Item { check: Some(false), line: 0, .. }));
        assert!(matches!(&blocks[1], Block::Item { check: Some(true), line: 1, .. }));
    }

    #[test]
    fn inline_marks_are_taken_out_and_located() {
        let (text, spans) = inline("a **bold** and *it* and `code` and [site](https://x.dev)");
        assert_eq!(text, "a bold and it and code and site");
        assert_eq!(&text[spans[0].range.clone()], "bold");
        assert_eq!(spans[0].mark, Mark::Bold);
        assert_eq!(&text[spans[1].range.clone()], "it");
        assert_eq!(spans[1].mark, Mark::Italic);
        assert_eq!(&text[spans[2].range.clone()], "code");
        assert_eq!(&text[spans[3].range.clone()], "site");
        assert_eq!(spans[3].mark, Mark::Link("https://x.dev".into()));
    }

    #[test]
    fn marks_that_are_not_closed_stay_as_typed() {
        for plain in ["2 * 3 = 6", "snake_case_name", "a `tick", "**open", "[no](link", "trailing *"] {
            let (text, spans) = inline(plain);
            assert_eq!(text, plain);
            assert!(spans.is_empty(), "{plain}");
        }
    }

    #[test]
    fn strike_through_and_escaped_marks() {
        let (text, spans) = inline("a ~~gone~~ b \\*not italic\\* c");
        assert_eq!(text, "a gone b *not italic* c");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].mark, Mark::Strike);
        assert_eq!(&text[spans[0].range.clone()], "gone");
        let (text, spans) = inline("~~open and a lone \\ backslash");
        assert_eq!(text, "~~open and a lone \\ backslash");
        assert!(spans.is_empty());
    }

    #[test]
    fn accents_and_emoji_keep_their_positions() {
        let (text, spans) = inline("perché **così** \u{1f600} `x`");
        assert_eq!(text, "perché così \u{1f600} x");
        assert_eq!(&text[spans[0].range.clone()], "così");
        assert_eq!(&text[spans[1].range.clone()], "x");
    }
}
