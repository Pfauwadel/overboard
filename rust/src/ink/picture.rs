//! Elements to pictures (export, system clipboard) and picture files to load (paste, drop).

use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use tiny_skia::{Pixmap, PixmapMut};

use super::element::ElementRef;
use crate::geom::{Matrix, Rect, pt};
use crate::paint::{Color, Painter, Picture};

/// Exports at twice the on-screen size, for sharp text and strokes.
const SCALE: f64 = 2.0;
/// Largest side of an exported picture, in pixels.
const MAX_SIDE: f64 = 8192.0;
const MARGIN: f64 = 24.0;

const EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "bmp", "gif", "webp"];

/// Draws the elements around their bounds, on `background` (transparent if none). None without elements.
pub fn render(elements: &[ElementRef], background: Option<Color>, dark: bool) -> Option<Pixmap> {
    let area = Rect::union_all(elements.iter().map(|e| e.bounds))?.inflate(MARGIN);
    let scale = SCALE.min(MAX_SIDE / area.width.max(area.height));
    let side = |length: f64| (length * scale).ceil().max(1.0) as u32;
    let mut pixels = Pixmap::new(side(area.width), side(area.height))?;
    let view = Matrix::translation(area.position() * -1.0) * Matrix::scale(scale, scale);
    let width = pixels.width();
    const BAND: u32 = 64;
    pixels.data_mut().par_chunks_mut((width * BAND * 4) as usize).enumerate().for_each(|(i, band)| {
        let height = band.len() as u32 / (width * 4);
        let Some(tile) = PixmapMut::from_bytes(band, width, height) else { return };
        let top = f64::from(i as u32 * BAND);
        let mut painter = Painter::new(tile, Matrix::translation(pt(0.0, -top)));
        if let Some(color) = background {
            painter.clear(color);
        }
        for element in elements {
            element.render(&mut painter, &view, dark);
        }
    });
    Some(pixels)
}

pub fn is_picture(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The pictures among these files, skipping those that cannot be read.
pub fn load(paths: &[impl AsRef<Path>]) -> Vec<Arc<Picture>> {
    let pictures = paths.iter().map(AsRef::as_ref).filter(|p| is_picture(p));
    pictures.filter_map(|p| Picture::decode(&std::fs::read(p).ok()?)).collect()
}
