//! Drawing on pixels: a thin layer over tiny-skia with the few operations Overboard needs.

use std::sync::{Arc, OnceLock};

use tiny_skia::{
    BlendMode, FillRule, FilterQuality, LineCap, LineJoin, Paint, Path, PathBuilder, Pattern, Pixmap, PixmapMut,
    SpreadMode, Stroke, StrokeDash, Transform,
};

use crate::geom::{Matrix, Point, Rect, pt};
use crate::text::TextLayout;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const WHITE: Color = Color::rgb(255, 255, 255);

    pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> Color {
        Color { a, r, g, b }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color::argb(255, r, g, b)
    }

    /// The same color, `opacity` times as opaque.
    pub fn faded(self, opacity: f64) -> Color {
        Color { a: (f64::from(self.a) * opacity.clamp(0.0, 1.0)).round() as u8, ..self }
    }

    /// `#rgb`, `#rrggbb` or `#aarrggbb`.
    pub fn parse(text: &str) -> Option<Color> {
        let hex = text.strip_prefix('#')?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(hex, 16).ok()?;
        let byte = |shift: u32| (value >> shift) as u8;
        match hex.len() {
            3 => Some(Color::rgb((byte(8) & 15) * 17, (byte(4) & 15) * 17, (byte(0) & 15) * 17)),
            6 => Some(Color::rgb(byte(16), byte(8), byte(0))),
            8 => Some(Color::argb(byte(24), byte(16), byte(8), byte(0))),
            _ => None,
        }
    }

    pub fn is_light(self) -> bool {
        0.299 * f64::from(self.r) + 0.587 * f64::from(self.g) + 0.114 * f64::from(self.b) > 160.0
    }
}

impl std::fmt::Display for Color {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.a != 255 {
            return write!(f, "#{:02x}{:02x}{:02x}{:02x}", self.a, self.r, self.g, self.b);
        }
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// How a line is drawn. Caps and joins are always round.
#[derive(Clone, Copy)]
pub struct Pen {
    pub color: Color,
    pub width: f64,
    /// Lengths of the dashes and of the gaps, in line widths.
    pub dash: Option<(f64, f64)>,
}

impl Pen {
    pub fn new(color: Color, width: f64) -> Pen {
        Pen { color, width, dash: None }
    }
}

/// Draws on a tile: a rectangle of the window (or of an exported picture).
pub struct Painter<'a> {
    pixels: PixmapMut<'a>,
    /// Maps window units to the tile's pixels.
    to_pixels: Matrix,
}

