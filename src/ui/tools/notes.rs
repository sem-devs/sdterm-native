//! The notes pane: a page you write on the way you do in a word processor. You see headings, lists,
//! bold and check boxes as they will look; there is no markup to type or to read. A toolbar sets the
//! style, the usual keys work (Cmd+B, Cmd+I, Cmd+Z, Cmd+C/X/V, the arrows with Shift and Alt), and
//! typing "- ", "1. ", "# " or "> " at the start of a line begins a list, a heading or a quote.
//!
//! What is written is kept with the pane as Markdown (see `richtext`), so it is saved with everything
//! else, comes back with the Recent list, and notes written before this editor open as they were.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    Bounds, ClipboardItem, Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, FontStyle, FontWeight,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollHandle,
    SharedString, StrikethroughStyle, StyledText, TextLayout, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div,
    fill, point, px, size,
};

use super::super::parts::mix;
use super::bar;
use crate::model::Pane;
use crate::richtext::{BOLD, Block, CODE, Doc, ITALIC, Kind, Pos, STRIKE};
use crate::state::AppState;
use crate::theme::Theme;

gpui::actions!(sdterm_notes, [Bold, Italic, InlineCode, Strike]);

/// Typing in quick succession is one step of undo; a pause starts a new one.
const TYPING_PAUSE: Duration = Duration::from_millis(900);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Edit {
    Typing,
    Deleting,
    Other,
}

pub struct NotesView {
    pane: String,
    state: Entity<AppState>,
    doc: Doc,
    anchor: Pos,
    head: Pos,
    /// The style the next characters get when it was changed with nothing selected (Cmd+B, then type).
    pending: Option<u8>,
    focus: FocusHandle,
    /// The text layout of each block at the last frame, to find where a click lands and where the
    /// caret is.
    layouts: Rc<RefCell<Vec<Option<TextLayout>>>>,
    scroll: ScrollHandle,
    /// Set when the view has to follow the caret.
    reveal: Rc<Cell<bool>>,
    undo: Vec<(Doc, Pos, Pos)>,
    redo: Vec<(Doc, Pos, Pos)>,
    last_edit: Option<(Instant, Edit)>,
    dragging: bool,
    /// Text being composed (dictation, accents): where it starts and how many characters it has.
    marked: Option<(Pos, usize)>,
    /// The Markdown last written to or read from the pane, to know when it changed elsewhere.
    saved: String,
}

impl NotesView {
    pub fn new(pane: &Pane, state: Entity<AppState>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let doc = Doc::from_markdown(&pane.body);
        let end = doc.end();
        Self {
            pane: pane.id.clone(),
            state,
            doc,
            anchor: end,
            head: end,
            pending: None,
            focus: cx.focus_handle(),
            layouts: Rc::new(RefCell::new(Vec::new())),
            scroll: ScrollHandle::new(),
            reveal: Rc::new(Cell::new(false)),
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            dragging: false,
            marked: None,
            saved: pane.body.clone(),
        }
    }

    fn selection(&self) -> (Pos, Pos) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    fn has_selection(&self) -> bool {
        self.anchor != self.head
    }

    /// The pane's text changed somewhere else (it came back from Recent): follow it, unless it is being typed.
    fn sync(&mut self, window: &Window, cx: &Context<Self>) {
        let body = self.state.read(cx).find_pane(&self.pane).map(|(w, i)| w.panes[i].body.clone()).unwrap_or_default();
        if body != self.saved && !self.focus.is_focused(window) {
            self.doc = Doc::from_markdown(&body);
            self.saved = body;
            self.anchor = self.doc.end();
            self.head = self.anchor;
            self.undo.clear();
            self.redo.clear();
        }
    }

