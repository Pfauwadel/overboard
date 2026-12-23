//! A pill at the bottom of a window showing keys or a short message, then fading out.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::HOVER;
use crate::geom::{Matrix, Rect, Size, pt};
use crate::paint::{Color, Painter, rounded_path};
use crate::text::{MEDIUM, TextLayout};

const FADE: Duration = Duration::from_millis(160);
const FONT_SIZE: f64 = 14.0;
const SPACING: f64 = 10.0;
const KEY_PADDING: f64 = 6.0;

#[derive(Clone, Copy)]
pub enum Part<'a> {
    Key(&'a str),
    Text(&'a str),
}

struct Item {
    text: Arc<TextLayout>,
    is_key: bool,
}

impl Item {
    fn width(&self) -> f64 {
        self.text.width(FONT_SIZE) + if self.is_key { KEY_PADDING * 2.0 } else { 0.0 }
    }
}

#[derive(Default)]
pub struct Hud {
    items: Vec<Item>,
    shown_at: Option<Instant>,
    hide_at: Option<Instant>,
    opacity: f64,
}

impl Hud {
    pub fn show(&mut self, duration: Duration, parts: &[Part]) {
        self.items = parts
            .iter()
            .map(|part| match part {
                Part::Key(text) => Item { text: TextLayout::label(text, MEDIUM), is_key: true },
                Part::Text(text) => Item { text: TextLayout::label(text, MEDIUM), is_key: false },
            })
            .collect();
        let now = Instant::now();
        // Without fading in again when one message follows another.
        if self.opacity == 0.0 {
            self.shown_at = Some(now);
        }
        self.hide_at = Some(now + duration);
    }

    pub fn message(&mut self, text: &str) {
        self.show(Duration::from_millis(2500), &[Part::Text(text)]);
    }

    pub fn next_frame(&self, now: Instant) -> Option<Instant> {
        let hide_at = self.hide_at?;
        let fading = now < self.shown_at? + FADE || now >= hide_at;
        Some(if fading { now + Duration::from_millis(16) } else { hide_at })
    }

    pub fn prepare(&mut self, now: Instant) {
        let (Some(shown_at), Some(hide_at)) = (self.shown_at, self.hide_at) else { return };
        let fade = FADE.as_secs_f64();
        let appearing = now.saturating_duration_since(shown_at).as_secs_f64() / fade;
        let leaving = 1.0 - now.saturating_duration_since(hide_at).as_secs_f64() / fade;
        self.opacity = appearing.min(leaving).clamp(0.0, 1.0);
        if leaving <= 0.0 {
            (self.shown_at, self.hide_at) = (None, None);
        }
    }

    /// Where it is drawn, if it is.
    pub fn frame(&self, window: Size) -> Option<Rect> {
        if self.opacity == 0.0 || self.items.is_empty() {
            return None;
        }
        let width = self.items.iter().map(Item::width).sum::<f64>() + SPACING * (self.items.len() - 1) as f64 + 32.0;
        let height = self.items[0].text.height(FONT_SIZE) + 22.0;
        Some(Rect::new((window.width - width) / 2.0, window.height - 48.0 - height, width, height))
    }

    pub fn render(&self, painter: &mut Painter, window: Size) {
        let Some(frame) = self.frame(window) else { return };
        let m = &Matrix::IDENTITY;
        if let Some(path) = rounded_path(frame, 999.0) {
            painter.fill(&path, m, Color::argb(225, 24, 24, 27).faded(self.opacity));
        }
        let mut x = frame.x + 16.0;
        for item in &self.items {
            let height = item.text.height(FONT_SIZE);
            let mut origin = pt(x, frame.center().y - height / 2.0);
            if item.is_key {
                let key = Rect::new(x, origin.y - 1.0, item.width(), height + 2.0);
                if let Some(path) = rounded_path(key, 4.0) {
                    painter.fill(&path, m, HOVER.faded(self.opacity));
                }
                origin.x += KEY_PADDING;
            }
            painter.text(&item.text, origin, FONT_SIZE, m, Color::rgb(0xf4, 0xf4, 0xf5).faded(self.opacity));
            x += item.width() + SPACING;
        }
    }
}
