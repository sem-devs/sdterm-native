//! The document of the notes pane: paragraphs, headings, lists, quotes and code, with bold, italic,
//! code and strike-through inside them. The editor works on this, so what you see is what you get:
//! there is no markup to type or to look at.
//!
//! It is stored as Markdown (that is what `Pane::body` holds, so a note stays a readable text file and
//! the notes written before this editor open as they were), and `to_markdown` and `from_markdown` turn
//! one into the other without losing anything the editor can make.

use crate::markdown::{self, Block as MdBlock, Mark};

pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
pub const CODE: u8 = 4;
pub const STRIKE: u8 = 8;

/// A piece of text with one style.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub style: u8,
    pub link: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Paragraph,
    /// 1 to 3.
    Heading(u8),
    Bullet,
    Numbered,
    Check(bool),
    Quote,
    /// One line of code: the lines of a code block are blocks one after another.
    Code,
    Rule,
}

impl Kind {
    pub fn is_list(self) -> bool {
        matches!(self, Kind::Bullet | Kind::Numbered | Kind::Check(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: Kind,
    /// How far in a list item is: 0 to 3.
    pub indent: u8,
    pub runs: Vec<Run>,
}

/// A place in the text: the block, and the number of characters (not bytes) before it in the block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub block: usize,
    pub off: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    pub blocks: Vec<Block>,
}

impl Block {
    pub fn empty(kind: Kind) -> Block {
        Block { kind, indent: 0, runs: Vec::new() }
    }

    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }

    pub fn len(&self) -> usize {
        self.runs.iter().map(|r| r.text.chars().count()).sum()
    }

    /// Makes a run boundary at character `off` and says which run starts there (the number of runs if
    /// `off` is the end).
    fn split_at(&mut self, off: usize) -> usize {
        let mut seen = 0;
        for i in 0..self.runs.len() {
            let n = self.runs[i].text.chars().count();
            if off == seen {
                return i;
            }
            if off < seen + n {
                let at = self.runs[i].text.char_indices().nth(off - seen).map_or(self.runs[i].text.len(), |(b, _)| b);
                let tail = self.runs[i].text.split_off(at);
                let (style, link) = (self.runs[i].style, self.runs[i].link.clone());
                self.runs.insert(i + 1, Run { text: tail, style, link });
                return i + 1;
            }
            seen += n;
        }
        self.runs.len()
    }

    /// Joins neighbours that look the same and drops what is empty.
    fn tidy(&mut self) {
        self.runs.retain(|r| !r.text.is_empty());
        let mut out: Vec<Run> = Vec::with_capacity(self.runs.len());
        for run in self.runs.drain(..) {
            match out.last_mut() {
                Some(last) if last.style == run.style && last.link == run.link => last.text.push_str(&run.text),
                _ => out.push(run),
            }
        }
        self.runs = out;
    }

    /// The style of the character before `off`, or of the first one when `off` is the start.
    fn style_near(&self, off: usize) -> (u8, Option<String>) {
        let mut seen = 0;
        let mut first = None;
        for r in &self.runs {
            first.get_or_insert((r.style, r.link.clone()));
            seen += r.text.chars().count();
            if seen >= off.max(1) {
                return (r.style, r.link.clone());
            }
        }
        self.runs.last().map(|r| (r.style, r.link.clone())).or(first).unwrap_or((0, None))
    }
}

impl Doc {
    pub fn new() -> Doc {
        Doc { blocks: vec![Block::empty(Kind::Paragraph)] }
    }

    pub fn end(&self) -> Pos {
        let last = self.blocks.len() - 1;
        Pos { block: last, off: self.blocks[last].len() }
    }

    pub fn clamp(&self, p: Pos) -> Pos {
        let block = p.block.min(self.blocks.len() - 1);
        Pos { block, off: p.off.min(self.blocks[block].len()) }
    }

    /// Writes `text` (no line breaks) at `at`. With `style` it is written in that style; without,
    /// it takes the style of what is before it, the way a word processor does.
    pub fn insert(&mut self, at: Pos, text: &str, style: Option<u8>) -> Pos {
        let at = self.clamp(at);
        if text.is_empty() || self.blocks[at.block].kind == Kind::Rule {
            return at;
        }
        let n = text.chars().count();
        let block = &mut self.blocks[at.block];
        let (inherited, link) = block.style_near(at.off);
        let idx = block.split_at(at.off);
        let run = Run { text: text.to_string(), style: style.unwrap_or(inherited), link: if style.is_none() { link } else { None } };
        block.runs.insert(idx, run);
        block.tidy();
        Pos { block: at.block, off: at.off + n }
    }

