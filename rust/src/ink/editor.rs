//! The box where text is typed: caret, selection, clipboard, undo, input methods.

use std::sync::Arc;
use std::time::{Duration, Instant};

use unicode_segmentation::UnicodeSegmentation;
use winit::keyboard::NamedKey;

use super::element::ElementRef;
use crate::clipboard;
use crate::geom::{Matrix, Point, Rect, pt};
use crate::keys::KeyPress;
use crate::paint::{Color, Painter, Pen, rounded_path};
use crate::text::{SEMIBOLD, TextLayout};

const BLINK: Duration = Duration::from_millis(530);
/// From the box to the text in it: border and padding.
pub const INSET: Point = pt(5.0, 3.0);
const MIN_WIDTH: f64 = 24.0;

#[derive(Clone, PartialEq)]
struct State {
    text: String,
    /// Bytes: where typing goes, and the other end of the selection.
    caret: usize,
    anchor: usize,
}

/// Coordinates are those of the window.
pub struct TextEditor {
    /// Text being changed: hidden meanwhile. None for new text.
    pub existing: Option<ElementRef>,
    pub color: Color,
    pub font_size: f64,
    position: Point,
    state: State,
    /// Text being composed by an input method, shown at the caret.
    preedit: String,
    layout: Arc<TextLayout>,
    undo: Vec<State>,
    redo: Vec<State>,
    /// Whether the last change was typing, undone in one go.
    typing: bool,
    /// Where the caret goes back to after shorter lines.
    column: Option<f64>,
    blink_from: Instant,
    selecting: bool,
}

/// What became of a key.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Editing,
    Done,
}

impl TextEditor {
    pub fn new(text_position: Point, text: &str, color: Color, font_size: f64, existing: Option<ElementRef>) -> TextEditor {
        TextEditor {
            existing,
            color,
            font_size,
            position: text_position - INSET,
            state: State { text: text.to_owned(), caret: text.len(), anchor: text.len() },
            preedit: String::new(),
            layout: Arc::new(TextLayout::new(text, SEMIBOLD)),
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            column: None,
            blink_from: Instant::now(),
            selecting: false,
        }
    }

    pub fn text(&self) -> &str {
        &self.state.text
    }

    /// Where the text is drawn.
    pub fn origin(&self) -> Point {
        self.position + INSET
    }

    pub fn frame(&self) -> Rect {
        let width = (self.layout.width(self.font_size) + INSET.x * 2.0).max(MIN_WIDTH);
        Rect::new(self.position.x, self.position.y, width, self.layout.height(self.font_size) + INSET.y * 2.0)
    }

    /// Everything drawn, letters reaching out of the box included.
    pub fn ink_bounds(&self) -> Rect {
        self.frame().inflate(2.0 + self.font_size * 0.3)
    }

    /// Where an input method shows its suggestions.
    pub fn caret_rect(&self) -> Rect {
        let caret = self.layout.caret(self.state.caret + self.preedit.len(), self.font_size) + self.origin();
        Rect::new(caret.x, caret.y, 1.5, self.layout.line_height(self.font_size))
    }

    fn selection(&self) -> (usize, usize) {
        (self.state.caret.min(self.state.anchor), self.state.caret.max(self.state.anchor))
    }

    fn has_selection(&self) -> bool {
        self.state.caret != self.state.anchor
    }

    fn lay_out(&mut self) {
        let mut shown = self.state.text.clone();
        shown.insert_str(self.state.caret, &self.preedit);
        self.layout = Arc::new(TextLayout::new(&shown, SEMIBOLD));
    }

    fn remember(&mut self, typing: bool) {
        if !(typing && self.typing) {
            self.undo.push(self.state.clone());
        }
        self.typing = typing;
        self.redo.clear();
    }

    fn insert(&mut self, text: &str, typing: bool) {
        self.remember(typing && !self.has_selection());
        let (start, end) = self.selection();
        self.state.text.replace_range(start..end, text);
        self.place(start + text.len(), false);
        self.lay_out();
    }

    fn delete(&mut self, start: usize, end: usize) {
        if start == end {
            return;
        }
        self.remember(false);
        self.state.text.replace_range(start..end, "");
        self.place(start, false);
        self.lay_out();
    }

    fn place(&mut self, caret: usize, selecting: bool) {
        self.state.caret = caret;
        if !selecting {
            self.state.anchor = caret;
        }
        self.column = None;
        self.blink_from = Instant::now();
    }

    fn previous(&self, by_word: bool) -> usize {
        let before = &self.state.text[..self.state.caret];
        if by_word {
            return before.unicode_word_indices().next_back().map_or(0, |(i, _)| i);
        }
        before.grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
    }