impl<'a> Painter<'a> {
    pub fn new(pixels: PixmapMut<'a>, to_pixels: Matrix) -> Painter<'a> {
        Painter { pixels, to_pixels }
    }

    fn transform(&self, m: &Matrix) -> Transform {
        let m = *m * self.to_pixels;
        Transform::from_row(m.m11 as f32, m.m12 as f32, m.m21 as f32, m.m22 as f32, m.m31 as f32, m.m32 as f32)
    }

    /// Fills the whole tile, replacing what is there.
    pub fn clear(&mut self, color: Color) {
        self.pixels.fill(tiny_skia::Color::from_rgba8(color.r, color.g, color.b, color.a));
    }

    pub fn fill(&mut self, path: &Path, m: &Matrix, color: Color) {
        self.pixels.fill_path(path, &solid(color), FillRule::Winding, self.transform(m), None);
    }

    /// Fills what is inside an odd number of outlines: a shape with a hole.
    pub fn fill_even_odd(&mut self, path: &Path, m: &Matrix, color: Color) {
        self.pixels.fill_path(path, &solid(color), FillRule::EvenOdd, self.transform(m), None);
    }

    pub fn stroke(&mut self, path: &Path, m: &Matrix, pen: Pen) {
        let width = pen.width as f32;
        let stroke = Stroke {
            width,
            line_cap: if pen.dash.is_some() { LineCap::Butt } else { LineCap::Round },
            line_join: LineJoin::Round,
            dash: pen.dash.and_then(|(on, off)| StrokeDash::new(vec![on as f32 * width, off as f32 * width], 0.0)),
            ..Stroke::default()
        };
        self.pixels.stroke_path(path, &solid(pen.color), &stroke, self.transform(m), None);
    }

    pub fn fill_rect(&mut self, rect: Rect, m: &Matrix, color: Color) {
        if let Some(path) = rect_path(rect) {
            self.fill(&path, m, color);
        }
    }

    pub fn line(&mut self, from: Point, to: Point, m: &Matrix, pen: Pen) {
        if let Some(path) = lines_path(&[from, to], false) {
            self.stroke(&path, m, pen);
        }
    }

    pub fn text(&mut self, text: &TextLayout, origin: Point, font_size: f64, m: &Matrix, color: Color) {
        let k = font_size / crate::text::UNIT;
        let m = Matrix::scale(k, k) * Matrix::translation(origin) * *m;
        if let Some(path) = &text.path {
            self.fill(path, &m, color);
        }
        for (picture, frame) in &text.pictures {
            self.picture(picture, WHOLE, *frame, &m, 1.0);
        }
    }

    /// Draws the part of `picture` within `crop` (fractions of its size) in `frame`.
    pub fn picture(&mut self, picture: &Picture, crop: Rect, frame: Rect, m: &Matrix, opacity: f64) {
        let Some(path) = rect_path(frame) else { return };
        // Pixels of the whole picture to the frame's coordinates.
        let (sx, sy) = (
            frame.width / (crop.width * f64::from(picture.width())),
            frame.height / (crop.height * f64::from(picture.height())),
        );
        let source = pt(crop.x * f64::from(picture.width()), crop.y * f64::from(picture.height()));
        let to_frame = Matrix::translation(source * -1.0) * Matrix::scale(sx, sy) * Matrix::translation(frame.position());
        let device = to_frame * *m * self.to_pixels;
        if opacity >= 1.0 && picture.opaque && self.copy_picture(picture, crop, &device) {
            return;
        }

        // Shrunk pictures are sampled from a reduced copy, or details would shimmer.
        let shrink = (device.m11.hypot(device.m12)).min(device.m21.hypot(device.m22));
        let level = if shrink > 0.0 { (1.0 / shrink).log2().floor().max(0.0) as usize } else { 0 };
        let pixels = picture.level(level);
        let k = (f64::from(picture.width()) / f64::from(pixels.width()), f64::from(picture.height()) / f64::from(pixels.height()));
        let shader = Matrix::scale(k.0, k.1) * to_frame;
        let shader = Transform::from_row(
            shader.m11 as f32, shader.m12 as f32, shader.m21 as f32, shader.m22 as f32, shader.m31 as f32, shader.m32 as f32,
        );
        let quality = if shrink > 1.01 { FilterQuality::Bicubic } else { FilterQuality::Bilinear };
        let paint = Paint {
            shader: Pattern::new(pixels.as_ref(), SpreadMode::Pad, quality, opacity as f32, shader),
            anti_alias: true,
            ..Paint::default()
        };
        self.pixels.fill_path(&path, &paint, FillRule::Winding, self.transform(m), None);
    }

    /// The common case of a screen capture at its own size: pixels are copied as they are.
    /// Returns whether it applied.
    fn copy_picture(&mut self, picture: &Picture, crop: Rect, device: &Matrix) -> bool {
        const CLOSE: f64 = 1e-3;
        let whole = |v: f64| (v - v.round()).abs() < 0.02;
        if (device.m11 - 1.0).abs() * f64::from(picture.width()) > 0.05
            || (device.m22 - 1.0).abs() * f64::from(picture.height()) > 0.05
            || device.m12.abs() > CLOSE / 1e3
            || device.m21.abs() > CLOSE / 1e3
            || !whole(device.m31)
            || !whole(device.m32)
        {
            return false;
        }
        let (width, height) = (f64::from(picture.width()), f64::from(picture.height()));
        let edges = [crop.x * width, crop.y * height, crop.right() * width, crop.bottom() * height];
        if !edges.iter().all(|e| whole(*e)) {
            return false;
        }
        let [left, top, right, bottom] = edges.map(|e| e.round() as i64);
        let (dx, dy) = (device.m31.round() as i64, device.m32.round() as i64);
        let (tile_width, tile_height) = (i64::from(self.pixels.width()), i64::from(self.pixels.height()));
        let (x0, x1) = (left.max(-dx).max(0), right.min(tile_width - dx).min(i64::from(picture.width())));
        let (y0, y1) = (top.max(-dy).max(0), bottom.min(tile_height - dy).min(i64::from(picture.height())));
        if x0 >= x1 {
            return true;
        }
        let source = picture.level(0).data();
        let target = self.pixels.data_mut();
        for y in y0..y1 {
            let from = ((y * i64::from(picture.width()) + x0) * 4) as usize;
            let to = (((y + dy) * tile_width + x0 + dx) * 4) as usize;
            let bytes = ((x1 - x0) * 4) as usize;
            target[to..to + bytes].copy_from_slice(&source[from..from + bytes]);
        }
        true
    }

    /// A soft shadow under a rounded rectangle.
    pub fn shadow(&mut self, rect: Rect, radius: f64, blur: f64, color: Color, m: &Matrix) {
        const STEPS: usize = 12;
        for i in 0..STEPS {
            let spread = blur / 2.0 - blur * (i as f64 + 0.5) / STEPS as f64;
            let r = rect.inflate(spread);
            if let Some(path) = rounded_path(r, (radius + spread).max(1.0)) {
                self.fill(&path, m, color.faded(1.3 / STEPS as f64));
            }
        }
    }
}

fn solid(color: Color) -> Paint<'static> {
    let mut paint = Paint { anti_alias: true, blend_mode: BlendMode::SourceOver, ..Paint::default() };
    paint.set_color_rgba8(color.r, color.g, color.b, color.a);
    paint
}