    /// Writes text that may hold line breaks: each one starts a new block.
    pub fn insert_text(&mut self, at: Pos, text: &str, style: Option<u8>) -> Pos {
        let mut at = self.clamp(at);
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                at = self.enter(at);
            }
            at = self.insert(at, line, style);
        }
        at
    }

    /// Takes out what is between `a` and `b`, joining the blocks it ran across. Returns where the
    /// text now continues.
    pub fn delete(&mut self, a: Pos, b: Pos) -> Pos {
        let (a, b) = (self.clamp(a.min(b)), self.clamp(a.max(b)));
        if a == b {
            return a;
        }
        if a.block == b.block {
            let block = &mut self.blocks[a.block];
            let i = block.split_at(a.off);
            let j = block.split_at(b.off);
            block.runs.drain(i..j);
            block.tidy();
            return a;
        }
        let tail = {
            let last = &mut self.blocks[b.block];
            let j = last.split_at(b.off);
            last.runs.split_off(j)
        };
        {
            let first = &mut self.blocks[a.block];
            let i = first.split_at(a.off);
            first.runs.truncate(i);
            // A rule has no text to join to.
            if first.kind != Kind::Rule {
                first.runs.extend(tail);
            }
            first.tidy();
        }
        self.blocks.drain(a.block + 1..=b.block);
        a
    }

    /// Enter: ends the block here and starts another. In an empty list item, quote or code line it
    /// ends the list instead.
    pub fn enter(&mut self, at: Pos) -> Pos {
        let at = self.clamp(at);
        let kind = self.blocks[at.block].kind;
        let empty = self.blocks[at.block].len() == 0;
        if empty && (kind.is_list() || matches!(kind, Kind::Quote | Kind::Code)) {
            self.blocks[at.block].kind = Kind::Paragraph;
            self.blocks[at.block].indent = 0;
            return at;
        }
        let tail = {
            let block = &mut self.blocks[at.block];
            let i = block.split_at(at.off);
            block.runs.split_off(i)
        };
        let next_kind = match kind {
            Kind::Heading(_) | Kind::Rule => Kind::Paragraph,
            Kind::Check(_) => Kind::Check(false),
            other => other,
        };
        let indent = self.blocks[at.block].indent;
        let mut next = Block { kind: next_kind, indent: if kind.is_list() { indent } else { 0 }, runs: tail };
        next.tidy();
        // Splitting a rule only adds a paragraph after it.
        self.blocks.insert(at.block + 1, next);
        Pos { block: at.block + 1, off: 0 }
    }

    /// Backspace: the character before, or at the start of a block what the block is (a list item
    /// becomes a paragraph) and then the join with the one before.
    pub fn backspace(&mut self, at: Pos) -> Pos {
        let at = self.clamp(at);
        if at.off > 0 {
            return self.delete(Pos { block: at.block, off: at.off - 1 }, at);
        }
        let block = &mut self.blocks[at.block];
        if block.kind != Kind::Paragraph && block.kind != Kind::Rule {
            block.kind = Kind::Paragraph;
            block.indent = 0;
            return at;
        }
        if at.block == 0 {
            return at;
        }
        let before = at.block - 1;
        if self.blocks[before].kind == Kind::Rule || (self.blocks[at.block].kind == Kind::Rule) {
            // A rule is removed whole, from either side.
            let rule_before = self.blocks[before].kind == Kind::Rule;
            self.blocks.remove(if rule_before { before } else { at.block });
            // The caret stays at the start of the line below the rule, or goes to the end of the one above it.
            return if rule_before {
                Pos { block: before, off: 0 }
            } else {
                Pos { block: before, off: self.blocks[before].len() }
            };
        }
        let join = Pos { block: before, off: self.blocks[before].len() };
        self.delete(join, at)
    }

    /// Delete: the character after.
    pub fn delete_forward(&mut self, at: Pos) -> Pos {
        let at = self.clamp(at);
        if at.off < self.blocks[at.block].len() {
            return self.delete(at, Pos { block: at.block, off: at.off + 1 });
        }
        if at.block + 1 < self.blocks.len() && self.blocks[at.block + 1].kind != Kind::Rule {
            return self.delete(at, Pos { block: at.block + 1, off: 0 });
        }
        at
    }

    /// The style of what is before `p`.
    pub fn style_at(&self, p: Pos) -> u8 {
        let p = self.clamp(p);
        self.blocks[p.block].style_near(p.off).0
    }

    /// Sets `bit` on everything between `a` and `b`, or takes it off when all of it already has it.
    /// Returns whether the text now has it.
    pub fn toggle_style(&mut self, a: Pos, b: Pos, bit: u8) -> bool {
        let (a, b) = (self.clamp(a.min(b)), self.clamp(a.max(b)));
        let ranges: Vec<(usize, usize, usize)> = (a.block..=b.block)
            .map(|i| (i, if i == a.block { a.off } else { 0 }, if i == b.block { b.off } else { self.blocks[i].len() }))
            .filter(|(_, from, to)| from < to)
            .collect();
        let all_set = ranges.iter().all(|&(i, from, to)| {
            let block = &mut self.blocks[i];
            let (x, y) = (block.split_at(from), block.split_at(to));
            block.runs[x..y].iter().all(|r| r.style & bit != 0)
        });
        for (i, from, to) in ranges {
            let block = &mut self.blocks[i];
            let (x, y) = (block.split_at(from), block.split_at(to));
            for run in &mut block.runs[x..y] {
                if all_set {
                    run.style &= !bit;
                } else {
                    run.style |= bit;
                }
            }
            block.tidy();
        }
        !all_set
    }

    /// Makes block `i` a block of `kind`; one that already is returns to a paragraph.
    pub fn set_kind(&mut self, i: usize, kind: Kind) {
        let i = i.min(self.blocks.len() - 1);
        let block = &mut self.blocks[i];
        let same = match (block.kind, kind) {
            (Kind::Check(_), Kind::Check(_)) => true,
            (a, b) => a == b,
        };
        block.kind = if same { Kind::Paragraph } else { kind };
        if !block.kind.is_list() {
            block.indent = 0;
        }
        if block.kind == Kind::Rule {
            block.runs.clear();
        }
    }

    pub fn indent(&mut self, i: usize, by: i8) {
        let i = i.min(self.blocks.len() - 1);
        let block = &mut self.blocks[i];
        if block.kind.is_list() {
            block.indent = (block.indent as i8 + by).clamp(0, 3) as u8;
        }
    }

    /// What is between `a` and `b` as plain text, blocks on lines of their own.
    pub fn text_between(&self, a: Pos, b: Pos) -> String {
        let (a, b) = (self.clamp(a.min(b)), self.clamp(a.max(b)));
        let mut out = Vec::new();
        for i in a.block..=b.block {
            let text = self.blocks[i].text();
            let chars: Vec<char> = text.chars().collect();
            let from = if i == a.block { a.off } else { 0 };
            let to = if i == b.block { b.off } else { chars.len() };
            out.push(chars[from.min(chars.len())..to.min(chars.len())].iter().collect::<String>());
        }
        out.join("\n")
    }

    /// Typing "- ", "1. ", "# ", "> " or "[] " on an empty line turns the line into what it asks for, as
    /// word processors do. Returns where the caret goes, when it did.
    pub fn autoformat(&mut self, at: Pos) -> Option<Pos> {
        let at = self.clamp(at);
        let block = &self.blocks[at.block];
        if block.kind != Kind::Paragraph {
            return None;
        }
        let text = block.text();
        if at.off != text.chars().count() || !text.ends_with(' ') {
            return None;
        }
        let marker = text.trim_end();
        let kind = match marker {
            "-" | "*" | "+" => Kind::Bullet,
            "[]" | "[ ]" => Kind::Check(false),
            "#" => Kind::Heading(1),
            "##" => Kind::Heading(2),
            "###" => Kind::Heading(3),
            ">" => Kind::Quote,
            m if m.len() >= 2 && m.ends_with('.') && m[..m.len() - 1].chars().all(|c| c.is_ascii_digit()) => Kind::Numbered,
            _ => return None,
        };
        self.blocks[at.block].runs.clear();
        self.blocks[at.block].kind = kind;
        Some(Pos { block: at.block, off: 0 })
    }

    /// The address of the link the character before `p` belongs to, if it does.
    pub fn link_at(&self, p: Pos) -> Option<String> {
        let p = self.clamp(p);
        let block = &self.blocks[p.block];
        let mut seen = 0;
        for run in &block.runs {
            seen += run.text.chars().count();
            if seen >= p.off.max(1) {
                return run.link.clone();
            }
        }
        None
    }

    /// The number a numbered item shows: its place among the numbered items right above it.
    pub fn number_of(&self, i: usize) -> usize {
        let indent = self.blocks[i].indent;
        let mut n = 1;
        let mut j = i;
        while j > 0 {
            j -= 1;
            let b = &self.blocks[j];
            if b.kind == Kind::Numbered && b.indent == indent {
                n += 1;
            } else if b.kind.is_list() && b.indent > indent {
                continue;
            } else {
                break;
            }
        }
        n
    }

    // ---- Markdown --------------------------------------------------------------------------

    pub fn from_markdown(src: &str) -> Doc {
        let mut blocks = Vec::new();
        for md in markdown::parse(src) {
            match md {
                MdBlock::Heading { level, text } => blocks.push(Block { kind: Kind::Heading(level.min(3)), indent: 0, runs: runs_of(&text) }),
                MdBlock::Paragraph(text) => {
                    // A line of its own marker stands for an empty paragraph.
                    let runs = if text.trim() == "\u{200b}" { Vec::new() } else { runs_of(&text) };
                    blocks.push(Block { kind: Kind::Paragraph, indent: 0, runs });
                }
                MdBlock::Item { depth, marker, text, check, .. } => {
                    let kind = match check {
                        Some(done) => Kind::Check(done),
                        None if marker.ends_with('.') => Kind::Numbered,
                        None => Kind::Bullet,
                    };
                    blocks.push(Block { kind, indent: depth.min(3) as u8, runs: runs_of(&text) });
                }
                MdBlock::Quote(text) => blocks.push(Block { kind: Kind::Quote, indent: 0, runs: runs_of(&text) }),
                MdBlock::Code(code) => {
                    for line in code.split('\n') {
                        let runs = if line.is_empty() { Vec::new() } else { vec![Run { text: line.to_string(), style: 0, link: None }] };
                        blocks.push(Block { kind: Kind::Code, indent: 0, runs });
                    }
                }
                MdBlock::Rule => blocks.push(Block::empty(Kind::Rule)),
            }
        }
        if blocks.is_empty() {
            blocks.push(Block::empty(Kind::Paragraph));
        }
        Doc { blocks }
    }

    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        let mut i = 0;
        let mut previous: Option<Kind> = None;
        while i < self.blocks.len() {
            let b = &self.blocks[i];
            let mut piece = match b.kind {
                Kind::Code => {
                    // The lines of a code block go in one fence.
                    let mut lines = Vec::new();
                    while i < self.blocks.len() && self.blocks[i].kind == Kind::Code {
                        lines.push(self.blocks[i].text());
                        i += 1;
                    }
                    i -= 1;
                    format!("```\n{}\n```", lines.join("\n"))
                }
                Kind::Rule => "---".to_string(),
                Kind::Heading(n) => format!("{} {}", "#".repeat(n as usize), inline_of(&b.runs)),
                Kind::Paragraph => {
                    if b.runs.is_empty() { "\u{200b}".to_string() } else { inline_of(&b.runs) }
                }
                Kind::Quote => format!("> {}", inline_of(&b.runs)),
                Kind::Bullet => format!("{}- {}", "  ".repeat(b.indent as usize), inline_of(&b.runs)),
                Kind::Numbered => format!("{}{}. {}", "  ".repeat(b.indent as usize), self.number_of(i), inline_of(&b.runs)),
                Kind::Check(done) => format!("{}- [{}] {}", "  ".repeat(b.indent as usize), if done { "x" } else { " " }, inline_of(&b.runs)),
            };
            if let Some(prev) = previous {
                let tight = (prev.is_list() && b.kind.is_list()) || (prev == Kind::Quote && b.kind == Kind::Quote);
                out.push_str(if tight { "\n" } else { "\n\n" });
            }
            out.push_str(&std::mem::take(&mut piece));
            previous = Some(if b.kind == Kind::Code { Kind::Code } else { b.kind });
            i += 1;
        }
        out
    }
}

