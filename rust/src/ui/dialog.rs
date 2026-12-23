//! Asks what to do with unsaved changes before the board is replaced.

use std::sync::Arc;

use winit::keyboard::NamedKey;

use super::ACCENT;
use crate::geom::{Matrix, Point, Rect, Size, pt};
use crate::keys::KeyPress;
use crate::paint::{Color, Painter, Pen, rounded_path};
use crate::text::{MEDIUM, SEMIBOLD, TextLayout};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Save,
    Discard,
    Cancel,
}

const ANSWERS: [(Answer, &str); 3] =
    [(Answer::Save, "Enregistrer"), (Answer::Discard, "Ne pas enregistrer"), (Answer::Cancel, "Annuler")];
const TITLE_SIZE: f64 = 15.0;
const BUTTON_SIZE: f64 = 14.0;
const BUTTON_HEIGHT: f64 = 32.0;
const PADDING: Point = pt(24.0, 20.0);

pub struct SaveChangesDialog {
    title: Arc<TextLayout>,
    /// The button Enter presses.
    focused: usize,
    hovered: Option<usize>,
    pressed: Option<usize>,
}

impl SaveChangesDialog {
    pub fn new(board_name: &str) -> SaveChangesDialog {
        let title = TextLayout::label(&format!("Enregistrer les modifications de « {board_name} » ?"), SEMIBOLD);
        SaveChangesDialog { title, focused: 0, hovered: None, pressed: None }
    }

    fn layout(&self, window: Size) -> (Rect, [Rect; 3]) {
        let widths = ANSWERS.map(|(_, label)| TextLayout::label(label, MEDIUM).width(BUTTON_SIZE) + 24.0);
        let buttons = widths.iter().sum::<f64>() + 16.0;
        let title = self.title.height(TITLE_SIZE);
        let (width, height) =
            (self.title.width(TITLE_SIZE).max(buttons) + PADDING.x * 2.0, title + 20.0 + BUTTON_HEIGHT + PADDING.y * 2.0);
        let frame = Rect::new((window.width - width) / 2.0, (window.height - height) / 2.0, width, height);
        let mut x = frame.right() - PADDING.x - buttons;
        let rects = widths.map(|w| {
            let rect = Rect::new(x, frame.bottom() - PADDING.y - BUTTON_HEIGHT, w, BUTTON_HEIGHT);
            x += w + 8.0;
            rect
        });
        (frame, rects)
    }

    fn button_at(&self, position: Point, window: Size) -> Option<usize> {
        self.layout(window).1.iter().position(|r| r.contains(position))
    }

    pub fn moved(&mut self, position: Point, window: Size) {
        self.hovered = self.button_at(position, window);
    }

    pub fn press(&mut self, position: Point, window: Size) {
        self.pressed = self.button_at(position, window);
    }

    pub fn release(&mut self, position: Point, window: Size) -> Option<Answer> {
        let pressed = self.pressed.take()?;
        (self.button_at(position, window) == Some(pressed)).then(|| ANSWERS[pressed].0)
    }

    pub fn key(&mut self, key: &KeyPress) -> Option<Answer> {
        match key.named() {
            Some(NamedKey::Enter | NamedKey::Space) => return Some(ANSWERS[self.focused].0),
            Some(NamedKey::Escape) => return Some(Answer::Cancel),
            Some(NamedKey::Tab) if !key.modifiers.shift => self.focused = (self.focused + 1) % 3,
            Some(NamedKey::ArrowRight) => self.focused = (self.focused + 1) % 3,
            Some(NamedKey::Tab | NamedKey::ArrowLeft) => self.focused = (self.focused + 2) % 3,
            _ => {}
        }
        None
    }

    pub fn render(&self, painter: &mut Painter, window: Size, dark: bool) {
        let m = &Matrix::IDENTITY;
        let (frame, buttons) = self.layout(window);
        let (paper, ink, button) = if dark {
            (Color::rgb(0x2a, 0x2a, 0x2e), Color::rgb(0xf4, 0xf4, 0xf5), Color::argb(30, 255, 255, 255))
        } else {
            (Color::WHITE, Color::rgb(0x18, 0x18, 0x1b), Color::argb(18, 0, 0, 0))
        };
        painter.fill_rect(Rect::from_size(window), m, Color::argb(90, 0, 0, 0));
        painter.shadow(frame.translate(pt(0.0, 6.0)), 12.0, 24.0, Color::argb(89, 0, 0, 0), m);
        if let Some(path) = rounded_path(frame, 12.0) {
            painter.fill(&path, m, paper);
        }
        painter.text(&self.title, frame.position() + PADDING, TITLE_SIZE, m, ink);
        for (i, ((_, label), rect)) in ANSWERS.iter().zip(buttons).enumerate() {
            let Some(path) = rounded_path(rect, 6.0) else { continue };
            painter.fill(&path, m, if i == 0 { ACCENT } else { button });
            if self.hovered == Some(i) || self.pressed == Some(i) {
                painter.fill(&path, m, button);
            }
            if self.focused == i {
                let ring = rounded_path(rect.inflate(2.0), 8.0);
                ring.iter().for_each(|path| painter.stroke(path, m, Pen::new(ACCENT.faded(0.6), 1.5)));
            }
            let text = TextLayout::label(label, MEDIUM);
            let origin = rect.center() - pt(text.width(BUTTON_SIZE), text.height(BUTTON_SIZE)) / 2.0;
            painter.text(&text, origin, BUTTON_SIZE, m, if i == 0 { Color::WHITE } else { ink });
        }
    }
}