    fn next(&self, by_word: bool) -> usize {
        let (caret, text) = (self.state.caret, &self.state.text);
        let after = &text[caret..];
        if by_word {
            let words = after.unicode_word_indices().map(|(i, _)| caret + i);
            return words.into_iter().find(|i| *i > caret).unwrap_or(text.len());
        }
        after.graphemes(true).next().map_or(caret, |g| caret + g.len())
    }

    fn vertical(&self, rows: f64) -> (usize, f64) {
        let caret = self.layout.caret(self.state.caret, self.font_size);
        let column = self.column.unwrap_or(caret.x);
        let y = caret.y + self.layout.line_height(self.font_size) * (rows + 0.5);
        if y < 0.0 {
            return (0, column);
        }
        if y > self.layout.height(self.font_size) {
            return (self.state.text.len(), column);
        }
        (self.layout.index_at(pt(column, y), self.font_size), column)
    }

    pub fn key(&mut self, key: &KeyPress) -> Outcome {
        let m = key.modifiers;
        let by_word = m.command || (cfg!(target_os = "macos") && m.alt);
        // Without Shift, arrows first go to the end of the selection.
        let collapse = self.has_selection() && !m.shift && !by_word;
        match key.named() {
            // Enter and Escape validate, Shift+Enter starts a new line.
            Some(NamedKey::Escape) => return Outcome::Done,
            Some(NamedKey::Enter) if !m.shift => return Outcome::Done,
            Some(NamedKey::Enter) => self.insert("\n", false),
            Some(NamedKey::ArrowLeft) => {
                let to = if collapse { self.selection().0 } else { self.previous(by_word) };
                self.place(to, m.shift);
            }
            Some(NamedKey::ArrowRight) => {
                let to = if collapse { self.selection().1 } else { self.next(by_word) };
                self.place(to, m.shift);
            }
            Some(named @ (NamedKey::ArrowUp | NamedKey::ArrowDown)) => {
                let (to, column) = self.vertical(if named == NamedKey::ArrowUp { -1.0 } else { 1.0 });
                self.place(to, m.shift);
                self.column = Some(column);
            }
            Some(NamedKey::Home) => {
                let to = if m.command { 0 } else { self.layout.line_around(self.state.caret).0 };
                self.place(to, m.shift);
            }
            Some(NamedKey::End) => {
                let to = if m.command { self.state.text.len() } else { self.layout.line_around(self.state.caret).1 };
                self.place(to, m.shift);
            }
            Some(NamedKey::Backspace) => {
                let (start, end) = self.selection();
                if start != end {
                    self.delete(start, end);
                } else {
                    self.delete(self.previous(by_word), end);
                }
            }
            Some(NamedKey::Delete) => {
                let (start, end) = self.selection();
                if start != end {
                    self.delete(start, end);
                } else {
                    self.delete(start, self.next(by_word));
                }
            }
            _ if m.command && !m.alt => self.command(key),
            _ => {
                let typed = key.text.as_deref().unwrap_or("");
                if !typed.is_empty() && !typed.chars().any(char::is_control) {
                    self.insert(typed, true);
                }
            }
        }
        Outcome::Editing
    }

    fn command(&mut self, key: &KeyPress) {
        let (start, end) = self.selection();
        match key.character() {
            Some('a') => {
                self.place(self.state.text.len(), false);
                self.state.anchor = 0;
            }
            Some(c @ ('c' | 'x')) if start != end => {
                clipboard::set_text(self.state.text[start..end].to_owned());
                if c == 'x' {
                    self.delete(start, end);
                }
            }
            Some('v') => {
                if let Some(text) = clipboard::text() {
                    self.insert(&text.replace("\r\n", "\n"), false);
                }
            }
            Some('z') if !key.modifiers.shift => self.undo(),
            Some('y' | 'z') => self.redo(),
            _ => {}
        }
    }