impl Default for Doc {
    fn default() -> Self {
        Doc::new()
    }
}

/// The runs of a line of Markdown text.
fn runs_of(text: &str) -> Vec<Run> {
    let (plain, spans) = markdown::inline(text);
    let mut runs = Vec::new();
    let mut at = 0;
    let push = |runs: &mut Vec<Run>, from: usize, to: usize, style: u8, link: Option<String>| {
        if from < to {
            runs.push(Run { text: plain[from..to].to_string(), style, link });
        }
    };
    for span in spans {
        push(&mut runs, at, span.range.start, 0, None);
        let (style, link) = match span.mark {
            Mark::Bold => (BOLD, None),
            Mark::Italic => (ITALIC, None),
            Mark::Code => (CODE, None),
            Mark::Strike => (STRIKE, None),
            Mark::Link(url) => (0, Some(url)),
        };
        push(&mut runs, span.range.start, span.range.end, style, link);
        at = span.range.end;
    }
    push(&mut runs, at, plain.len(), 0, None);
    let mut block = Block { kind: Kind::Paragraph, indent: 0, runs };
    block.tidy();
    block.runs
}

/// A line of Markdown for some runs, with what would be read as marks written out so that it comes
/// back as the text it is.
fn inline_of(runs: &[Run]) -> String {
    let mut out = String::new();
    for run in runs {
        let mut text = String::new();
        for c in run.text.chars() {
            if run.style & CODE == 0 && matches!(c, '*' | '_' | '`' | '[' | ']' | '\\' | '~') {
                text.push('\\');
            }
            text.push(c);
        }
        if let Some(url) = &run.link {
            out.push_str(&format!("[{text}]({url})"));
            continue;
        }
        if run.style & CODE != 0 && !run.text.contains('`') {
            text = format!("`{}`", run.text);
        }
        if run.style & BOLD != 0 {
            text = format!("**{text}**");
        }
        if run.style & ITALIC != 0 {
            text = format!("*{text}*");
        }
        if run.style & STRIKE != 0 {
            text = format!("~~{text}~~");
        }
        out.push_str(&text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(block: usize, off: usize) -> Pos {
        Pos { block, off }
    }

    fn text(doc: &Doc) -> Vec<String> {
        doc.blocks.iter().map(Block::text).collect()
    }

    #[test]
    fn a_note_survives_the_trip_to_markdown_and_back() {
        let src = "# Title\n\nSome **bold**, *italic*, `code`, ~~gone~~ and a [link](https://x.dev) in a paragraph.\n\n- one\n  - nested\n- [ ] to do\n- [x] done\n\n1. first\n2. second\n\n> a quote\n\n```\nlet a = 1;\nlet b = 2;\n```\n\n---\n\nThe end";
        let doc = Doc::from_markdown(src);
        let again = Doc::from_markdown(&doc.to_markdown());
        assert_eq!(doc, again);
        assert_eq!(doc.to_markdown(), again.to_markdown());
        assert_eq!(doc.blocks[0].kind, Kind::Heading(1));
        assert!(doc.blocks[1].runs.iter().any(|r| r.style == BOLD && r.text == "bold"));
        assert!(doc.blocks[1].runs.iter().any(|r| r.link.as_deref() == Some("https://x.dev")));
        assert_eq!(doc.blocks[3].indent, 1);
        assert_eq!(doc.blocks[4].kind, Kind::Check(false));
        assert_eq!(doc.blocks[5].kind, Kind::Check(true));
        assert_eq!(doc.blocks.iter().filter(|b| b.kind == Kind::Code).count(), 2);
    }

    #[test]
    fn empty_paragraphs_and_marks_typed_as_text_come_back() {
        let mut doc = Doc::new();
        let end = doc.insert(p(0, 0), "2 * 3 * 4 = 24, snake_case, [x] and `tick`", Some(0));
        let end = doc.enter(end);
        let end = doc.enter(end);
        doc.insert(end, "after two empty lines", None);
        let back = Doc::from_markdown(&doc.to_markdown());
        assert_eq!(text(&back), text(&doc));
        assert_eq!(back.blocks.len(), 3, "the empty paragraph is kept");
        // A note nobody has written in is an empty page.
        assert_eq!(Doc::from_markdown(""), Doc::new());
        assert_eq!(Doc::new().to_markdown(), "\u{200b}");
        assert_eq!(Doc::from_markdown("\u{200b}"), Doc::new());
    }

    #[test]
    fn typing_takes_the_style_of_what_is_before_it() {
        let mut doc = Doc::from_markdown("a **bold** word");
        let at = p(0, 6); // right after "bold"
        let at = doc.insert(at, "er", None);
        assert_eq!(doc.blocks[0].text(), "a bolder word");
        assert!(doc.blocks[0].runs.iter().any(|r| r.style == BOLD && r.text == "bolder"));
        // With a style given, it is that one.
        doc.insert(at, "!", Some(0));
        assert!(doc.blocks[0].runs.iter().any(|r| r.style == 0 && r.text.starts_with('!')));
    }

    #[test]
    fn enter_splits_and_backspace_joins_with_accents_counted_as_characters() {
        let mut doc = Doc::new();
        let at = doc.insert(p(0, 0), "perché così", None);
        let at = doc.enter(Pos { off: 6, ..at });
        assert_eq!(text(&doc), ["perché", " così"]);
        assert_eq!(at, p(1, 0));
        let at = doc.backspace(at);
        assert_eq!(text(&doc), ["perché così"]);
        assert_eq!(at, p(0, 6));
        // Backspace in the middle takes one character, not one byte.
        doc.backspace(p(0, 6));
        assert_eq!(doc.blocks[0].text(), "perch così");
    }

    #[test]
    fn a_list_goes_on_with_enter_and_ends_on_an_empty_item() {
        let mut doc = Doc::from_markdown("- [ ] one");
        let at = doc.enter(doc.end());
        assert_eq!(doc.blocks[1].kind, Kind::Check(false));
        assert_eq!(doc.blocks.len(), 2);
        let at = doc.enter(at);
        assert_eq!(doc.blocks[1].kind, Kind::Paragraph, "Enter on an empty item leaves the list");
        assert_eq!(doc.blocks.len(), 2);
        // At the start of a heading, Backspace makes it a paragraph first; Enter after a heading does too.
        let mut doc = Doc::from_markdown("# Head");
        let at2 = doc.enter(doc.end());
        assert_eq!(doc.blocks[at2.block].kind, Kind::Paragraph);
        doc.backspace(p(0, 0));
        assert_eq!(doc.blocks[0].kind, Kind::Paragraph);
        let _ = at;
    }

    #[test]
    fn deleting_across_blocks_joins_what_is_left() {
        let mut doc = Doc::from_markdown("alpha beta\n\ngamma\n\ndelta epsilon");
        let at = doc.delete(p(0, 6), p(2, 2));
        assert_eq!(at, p(0, 6));
        assert_eq!(text(&doc), ["alpha lta epsilon"]);
        // The other way round is the same.
        let mut doc = Doc::from_markdown("alpha beta\n\ngamma");
        doc.delete(p(1, 3), p(0, 2));
        assert_eq!(text(&doc), ["alma"]);
        // Delete at the end of a block takes the next one in.
        let mut doc = Doc::from_markdown("one\n\ntwo");
        doc.delete_forward(p(0, 3));
        assert_eq!(text(&doc), ["onetwo"]);
    }

    #[test]
    fn a_style_is_set_and_then_taken_off_across_blocks() {
        let mut doc = Doc::from_markdown("plain one\n\nplain two");
        assert!(doc.toggle_style(p(0, 6), p(1, 5), BOLD));
        assert_eq!(doc.to_markdown(), "plain **one**\n\n**plain** two");
        assert!(!doc.toggle_style(p(0, 6), p(1, 5), BOLD), "all of it was bold, so it is not any more");
        assert_eq!(doc.to_markdown(), "plain one\n\nplain two");
        // Half bold, half not: it becomes all bold.
        let mut half = Doc::from_markdown("ab **cd**");
        assert!(half.toggle_style(p(0, 0), p(0, 5), BOLD));
        assert_eq!(half.blocks[0].runs.len(), 1);
        assert_eq!(half.style_at(p(0, 3)), BOLD);
    }

    #[test]
    fn kinds_toggle_lists_number_and_indent() {
        let mut doc = Doc::from_markdown("one\n\ntwo\n\nthree");
        doc.set_kind(0, Kind::Numbered);
        doc.set_kind(1, Kind::Numbered);
        doc.set_kind(2, Kind::Numbered);
        assert_eq!((doc.number_of(0), doc.number_of(1), doc.number_of(2)), (1, 2, 3));
        assert_eq!(doc.to_markdown(), "1. one\n2. two\n3. three");
        doc.indent(1, 1);
        assert_eq!(doc.blocks[1].indent, 1);
        assert_eq!(doc.number_of(2), 2, "the indented one is a list of its own");
        doc.indent(1, -5);
        assert_eq!(doc.blocks[1].indent, 0);
        // Choosing the same kind again takes it away; a paragraph has no indent.
        doc.set_kind(1, Kind::Numbered);
        assert_eq!(doc.blocks[1].kind, Kind::Paragraph);
        doc.set_kind(0, Kind::Rule);
        assert_eq!(doc.blocks[0].text(), "");
    }

    #[test]
    fn pasted_text_makes_blocks_and_copied_text_comes_out_in_lines() {
        let mut doc = Doc::new();
        let at = doc.insert_text(p(0, 0), "one\r\ntwo\nthree", None);
        assert_eq!(text(&doc), ["one", "two", "three"]);
        assert_eq!(at, p(2, 5));
        assert_eq!(doc.text_between(p(0, 1), p(2, 2)), "ne\ntwo\nth");
        assert_eq!(doc.text_between(p(2, 2), p(0, 1)), "ne\ntwo\nth", "the order does not matter");
        // Anything out of range is brought back in.
        assert_eq!(doc.clamp(p(40, 40)), p(2, 5));
    }

    #[test]
    fn typing_a_marker_and_a_space_starts_a_list_a_quote_or_a_heading() {
        for (typed, kind) in [("- ", Kind::Bullet), ("* ", Kind::Bullet), ("1. ", Kind::Numbered), ("12. ", Kind::Numbered), ("# ", Kind::Heading(1)), ("### ", Kind::Heading(3)), ("> ", Kind::Quote), ("[] ", Kind::Check(false))] {
            let mut doc = Doc::new();
            let at = doc.insert(p(0, 0), typed, None);
            let at = doc.autoformat(at).unwrap_or_else(|| panic!("{typed:?} did nothing"));
            assert_eq!((doc.blocks[0].kind, doc.blocks[0].text(), at), (kind, String::new(), p(0, 0)), "{typed:?}");
        }
        // Not when it is just a word, or when the line already has text, or a hash with no space.
        for typed in ["-", "hello ", "#tag", "- x ", "a - "] {
            let mut doc = Doc::new();
            let at = doc.insert(p(0, 0), typed, None);
            assert!(doc.autoformat(at).is_none(), "{typed:?}");
        }
    }

    #[test]
    fn a_rule_is_a_thing_to_remove_not_to_type_in() {
        let mut doc = Doc::from_markdown("above\n\n---\n\nbelow");
        assert_eq!(doc.blocks[1].kind, Kind::Rule);
        doc.insert(p(1, 0), "x", None);
        assert_eq!(doc.blocks[1].text(), "", "nothing is typed into a rule");
        let at = doc.backspace(p(2, 0));
        assert_eq!(doc.blocks.len(), 2);
        assert_eq!(at, p(1, 0), "the caret stays at the start of the line under the rule");
        // From the rule itself, the caret goes up to the end of the line above.
        let mut doc = Doc::from_markdown("above\n\n---\n\nbelow");
        assert_eq!(doc.backspace(p(1, 0)), p(0, 5));
        assert_eq!(text(&doc), ["above", "below"]);
    }

    #[test]
    fn links_are_kept_and_continue_while_typing_in_them() {
        let mut doc = Doc::from_markdown("see [the docs](https://x.dev) now");
        doc.insert(p(0, 8), "X", None);
        assert!(doc.blocks[0].runs.iter().any(|r| r.link.is_some() && r.text.contains('X')));
        assert!(doc.to_markdown().contains("](https://x.dev)"));
        assert_eq!(Doc::from_markdown(&doc.to_markdown()), doc);
    }
}