    /// Saves what is written, when it is different from what was saved.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let md = self.doc.to_markdown();
        if md != self.saved {
            self.saved = md.clone();
            let pane = self.pane.clone();
            self.state.update(cx, |s, cx| s.set_pane_body(&pane, &md, cx));
        }
        self.reveal.set(true);
        cx.notify();
    }

    /// Makes a change to the document, remembering how to undo it. Typing one character after another
    /// is a single step.
    fn edit(&mut self, kind: Edit, cx: &mut Context<Self>, change: impl FnOnce(&mut Doc, Pos, Pos) -> Pos) {
        let continues = matches!(self.last_edit, Some((at, last)) if last == kind && kind != Edit::Other && at.elapsed() < TYPING_PAUSE);
        if !continues {
            self.undo.push((self.doc.clone(), self.anchor, self.head));
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_edit = Some((Instant::now(), kind));
        let (a, b) = self.selection();
        let at = change(&mut self.doc, a, b);
        let at = self.doc.clamp(at);
        self.anchor = at;
        self.head = at;
        self.pending = None;
        self.changed(cx);
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some((doc, a, h)) = self.undo.pop() {
            self.redo.push((std::mem::replace(&mut self.doc, doc), self.anchor, self.head));
            self.anchor = a;
            self.head = h;
            self.last_edit = None;
            self.changed(cx);
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some((doc, a, h)) = self.redo.pop() {
            self.undo.push((std::mem::replace(&mut self.doc, doc), self.anchor, self.head));
            self.anchor = a;
            self.head = h;
            self.last_edit = None;
            self.changed(cx);
        }
    }

    // ---- Typing and commands -----------------------------------------------------------------

    fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let style = self.pending;
        let text = text.to_string();
        self.edit(Edit::Typing, cx, move |doc, a, b| {
            let at = doc.delete(a, b);
            let at = doc.insert_text(at, &text, style);
            if text == " " { doc.autoformat(at).unwrap_or(at) } else { at }
        });
    }

    fn toggle_style(&mut self, bit: u8, cx: &mut Context<Self>) {
        if self.has_selection() {
            let (a, b) = self.selection();
            let (anchor, head) = (self.anchor, self.head);
            self.edit(Edit::Other, cx, move |doc, _, _| {
                doc.toggle_style(a, b, bit);
                b
            });
            self.anchor = anchor;
            self.head = head;
        } else {
            let now = self.pending.unwrap_or_else(|| self.doc.style_at(self.head));
            self.pending = Some(now ^ bit);
            cx.notify();
        }
    }

    /// Makes the blocks the selection touches `kind`; if the first already is, they go back to paragraphs.
    fn set_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let (a, b) = self.selection();
        let (anchor, head) = (self.anchor, self.head);
        self.edit(Edit::Other, cx, move |doc, _, _| {
            let first_is = match (doc.blocks[a.block].kind, kind) {
                (Kind::Check(_), Kind::Check(_)) => true,
                (x, y) => x == y,
            };
            for i in a.block..=b.block {
                let already = match (doc.blocks[i].kind, kind) {
                    (Kind::Check(_), Kind::Check(_)) => true,
                    (x, y) => x == y,
                };
                // Set them all the same way, whatever each was.
                if already == first_is {
                    doc.set_kind(i, kind);
                }
            }
            b
        });
        self.anchor = anchor;
        self.head = head;
    }

    fn insert_rule(&mut self, cx: &mut Context<Self>) {
        self.edit(Edit::Other, cx, |doc, _, b| {
            let i = b.block + 1;
            doc.blocks.insert(i, Block::empty(Kind::Rule));
            if i + 1 == doc.blocks.len() {
                doc.blocks.push(Block::empty(Kind::Paragraph));
            }
            Pos { block: i + 1, off: 0 }
        });
    }

    fn toggle_check(&mut self, i: usize, cx: &mut Context<Self>) {
        let (anchor, head) = (self.anchor, self.head);
        self.edit(Edit::Other, cx, move |doc, _, _| {
            if let Some(Kind::Check(done)) = doc.blocks.get(i).map(|b| b.kind) {
                doc.blocks[i].kind = Kind::Check(!done);
            }
            head
        });
        self.anchor = anchor;
        self.head = head;
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if self.has_selection() {
            let (a, b) = self.selection();
            cx.write_to_clipboard(ClipboardItem::new_string(self.doc.text_between(a, b)));
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.edit(Edit::Other, cx, move |doc, a, b| {
                let at = doc.delete(a, b);
                doc.insert_text(at, &text, None)
            });
        }
    }

    // ---- Moving the caret ----------------------------------------------------------------------

    fn move_to(&mut self, to: Pos, extend: bool, cx: &mut Context<Self>) {
        let to = self.doc.clamp(to);
        self.head = to;
        if !extend {
            self.anchor = to;
        }
        self.pending = None;
        self.reveal.set(true);
        cx.notify();
    }

    fn byte_of(&self, p: Pos) -> usize {
        let text = self.doc.blocks[p.block].text();
        text.char_indices().nth(p.off).map_or(text.len(), |(b, _)| b)
    }

    fn off_of(&self, block: usize, byte: usize) -> usize {
        let text = self.doc.blocks[block].text();
        text[..byte.min(text.len())].chars().count()
    }

    fn layout(&self, block: usize) -> Option<TextLayout> {
        self.layouts.borrow().get(block).cloned().flatten()
    }

    /// Where a click or a drag at `at` lands, in the block it is over or the nearest one.
    fn pos_at(&self, at: Point<Pixels>) -> Pos {
        let layouts = self.layouts.borrow();
        let mut best: Option<(usize, f32)> = None;
        for (i, l) in layouts.iter().enumerate() {
            let Some(l) = l else { continue };
            let b = l.bounds();
            let (top, bottom) = (f32::from(b.origin.y), f32::from(b.origin.y + b.size.height));
            let y = f32::from(at.y);
            let distance = if y < top { top - y } else if y > bottom { y - bottom } else { 0.0 };
            if best.is_none_or(|(_, d)| distance < d) {
                best = Some((i, distance));
            }
        }
        let Some((block, _)) = best else { return self.doc.end() };
        let byte = layouts[block].as_ref().map_or(0, |l| l.index_for_position(at).unwrap_or_else(|nearest| nearest));
        drop(layouts);
        Pos { block, off: self.off_of(block, byte) }
    }

    fn click(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let at = self.pos_at(ev.position);
        if ev.modifiers.secondary() {
            if let Some(url) = self.doc.link_at(at) {
                cx.open_url(&url);
                return;
            }
        }
        // Two clicks select a word, three the block.
        if ev.click_count >= 3 {
            self.anchor = Pos { block: at.block, off: 0 };
            self.head = Pos { block: at.block, off: self.doc.blocks[at.block].len() };
        } else if ev.click_count == 2 {
            let (start, end) = word_around(&self.doc.blocks[at.block].text(), at.off);
            self.anchor = Pos { block: at.block, off: start };
            self.head = Pos { block: at.block, off: end };
        } else if ev.modifiers.shift {
            self.head = at;
        } else {
            self.anchor = at;
            self.head = at;
            self.dragging = true;
        }
        self.pending = None;
        cx.notify();
    }

    fn drag(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.dragging && ev.pressed_button == Some(MouseButton::Left) {
            self.head = self.pos_at(ev.position);
            self.reveal.set(true);
            cx.notify();
        }
    }

    fn release(&mut self, _ev: &MouseUpEvent, _cx: &mut Context<Self>) {
        self.dragging = false;
    }

    /// One step left or right: a character, a word with Alt, the line with Cmd.
    fn horizontal(&self, forward: bool, word: bool, line: bool) -> Pos {
        let h = self.head;
        let len = self.doc.blocks[h.block].len();
        if line {
            let l = self.layout(h.block);
            if let Some(l) = l {
                if let Some(p) = l.position_for_index(self.byte_of(h)) {
                    let edge = if forward { point(l.bounds().right() + px(10_000.0), p.y) } else { point(l.bounds().left() - px(10_000.0), p.y) };
                    let byte = l.index_for_position(edge).unwrap_or_else(|n| n);
                    return Pos { block: h.block, off: self.off_of(h.block, byte) };
                }
            }
            return Pos { block: h.block, off: if forward { len } else { 0 } };
        }
        if forward {
            if h.off < len {
                let off = if word { word_end(&self.doc.blocks[h.block].text(), h.off) } else { h.off + 1 };
                return Pos { block: h.block, off };
            }
            if h.block + 1 < self.doc.blocks.len() {
                return Pos { block: h.block + 1, off: 0 };
            }
            h
        } else {
            if h.off > 0 {
                let off = if word { word_start(&self.doc.blocks[h.block].text(), h.off) } else { h.off - 1 };
                return Pos { block: h.block, off };
            }
            if h.block > 0 {
                return Pos { block: h.block - 1, off: self.doc.blocks[h.block - 1].len() };
            }
            h
        }
    }

    /// One line up or down, keeping the column.
    fn vertical(&self, down: bool) -> Pos {
        let h = self.head;
        let Some(l) = self.layout(h.block) else { return h };
        let Some(p) = l.position_for_index(self.byte_of(h)) else { return h };
        let lh = l.line_height();
        let target = point(p.x, if down { p.y + lh } else { p.y - lh });
        let b = l.bounds();
        if target.y >= b.origin.y && target.y < b.origin.y + b.size.height {
            let byte = l.index_for_position(target).unwrap_or_else(|n| n);
            return Pos { block: h.block, off: self.off_of(h.block, byte) };
        }
        // Into the next or the previous block, at the same column.
        let next = if down { h.block + 1 } else { h.block.wrapping_sub(1) };
        match self.layout(next) {
            Some(nl) => {
                let nb = nl.bounds();
                let y = if down { nb.origin.y + nl.line_height() / 2.0 } else { nb.origin.y + nb.size.height - nl.line_height() / 2.0 };
                let byte = nl.index_for_position(point(p.x, y)).unwrap_or_else(|n| n);
                Pos { block: next, off: self.off_of(next, byte) }
            }
            None => {
                if down { self.doc.end() } else { Pos { block: 0, off: 0 } }
            }
        }
    }

    fn key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let m = ev.keystroke.modifiers;
        let (cmd, shift, alt) = (m.secondary(), m.shift, m.alt);
        let (a, b) = self.selection();
        match ev.keystroke.key.as_str() {
            "left" if !shift && self.has_selection() && !cmd && !alt => self.move_to(a, false, cx),
            "right" if !shift && self.has_selection() && !cmd && !alt => self.move_to(b, false, cx),
            "left" => self.move_to(self.horizontal(false, alt, cmd), shift, cx),
            "right" => self.move_to(self.horizontal(true, alt, cmd), shift, cx),
            "home" => self.move_to(self.horizontal(false, false, true), shift, cx),
            "end" => self.move_to(self.horizontal(true, false, true), shift, cx),
            "up" if cmd => self.move_to(Pos::default(), shift, cx),
            "down" if cmd => self.move_to(self.doc.end(), shift, cx),
            "up" => self.move_to(self.vertical(false), shift, cx),
            "down" => self.move_to(self.vertical(true), shift, cx),
            "backspace" => {
                let word = alt && !self.has_selection();
                let (anchor, head) = (self.anchor, self.head);
                self.edit(Edit::Deleting, cx, move |doc, a, b| {
                    if a != b {
                        doc.delete(a, b)
                    } else if word {
                        let start = word_start(&doc.blocks[b.block].text(), b.off);
                        if start < b.off { doc.delete(Pos { block: b.block, off: start }, b) } else { doc.backspace(b) }
                    } else {
                        doc.backspace(b)
                    }
                });
                let _ = (anchor, head);
            }
            "delete" => self.edit(Edit::Deleting, cx, |doc, a, b| if a != b { doc.delete(a, b) } else { doc.delete_forward(b) }),
            "enter" => self.edit(Edit::Other, cx, |doc, a, b| {
                let at = doc.delete(a, b);
                doc.enter(at)
            }),
            "tab" => {
                let kind = self.doc.blocks[b.block].kind;
                if kind.is_list() {
                    let (anchor, head) = (self.anchor, self.head);
                    self.edit(Edit::Other, cx, move |doc, a, b| {
                        for i in a.block..=b.block {
                            doc.indent(i, if shift { -1 } else { 1 });
                        }
                        b
                    });
                    self.anchor = anchor;
                    self.head = head;
                } else if !shift {
                    self.type_text("    ", cx);
                }
            }
            "a" if cmd => {
                self.anchor = Pos::default();
                self.head = self.doc.end();
                cx.notify();
            }
            "z" if cmd && shift => self.redo(cx),
            "z" if cmd => self.undo(cx),
            "y" if cmd => self.redo(cx),
            "c" if cmd => self.copy(cx),
            "x" if cmd => {
                self.copy(cx);
                self.edit(Edit::Other, cx, |doc, a, b| doc.delete(a, b));
            }
            "v" if cmd => self.paste(cx),
            _ => {}
        }
    }

    // ---- The dictation and accents protocol ----------------------------------------------------

    /// The position of a UTF-16 offset into the whole text (blocks on lines of their own).
    fn pos_of_utf16(&self, mut at: usize) -> Pos {
        for (i, b) in self.doc.blocks.iter().enumerate() {
            let n: usize = b.text().encode_utf16().count();
            if at <= n {
                let text = b.text();
                let mut units = 0;
                let mut off = 0;
                for c in text.chars() {
                    if units >= at {
                        break;
                    }
                    units += c.len_utf16();
                    off += 1;
                }
                return Pos { block: i, off };
            }
            at -= n + 1;
        }
        self.doc.end()
    }

    fn utf16_of(&self, p: Pos) -> usize {
        let before: usize = self.doc.blocks[..p.block].iter().map(|b| b.text().encode_utf16().count() + 1).sum();
        let text = self.doc.blocks[p.block].text();
        before + text.chars().take(p.off).map(char::len_utf16).sum::<usize>()
    }
}