    fn undo(&mut self) {
        if let Some(state) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.state, state));
            self.typing = false;
            self.lay_out();
        }
    }

    fn redo(&mut self) {
        if let Some(state) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.state, state));
            self.typing = false;
            self.lay_out();
        }
    }

    /// Text composed by an input method (accents, Chinese…), not final yet.
    pub fn compose(&mut self, preedit: String) {
        if !preedit.is_empty() && self.has_selection() {
            let (start, end) = self.selection();
            self.delete(start, end);
        }
        self.preedit = preedit;
        self.lay_out();
    }

    pub fn composed(&mut self, text: &str) {
        self.preedit.clear();
        self.insert(text, true);
    }

    pub fn press(&mut self, position: Point, shift: bool, clicks: u32) {
        let index = self.layout.index_at(position - self.origin(), self.font_size).min(self.state.text.len());
        self.typing = false;
        if clicks == 2 {
            let mut words = self.state.text.split_word_bound_indices();
            if let Some((start, word)) = words.find(|(i, w)| (*i..=*i + w.len()).contains(&index)) {
                let end = start + word.len();
                self.place(end, false);
                self.state.anchor = start;
                return;
            }
        }
        self.place(index, shift);
        self.selecting = true;
    }

    /// Returns whether the selection changed.
    pub fn drag(&mut self, position: Point) -> bool {
        if !self.selecting {
            return false;
        }
        let index = self.layout.index_at(position - self.origin(), self.font_size).min(self.state.text.len());
        let changed = index != self.state.caret;
        self.place(index, true);
        changed
    }

    pub fn release(&mut self) {
        self.selecting = false;
    }

    /// When the caret next appears or disappears.
    pub fn next_blink(&self, now: Instant) -> Instant {
        let count = now.duration_since(self.blink_from).as_millis() / BLINK.as_millis() + 1;
        self.blink_from + BLINK * count as u32
    }

    pub fn is_caret_shown(&self, now: Instant) -> bool {
        (now.duration_since(self.blink_from).as_millis() / BLINK.as_millis()).is_multiple_of(2)
    }

    pub fn render(&self, painter: &mut Painter, color: Color, accent: Color, now: Instant) {
        let m = &Matrix::IDENTITY;
        if let Some(path) = rounded_path(self.frame().inflate(-0.5), 3.0) {
            painter.stroke(&path, m, Pen::new(Color::argb(140, 128, 128, 128), 1.0));
        }
        let origin = self.origin();
        let (start, end) = self.selection();
        if start != end {
            for r in self.layout.selection(start, end, self.font_size) {
                painter.fill_rect(r.translate(origin), m, accent.faded(0.35));
            }
        }
        painter.text(&self.layout, origin, self.font_size, m, color);
        if !self.preedit.is_empty() {
            let caret = self.state.caret;
            for r in self.layout.selection(caret, caret + self.preedit.len(), self.font_size) {
                let line = Rect::new(r.x, r.bottom() - 2.0, r.width, 1.0);
                painter.fill_rect(line.translate(origin), m, color);
            }
        }
        if self.is_caret_shown(now) {
            painter.fill_rect(self.caret_rect(), m, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Modifiers;

    const NONE: Modifiers = Modifiers { shift: false, command: false, alt: false };
    const SHIFT: Modifiers = Modifiers { shift: true, ..NONE };
    const COMMAND: Modifiers = Modifiers { command: true, ..NONE };

    fn editor(text: &str) -> TextEditor {
        TextEditor::new(pt(10.0, 10.0), text, Color::WHITE, 20.0, None)
    }

    fn type_text(e: &mut TextEditor, text: &str) {
        for c in text.chars() {
            e.key(&KeyPress::typed(c, NONE));
        }
    }

    #[test]
    fn typing_and_correcting() {
        let mut e = editor("");
        type_text(&mut e, "été");
        e.key(&KeyPress::pressed(NamedKey::Backspace, NONE));
        e.key(&KeyPress::pressed(NamedKey::ArrowLeft, NONE));
        type_text(&mut e, "x");
        assert_eq!(e.text(), "éxt");
        assert_eq!(e.key(&KeyPress::pressed(NamedKey::Enter, SHIFT)), Outcome::Editing);
        assert_eq!(e.text(), "éx\nt");
        assert_eq!(e.key(&KeyPress::pressed(NamedKey::Enter, NONE)), Outcome::Done);
    }

    #[test]
    fn typing_replaces_the_selection_and_undo_restores_it() {
        let mut e = editor("un deux trois");
        e.key(&KeyPress::pressed(NamedKey::ArrowLeft, Modifiers { shift: true, ..COMMAND }));
        type_text(&mut e, "4");
        assert_eq!(e.text(), "un deux 4");
        e.key(&KeyPress::typed('z', COMMAND));
        assert_eq!(e.text(), "un deux trois");
        e.key(&KeyPress::typed('y', COMMAND));
        assert_eq!(e.text(), "un deux 4");
        e.key(&KeyPress::typed('a', COMMAND));
        e.key(&KeyPress::pressed(NamedKey::Delete, NONE));
        assert_eq!(e.text(), "");
    }

    #[test]
    fn lines_are_walked_up_and_down() {
        let mut e = editor("première\nb\ntroisième");
        e.key(&KeyPress::pressed(NamedKey::ArrowUp, NONE));
        e.key(&KeyPress::pressed(NamedKey::ArrowUp, NONE));
        type_text(&mut e, "!");
        assert!(e.text().starts_with("première!\n"), "{}", e.text());
        e.key(&KeyPress::pressed(NamedKey::Home, NONE));
        type_text(&mut e, "-");
        assert!(e.text().starts_with("-première!\nb"));
    }

    #[test]
    fn composed_text_is_final_only_once_validated() {
        let mut e = editor("a");
        e.compose("ni".into());
        assert_eq!(e.text(), "a");
        e.composed("你");
        assert_eq!(e.text(), "a你");
    }
}
