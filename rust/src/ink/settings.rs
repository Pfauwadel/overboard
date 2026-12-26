//! Current tool, color and size, shared by every drawing window.

use crate::paint::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Highlighter,
    Eraser,
    Line,
    Arrow,
    Rectangle,
    Ellipse,
    Text,
    Laser,
    Spotlight,
    Select,
}

/// The palette's black.
pub const INK: Color = Color::rgb(0x1e, 0x1e, 0x1e);
const PAPER: Color = Color::WHITE;

pub const PALETTE: [Color; 6] = [
    Color::rgb(0xe0, 0x31, 0x31),
    Color::rgb(0x19, 0x71, 0xc2),
    Color::rgb(0x2f, 0x9e, 0x44),
    Color::rgb(0xf5, 0xb7, 0x00),
    INK,
    PAPER,
];

/// The color actually painted: black and white swap on a dark board, so writing stays readable.
pub fn display(color: Color, dark_background: bool) -> Color {
    match color {
        INK if dark_background => PAPER,
        PAPER if dark_background => INK,
        other => other,
    }
}

pub const MIN_SIZE: f64 = 1.0;
pub const MAX_SIZE: f64 = 80.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolSettings {
    pub tool: Tool,
    pub color: Color,
    size: f64,
}

impl Default for ToolSettings {
    fn default() -> Self {
        ToolSettings { tool: Tool::Pen, color: PALETTE[0], size: 4.0 }
    }
}

impl ToolSettings {
    pub fn size(&self) -> f64 {
        self.size
    }

    /// Makes the size larger (1) or smaller (−1), by larger steps for large sizes.
    pub fn grow(&mut self, direction: f64) {
        let step = if self.size < 10.0 { 1.0 } else { 2.0 };
        self.size = (self.size + direction * step).clamp(MIN_SIZE, MAX_SIZE);
    }

    pub fn highlighter_size(&self) -> f64 {
        (self.size * 4.0).clamp(12.0, 160.0)
    }

    pub fn eraser_size(&self) -> f64 {
        (self.size * 3.0).clamp(12.0, 160.0)
    }

    pub fn font_size(&self) -> f64 {
        12.0 + self.size * 2.5
    }

    pub fn spotlight_radius(&self) -> f64 {
        120.0 + self.size * 5.0
    }
}