/// The word around character `off` of `text`: from where it starts to where it ends.
fn word_around(text: &str, off: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    let at = off.min(chars.len() - 1);
    let class = |c: char| c.is_alphanumeric() || c == '_';
    let kind = class(chars[at]);
    let (mut start, mut end) = (at, at + 1);
    while start > 0 && class(chars[start - 1]) == kind {
        start -= 1;
    }
    while end < chars.len() && class(chars[end]) == kind {
        end += 1;
    }
    (start, end)
}

fn word_start(text: &str, off: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = off.min(chars.len());
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    while i > 0 && !chars[i - 1].is_whitespace() {
        i -= 1;
    }
    i
}

fn word_end(text: &str, off: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut i = off.min(chars.len());
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    while i < chars.len() && !chars[i].is_whitespace() {
        i += 1;
    }
    i
}

impl EntityInputHandler for NotesView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let (a, b) = (self.pos_of_utf16(range.start), self.pos_of_utf16(range.end));
        *adjusted = Some(self.utf16_of(a)..self.utf16_of(b));
        Some(self.doc.text_between(a, b))
    }

    fn selected_text_range(&mut self, _ignore: bool, _window: &mut Window, _cx: &mut Context<Self>) -> Option<UTF16Selection> {
        let (a, b) = self.selection();
        Some(UTF16Selection { range: self.utf16_of(a)..self.utf16_of(b), reversed: self.anchor > self.head })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.map(|(start, n)| {
            let end = Pos { block: start.block, off: start.off + n };
            self.utf16_of(start)..self.utf16_of(end)
        })
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _window: &mut Window, cx: &mut Context<Self>) {
        let target = range
            .map(|r| (self.pos_of_utf16(r.start), self.pos_of_utf16(r.end)))
            .or_else(|| self.marked.map(|(s, n)| (s, Pos { block: s.block, off: s.off + n })));
        if let Some((a, b)) = target {
            self.anchor = a;
            self.head = b;
        }
        self.marked = None;
        self.type_text(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        _new_selected: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = range
            .map(|r| (self.pos_of_utf16(r.start), self.pos_of_utf16(r.end)))
            .or_else(|| self.marked.map(|(s, n)| (s, Pos { block: s.block, off: s.off + n })));
        if let Some((a, b)) = target {
            self.anchor = a;
            self.head = b;
        }
        let start = self.selection().0;
        self.type_text(new_text, cx);
        self.marked = (!new_text.is_empty()).then(|| (start, new_text.chars().count()));
    }

    fn bounds_for_range(&mut self, _range: Range<usize>, element_bounds: Bounds<Pixels>, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let caret = self.layout(self.head.block).and_then(|l| l.position_for_index(self.byte_of(self.head)).map(|p| (p, l.line_height())));
        Some(match caret {
            Some((p, lh)) => Bounds { origin: p, size: size(px(2.), lh) },
            None => element_bounds,
        })
    }

    fn character_index_for_point(&mut self, _point: Point<Pixels>, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.utf16_of(self.head))
    }
}