pub fn rect_path(r: Rect) -> Option<Path> {
    let rect = tiny_skia::Rect::from_ltrb(r.x as f32, r.y as f32, r.right() as f32, r.bottom() as f32)?;
    Some(PathBuilder::from_rect(rect))
}

/// Straight lines through these points.
pub fn lines_path(points: &[Point], close: bool) -> Option<Path> {
    let mut path = PathBuilder::new();
    let (first, rest) = points.split_first()?;
    path.move_to(first.x as f32, first.y as f32);
    for p in rest {
        path.line_to(p.x as f32, p.y as f32);
    }
    if close {
        path.close();
    }
    path.finish()
}

pub fn ellipse_path(r: Rect) -> Option<Path> {
    PathBuilder::from_oval(tiny_skia::Rect::from_ltrb(r.x as f32, r.y as f32, r.right() as f32, r.bottom() as f32)?)
}

pub fn circle_path(center: Point, radius: f64) -> Option<Path> {
    PathBuilder::from_circle(center.x as f32, center.y as f32, radius as f32)
}

pub fn rounded_path(r: Rect, radius: f64) -> Option<Path> {
    let radius = radius.min(r.width / 2.0).min(r.height / 2.0);
    if radius <= 0.0 {
        return rect_path(r);
    }
    // Control points that make a cubic curve follow a quarter of a circle.
    let k = radius * (1.0 - 0.552_284_75);
    let (left, top, right, bottom) = (r.x, r.y, r.right(), r.bottom());
    let mut path = PathBuilder::new();
    let mut cubic = |a: (f64, f64), b: (f64, f64), c: (f64, f64), d: (f64, f64), first: bool| {
        if first {
            path.move_to(a.0 as f32, a.1 as f32);
        } else {
            path.line_to(a.0 as f32, a.1 as f32);
        }
        path.cubic_to(b.0 as f32, b.1 as f32, c.0 as f32, c.1 as f32, d.0 as f32, d.1 as f32);
    };
    cubic((right - radius, top), (right - k, top), (right, top + k), (right, top + radius), true);
    cubic((right, bottom - radius), (right, bottom - k), (right - k, bottom), (right - radius, bottom), false);
    cubic((left + radius, bottom), (left + k, bottom), (left, bottom - k), (left, bottom - radius), false);
    cubic((left, top + radius), (left, top + k), (left + k, top), (left + radius, top), false);
    path.close();
    path.finish()
}

/// All of a picture, as a fraction of its size.
pub const WHOLE: Rect = Rect::new(0.0, 0.0, 1.0, 1.0);

/// Pixels that never change, with reduced copies made when needed.
pub struct Picture {
    levels: [OnceLock<Pixmap>; Picture::LEVELS],
    opaque: bool,
}

impl Picture {
    const LEVELS: usize = 8;

    pub fn new(pixels: Pixmap) -> Arc<Picture> {
        let opaque = pixels.pixels().iter().all(|p| p.alpha() == 255);
        let levels = [const { OnceLock::new() }; Picture::LEVELS];
        let _ = levels[0].set(pixels);
        Arc::new(Picture { levels, opaque })
    }

