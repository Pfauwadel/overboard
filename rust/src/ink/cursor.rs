//! Mouse cursors showing the brush size and color: drawn by the system, so they never lag.

use tiny_skia::Pixmap;
use winit::window::CursorIcon;

use crate::geom::{Matrix, pt};
use crate::paint::{Color, Painter, Pen, circle_path, to_rgba};

/// Larger cursors are rejected by some systems.
const MAX_DIAMETER: f64 = 240.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CursorShape {
    Icon(CursorIcon),
    Brush { color: Color, size: f64 },
    Eraser { size: f64 },
    Hidden,
}

/// Straight RGBA pixels, `side` wide and high, with the hot spot in the middle.
pub struct CursorPixels {
    pub rgba: Vec<u8>,
    pub side: u16,
}

pub fn brush(color: Color, size: f64, scale: f64) -> CursorPixels {
    let outline = if color.is_light() { Color::argb(166, 0, 0, 0) } else { Color::argb(217, 255, 255, 255) };
    circle(color, outline, size, scale)
}

pub fn eraser(size: f64, scale: f64) -> CursorPixels {
    circle(Color::argb(90, 255, 255, 255), Color::argb(200, 30, 30, 30), size, scale)
}

fn circle(fill: Color, outline: Color, size: f64, scale: f64) -> CursorPixels {
    let diameter = (size.max(4.0) * scale).min(MAX_DIAMETER);
    let side = (diameter + 4.0 * scale).ceil() as u16;
    let center = f64::from(side) / 2.0;
    let mut pixels = Pixmap::new(side.into(), side.into()).expect("a cursor is never empty");
    if let Some(path) = circle_path(pt(center, center), diameter / 2.0) {
        let mut painter = Painter::new(pixels.as_mut(), Matrix::IDENTITY);
        painter.fill(&path, &Matrix::IDENTITY, fill);
        painter.stroke(&path, &Matrix::IDENTITY, Pen::new(outline, 1.25 * scale));
    }
    CursorPixels { rgba: to_rgba(&pixels), side }
}