// ---- Drawing ---------------------------------------------------------------------------------------

/// A small button of the toolbar: a word or a sign, lit when what it does is on.
fn tool(
    id: impl Into<gpui::ElementId>,
    label: impl IntoElement,
    on: bool,
    hint: &'static str,
    theme: &Theme,
    weight: FontWeight,
    click: impl Fn(&mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let (primary, hover) = (theme.primary, theme.accent);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(px(26.))
        .h(px(26.))
        .px_1p5()
        .rounded_md()
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(weight)
        .bg(if on { primary.opacity(0.18) } else { gpui::transparent_black() })
        .text_color(if on { primary } else { theme.foreground })
        .hover(move |s| s.bg(hover))
        .tooltip(super::super::parts::tip(hint))
        .child(label)
        .on_click(move |_, _, cx| click(cx))
}

fn divider(theme: &Theme) -> gpui::Div {
    div().w(px(1.)).h(px(16.)).mx_1().flex_none().bg(theme.border)
}

impl Render for NotesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(window, cx);
        let theme = cx.global::<Theme>().clone();
        let focused = self.focus.is_focused(window);
        let view = cx.entity();
        let (a, b) = self.selection();
        let style_now = self.pending.unwrap_or_else(|| self.doc.style_at(self.head));
        let kind_now = self.doc.blocks[self.head.block].kind;

        // The toolbar.
        let words: usize = self.doc.blocks.iter().map(|bl| bl.text().split_whitespace().count()).sum();
        let act = |view: &Entity<NotesView>, f: fn(&mut NotesView, &mut Context<NotesView>)| {
            let view = view.clone();
            move |cx: &mut gpui::App| view.update(cx, |v, cx| f(v, cx))
        };
        let kind_btn = |id: &'static str, label: &'static str, hint: &'static str, kind: Kind, on: bool, weight: FontWeight| {
            let view = view.clone();
            tool(id, label, on, hint, &theme, weight, move |cx| view.update(cx, |v, cx| v.set_kind(kind, cx)))
        };
        let style_btn = |id: &'static str, label: &'static str, hint: &'static str, bit: u8, weight: FontWeight| {
            let view = view.clone();
            tool(id, label, style_now & bit != 0, hint, &theme, weight, move |cx| view.update(cx, |v, cx| v.toggle_style(bit, cx)))
        };
        let toolbar = bar(&theme)
            .gap_0p5()
            .flex_wrap()
            .h(px(36.))
            .child(tool("n-undo", "\u{21b6}", false, "Undo (Cmd+Z)", &theme, FontWeight::NORMAL, act(&view, |v, cx| v.undo(cx))))
            .child(tool("n-redo", "\u{21b7}", false, "Redo (Shift+Cmd+Z)", &theme, FontWeight::NORMAL, act(&view, |v, cx| v.redo(cx))))
            .child(divider(&theme))
            .child(style_btn("n-bold", "B", "Bold (Cmd+B)", BOLD, FontWeight::BOLD))
            .child(style_btn("n-italic", "I", "Italic (Cmd+I)", ITALIC, FontWeight::NORMAL))
            .child(style_btn("n-strike", "S", "Strike-through (Shift+Cmd+X)", STRIKE, FontWeight::NORMAL))
            .child(style_btn("n-code", "</>", "Code (Cmd+E)", CODE, FontWeight::NORMAL))
            .child(divider(&theme))
            .child(kind_btn("n-h1", "H1", "Big heading", Kind::Heading(1), kind_now == Kind::Heading(1), FontWeight::BOLD))
            .child(kind_btn("n-h2", "H2", "Heading", Kind::Heading(2), kind_now == Kind::Heading(2), FontWeight::BOLD))
            .child(kind_btn("n-h3", "H3", "Small heading", Kind::Heading(3), kind_now == Kind::Heading(3), FontWeight::BOLD))
            .child(divider(&theme))
            .child(kind_btn("n-bullet", "\u{2022}\u{2261}", "Bullet list", Kind::Bullet, kind_now == Kind::Bullet, FontWeight::NORMAL))
            .child(kind_btn("n-number", "1.", "Numbered list", Kind::Numbered, kind_now == Kind::Numbered, FontWeight::NORMAL))
            .child(kind_btn("n-check", "\u{2611}", "To-do list", Kind::Check(false), matches!(kind_now, Kind::Check(_)), FontWeight::NORMAL))
            .child(kind_btn("n-quote", "\u{201c}", "Quote", Kind::Quote, kind_now == Kind::Quote, FontWeight::NORMAL))
            .child(kind_btn("n-codeblock", "{ }", "Code block", Kind::Code, kind_now == Kind::Code, FontWeight::NORMAL))
            .child(tool("n-rule", div().w(px(12.)).h(px(2.)).rounded_full().bg(theme.foreground), false, "Dividing line", &theme, FontWeight::NORMAL, act(&view, |v, cx| v.insert_rule(cx))))
            .child(div().flex_1());

        // The page: one row for each block.
        let base = window.text_style().font();
        // No ligatures: "--" is two hyphens in code, not a dash.
        let mono = gpui::Font { family: "Geist Mono".into(), features: gpui::FontFeatures::disable_ligatures(), ..base.clone() };
        let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
        let code_bg = mix(theme.background, theme.foreground, 0.13);
        let mut layouts: Vec<Option<TextLayout>> = Vec::with_capacity(self.doc.blocks.len());
        let mut page = div().flex().flex_col().w_full().max_w(px(820.)).mx_auto().px_5().py_4().pb(px(160.));

        for (i, block) in self.doc.blocks.iter().enumerate() {
            if block.kind == Kind::Rule {
                layouts.push(None);
                let view2 = view.clone();
                page = page.child(
                    div()
                        .id(("note-rule", i))
                        .py_3()
                        .cursor_text()
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            view2.update(cx, |v, cx| {
                                v.anchor = Pos { block: i, off: 0 };
                                v.head = v.anchor;
                                cx.notify();
                            });
                            let _ = window;
                        })
                        .child(div().h(px(if self.head.block == i { 3. } else { 1. })).bg(if self.head.block == i { primary } else { theme.border })),
                );
                continue;
            }
            let (size_px, heading) = match block.kind {
                Kind::Heading(1) => (26., true),
                Kind::Heading(2) => (21., true),
                Kind::Heading(_) => (17., true),
                Kind::Code => (12.5, false),
                _ => (14.5, false),
            };
            // The text, run by run.
            let text: String = if block.runs.is_empty() { " ".to_string() } else { block.text() };
            let color = if block.kind == Kind::Quote || block.kind == Kind::Check(true) { muted } else { fg };
            let mut runs: Vec<TextRun> = Vec::new();
            if block.runs.is_empty() {
                runs.push(TextRun { len: 1, font: base.clone(), color, background_color: None, underline: None, strikethrough: None });
            }
            for r in &block.runs {
                let mut font = if block.kind == Kind::Code || r.style & CODE != 0 { mono.clone() } else { base.clone() };
                if r.style & BOLD != 0 || heading {
                    font.weight = FontWeight::BOLD;
                }
                if r.style & ITALIC != 0 {
                    font.style = FontStyle::Italic;
                }
                let strike = (r.style & STRIKE != 0 || block.kind == Kind::Check(true))
                    .then(|| StrikethroughStyle { thickness: px(1.), color: Some(color) });
                runs.push(TextRun {
                    len: r.text.len(),
                    font,
                    color: if r.link.is_some() { primary } else { color },
                    background_color: (r.style & CODE != 0 && block.kind != Kind::Code).then_some(code_bg),
                    underline: r.link.is_some().then(|| UnderlineStyle { thickness: px(1.), color: Some(primary), wavy: false }),
                    strikethrough: strike,
                });
            }
            let styled = StyledText::new(SharedString::from(text)).with_runs(runs);
            let layout = styled.layout().clone();
            layouts.push(Some(layout.clone()));

            // Selection and caret, painted over the text from what the layout says.
            let blen = block.len();
            let in_selection = i >= a.block && i <= b.block && (a != b);
            let (from, to) = if in_selection {
                (if i == a.block { a.off } else { 0 }, if i == b.block { b.off } else { blen })
            } else {
                (0, 0)
            };
            let extends = in_selection && i < b.block;
            let chars: Vec<usize> = block.text().char_indices().map(|(bi, _)| bi).chain(std::iter::once(block.text().len())).collect();
            let caret_byte = (focused && !self.has_selection() && self.head.block == i).then(|| chars[self.head.off.min(blen)]);
            let (sel_from, sel_to) = (chars[from.min(blen)], chars[to.min(blen)]);
            let reveal = self.reveal.clone();
            let scroll = self.scroll.clone();
            let overlay = canvas(
                |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    let lh = layout.line_height();
                    let right = layout.bounds().right();
                    // The selected stretch, one rectangle for each line it covers.
                    if sel_from < sel_to {
                        let mut run: Option<(Pixels, Pixels, Pixels)> = None; // y, x0, x1
                        let flush = |window: &mut Window, run: &mut Option<(Pixels, Pixels, Pixels)>| {
                            if let Some((y, x0, x1)) = run.take() {
                                window.paint_quad(fill(Bounds { origin: point(x0, y), size: size(x1 - x0, lh) }, primary.opacity(0.28)));
                            }
                        };
                        for w in chars.windows(2) {
                            if w[0] < sel_from || w[0] >= sel_to {
                                continue;
                            }
                            let (Some(p), Some(q)) = (layout.position_for_index(w[0]), layout.position_for_index(w[1])) else { continue };
                            let x1 = if q.y > p.y { right } else { q.x };
                            match &mut run {
                                Some((y, _, end)) if *y == p.y => *end = x1,
                                _ => {
                                    flush(window, &mut run);
                                    run = Some((p.y, p.x, x1));
                                }
                            }
                        }
                        flush(window, &mut run);
                    }
                    // The paragraph mark of a selection that goes on into the next block.
                    if extends || (in_selection && blen == 0) {
                        if let Some(p) = layout.position_for_index(chars[blen.min(chars.len() - 1)]) {
                            window.paint_quad(fill(Bounds { origin: p, size: size(px(7.), lh) }, primary.opacity(0.28)));
                        }
                    }
                    // The caret, and the page following it.
                    if let Some(byte) = caret_byte {
                        if let Some(p) = layout.position_for_index(byte) {
                            window.paint_quad(fill(Bounds { origin: p, size: size(px(1.6), lh) }, primary));
                            if reveal.replace(false) {
                                let view = scroll.bounds();
                                let mut offset = scroll.offset();
                                if p.y < view.origin.y + px(8.) {
                                    offset.y += view.origin.y + px(8.) - p.y;
                                } else if p.y + lh > view.origin.y + view.size.height - px(24.) {
                                    offset.y -= p.y + lh - (view.origin.y + view.size.height - px(24.));
                                }
                                if offset != scroll.offset() {
                                    scroll.set_offset(offset);
                                    window.refresh();
                                }
                            }
                        }
                    }
                    let _ = bounds;
                },
            )
            .absolute()
            .size_full();

            let text_area = div()
                .id(("note-text", i))
                .relative()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(size_px))
                .line_height(px(size_px * 1.55))
                .text_color(color)
                .cursor_text()
                .child(styled)
                .child(overlay)
                .on_mouse_down(MouseButton::Left, cx.listener(|this, ev, window, cx| {
                    this.click(ev, window, cx);
                    cx.stop_propagation();
                }));

            // What stands before the text: a bullet, a number, a check box.
            let marker = match block.kind {
                Kind::Bullet => Some(div().w(px(18.)).flex_none().text_color(muted).child(["\u{2022}", "\u{25e6}", "\u{25aa}", "\u{25aa}"][block.indent as usize % 4]).into_any_element()),
                Kind::Numbered => Some(div().w(px(24.)).flex_none().text_color(muted).child(format!("{}.", self.doc.number_of(i))).into_any_element()),
                Kind::Check(done) => {
                    let v = view.clone();
                    Some(
                        div()
                            .id(("note-check", i))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(16.))
                            .mt(px(5.))
                            .mr(px(8.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if done { primary } else { muted })
                            .when(done, |d| d.bg(primary).child(div().text_size(px(11.)).text_color(theme.primary_foreground).child("\u{2713}")))
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| v.update(cx, |v, cx| v.toggle_check(i, cx)))
                            .into_any_element(),
                    )
                }
                _ => None,
            };
            let mut row = div().id(("note-block", i)).flex().items_start().pl(px(22. * block.indent as f32)).py(px(match block.kind {
                Kind::Heading(1) => 10.,
                Kind::Heading(_) => 7.,
                Kind::Code => 0.,
                _ => 2.,
            }));
            row = match block.kind {
                Kind::Quote => row.border_l_2().border_color(primary.opacity(0.55)).pl(px(12.)).my_1(),
                Kind::Code => row.bg(code_bg).px_3().py(px(1.)),
                _ => row,
            };
            page = page.child(row.children(marker).child(text_area));
        }
        *self.layouts.borrow_mut() = layouts;

        let page = page
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                // Below the last line: the end of the text.
                window.focus(&this.focus);
                let end = this.doc.end();
                this.move_to(end, false, cx);
            }));
        let entity = cx.entity();
        let focus = self.focus.clone();
        let input = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
            },
        )
        .absolute()
        .size_full();

        div()
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .bg(theme.background)
            .text_color(theme.foreground)
            .key_context("NotesEditor")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.key(ev, cx)))
            // These keys also mean something to the whole app (Cmd+B hides the sidebar): in here, they
            // are the formatting ones.
            .on_action(cx.listener(|this, _: &Bold, _, cx| this.toggle_style(BOLD, cx)))
            .on_action(cx.listener(|this, _: &Italic, _, cx| this.toggle_style(ITALIC, cx)))
            .on_action(cx.listener(|this, _: &InlineCode, _, cx| this.toggle_style(CODE, cx)))
            .on_action(cx.listener(|this, _: &Strike, _, cx| this.toggle_style(STRIKE, cx)))
            .on_mouse_move(cx.listener(|this, ev, _, cx| this.drag(ev, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, ev, _, cx| this.release(ev, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, ev, _, cx| this.release(ev, cx)))
            .child(input)
            .child(toolbar)
            .child(
                div()
                    .absolute()
                    .bottom_2()
                    .right_3()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .bg(theme.background.opacity(0.85))
                    .text_color(theme.muted_foreground)
                    .text_size(px(11.))
                    .child(format!("{words} words")),
            )
            .child(div().id("notes-page").flex_1().min_h(px(0.)).overflow_y_scroll().track_scroll(&self.scroll).child(page))
    }
}