    /// From straight (not premultiplied) RGBA bytes. None if there are not enough of them.
    pub fn from_rgba(width: u32, height: u32, mut rgba: Vec<u8>) -> Option<Arc<Picture>> {
        for p in rgba.as_chunks_mut::<4>().0 {
            let a = u16::from(p[3]);
            if a != 255 {
                for c in &mut p[..3] {
                    *c = ((u16::from(*c) * a + 127) / 255) as u8;
                }
            }
        }
        Some(Picture::new(Pixmap::from_vec(rgba, tiny_skia::IntSize::from_wh(width, height)?)?))
    }

    /// From an encoded image: PNG, JPEG, BMP, GIF or WebP.
    pub fn decode(bytes: &[u8]) -> Option<Arc<Picture>> {
        let image = image::load_from_memory(bytes).ok()?.into_rgba8();
        Picture::from_rgba(image.width(), image.height(), image.into_raw())
    }

    pub fn encode_png(&self) -> Vec<u8> {
        encode_png(self.level(0))
    }

    pub fn width(&self) -> u32 {
        self.level(0).width()
    }

    pub fn height(&self) -> u32 {
        self.level(0).height()
    }

    /// The pixels, halved `level` times.
    fn level(&self, level: usize) -> &Pixmap {
        let level = level.min(Picture::LEVELS - 1);
        self.levels[level].get_or_init(|| halve(self.level(level - 1)))
    }

    pub fn pixels(&self) -> &Pixmap {
        self.level(0)
    }
}

fn halve(source: &Pixmap) -> Pixmap {
    let (sw, sh) = (source.width() as usize, source.height() as usize);
    let (width, height) = (sw.div_ceil(2), sh.div_ceil(2));
    let from = source.data();
    let mut data = vec![0u8; width * height * 4];
    for y in 0..height {
        let (y0, y1) = (y * 2, (y * 2 + 1).min(sh - 1));
        for x in 0..width {
            let (x0, x1) = (x * 2, (x * 2 + 1).min(sw - 1));
            for c in 0..4 {
                let at = |x: usize, y: usize| u32::from(from[(y * sw + x) * 4 + c]);
                data[(y * width + x) * 4 + c] = ((at(x0, y0) + at(x1, y0) + at(x0, y1) + at(x1, y1) + 2) / 4) as u8;
            }
        }
    }
    let size = tiny_skia::IntSize::from_wh(width as u32, height as u32).expect("a non-empty picture");
    Pixmap::from_vec(data, size).expect("as many bytes as pixels need")
}

/// Straight (not premultiplied) RGBA bytes.
pub fn to_rgba(pixels: &Pixmap) -> Vec<u8> {
    pixels
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

/// PNG bytes, compressed lightly: screens are large and saved often.
pub fn encode_png(pixels: &Pixmap) -> Vec<u8> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};
    let mut png = Vec::new();
    let rgba = to_rgba(pixels);
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Adaptive)
        .write_image(&rgba, pixels.width(), pixels.height(), ExtendedColorType::Rgba8)
        .expect("writing to memory does not fail");
    png
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_read_and_write_as_in_files() {
        for text in ["#e03131", "#80112233"] {
            assert_eq!(Color::parse(text).unwrap().to_string(), text);
        }
        assert_eq!(Color::parse("#fff"), Some(Color::WHITE));
        for text in ["", "red", "#12", "#+12345", "#ééé"] {
            assert_eq!(Color::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_picture_at_its_own_size_is_copied_exactly() {
        let rgba: Vec<u8> = (0..20 * 10).flat_map(|i| [i as u8, (i * 3) as u8, 7, 255]).collect();
        let picture = Picture::from_rgba(20, 10, rgba.clone()).unwrap();
        let mut target = Pixmap::new(30, 20).unwrap();
        // Shown at 200 %: half as large in window units.
        Painter::new(target.as_mut(), Matrix::scale(2.0, 2.0)).picture(
            &picture, WHOLE, Rect::new(2.0, 3.0, 10.0, 5.0), &Matrix::IDENTITY, 1.0,
        );
        for (x, y) in [(0u32, 0u32), (19, 9), (7, 4)] {
            let p = target.pixel(x + 4, y + 6).unwrap();
            let i = (y * 20 + x) as usize * 4;
            assert_eq!([p.red(), p.green(), p.blue(), p.alpha()], rgba[i..i + 4]);
        }
        assert_eq!(target.pixel(3, 6).unwrap().alpha(), 0);
        assert_eq!(target.pixel(24, 6).unwrap().alpha(), 0);
    }
}
