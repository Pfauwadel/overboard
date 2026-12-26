//! Text laid out with the system's fonts, kept as outlines so it can be zoomed, turned and exported.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use cosmic_text::{
    Attrs, Buffer, CacheKey, CacheKeyFlags, Command, Family, FontSystem, Metrics, Shaping, SubpixelBin, SwashCache,
    SwashContent, Weight, fontdb,
};
use tiny_skia::{Path, PathBuilder};
use unicode_segmentation::UnicodeSegmentation;

use crate::geom::{Point, Rect, pt};
use crate::paint::Picture;

/// Text is laid out at this font size, then scaled.
pub const UNIT: f64 = 100.0;

/// The first one installed is used.
const FAMILIES: [&str; 8] = [
    "Segoe UI", "Helvetica Neue", "Arial", "Inter", "Noto Sans", "Liberation Sans", "Ubuntu", "DejaVu Sans",
];

pub const MEDIUM: u16 = 500;
pub const SEMIBOLD: u16 = 600;

struct Fonts {
    system: FontSystem,
    cache: SwashCache,
    family: Option<&'static str>,
    /// Labels of the interface: laid out once.
    labels: HashMap<(String, u16), Arc<TextLayout>>,
}

static FONTS: LazyLock<Mutex<Fonts>> = LazyLock::new(|| {
    let system = FontSystem::new();
    let installed = |name: &&str| system.db().faces().any(|f| f.families.iter().any(|(family, _)| family == name));
    let family = FAMILIES.iter().find(|name| installed(name)).copied();
    Mutex::new(Fonts { system, cache: SwashCache::new(), family, labels: HashMap::new() })
});

fn fonts() -> MutexGuard<'static, Fonts> {
    FONTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Finds the fonts ahead of their first use, which takes a moment.
pub fn preload() {
    std::thread::spawn(|| drop(TextLayout::label("Overboard", SEMIBOLD)));
}

/// One line of text, in layout units.
#[derive(Debug)]
struct Line {
    /// Bytes of the text on this line, without the line break.
    start: usize,
    end: usize,
    /// Places the caret can take, from left to right.
    stops: Vec<(usize, f64)>,
}

/// Text ready to draw. Lengths are in units of 1/[`UNIT`] of the font size, from the top left corner.
#[derive(Debug)]
pub struct TextLayout {
    pub path: Option<Path>,
    /// Glyphs that are pictures: emoji.
    pub pictures: Vec<(Arc<Picture>, Rect)>,
    width: f64,
    line_height: f64,
    lines: Vec<Line>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}×{})", self.width(), self.height())
    }
}

impl TextLayout {
    pub fn new(text: &str, weight: u16) -> TextLayout {
        fonts().layout(text, weight)
    }

    /// The same, remembered: for the fixed texts of the interface.
    pub fn label(text: &str, weight: u16) -> Arc<TextLayout> {
        let mut fonts = fonts();
        let key = (text.to_owned(), weight);
        if let Some(label) = fonts.labels.get(&key) {
            return label.clone();
        }
        let label = Arc::new(fonts.layout(text, weight));
        // File names and zoom levels end up here too: forget them once in a while.
        if fonts.labels.len() > 200 {
            fonts.labels.clear();
        }
        fonts.labels.insert(key, label.clone());
        label
    }

    pub fn width(&self, font_size: f64) -> f64 {
        self.width * font_size / UNIT
    }

    pub fn line_height(&self, font_size: f64) -> f64 {
        self.line_height * font_size / UNIT
    }

    pub fn height(&self, font_size: f64) -> f64 {
        self.line_height(font_size) * self.lines.len() as f64
    }

    /// Top of the caret before the byte `index` of the text.
    pub fn caret(&self, index: usize, font_size: f64) -> Point {
        let row = self.row_of(index);
        let x = self.lines[row].stops.iter().rev().find(|(i, _)| *i <= index).map_or(0.0, |s| s.1);
        pt(x, row as f64 * self.line_height) * (font_size / UNIT)
    }

    fn row_of(&self, index: usize) -> usize {
        self.lines.iter().rposition(|l| l.start <= index).unwrap_or(0)
    }

    /// The bytes of the line holding `index`.
    pub fn line_around(&self, index: usize) -> (usize, usize) {
        let line = &self.lines[self.row_of(index)];
        (line.start, line.end)
    }

    /// The place in the text closest to `point`.
    pub fn index_at(&self, point: Point, font_size: f64) -> usize {
        let p = point * (UNIT / font_size);
        let row = (p.y / self.line_height).floor().clamp(0.0, (self.lines.len() - 1) as f64) as usize;
        let line = &self.lines[row];
        let closest = line.stops.iter().min_by(|a, b| (a.1 - p.x).abs().total_cmp(&(b.1 - p.x).abs()));
        closest.map_or(line.start, |s| s.0)
    }

    /// Rectangles covering the bytes from `start` to `end`.
    pub fn selection(&self, start: usize, end: usize, font_size: f64) -> Vec<Rect> {
        let height = self.line_height(font_size);
        self.lines
            .iter()
            .filter(|l| l.start < end && l.end >= start)
            .map(|l| {
                let from = self.caret(start.max(l.start), font_size);
                let to = self.caret(end.min(l.end), font_size);
                // A selected line break shows as a sliver.
                let extra = if end > l.end { height * 0.2 } else { 0.0 };
                Rect::new(from.x, from.y, (to.x - from.x).max(0.0) + extra, height)
            })
            .collect()
    }
}

impl Fonts {
    fn layout(&mut self, text: &str, weight: u16) -> TextLayout {
        let family = self.family.map_or(Family::SansSerif, Family::Name);
        let attrs = Attrs::new()
            .family(family)
            .weight(Weight(weight))
            .cache_key_flags(CacheKeyFlags::DISABLE_HINTING);
        let (ascent, line_height) = self.metrics(&attrs);

        let mut path = PathBuilder::new();
        let mut pictures = Vec::new();
        let mut lines = Vec::new();
        let mut width: f64 = 0.0;
        let mut start = 0;
        for (row, line) in text.split('\n').enumerate() {
            let content = line.strip_suffix('\r').unwrap_or(line);
            let top = row as f64 * line_height;
            let mut stops = vec![(start, 0.0)];
            // A system without any font: no text rather than no drawing at all.
            if self.system.db().is_empty() {
                lines.push(Line { start, end: start + content.len(), stops });
                start += line.len() + 1;
                continue;
            }
            // Lines are laid out one by one: exactly those of the text, whatever other separators it holds.
            let mut buffer = Buffer::new(&mut self.system, Metrics::new(UNIT as f32, line_height as f32));
            buffer.set_size(None, None);
            let flat = content.replace(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'), " ");
            // Replacing must not move bytes, or the caret would land inside characters.
            let shown = if flat.len() == content.len() { flat.as_str() } else { content };
            buffer.set_text(shown, &attrs, Shaping::Advanced, None);
            buffer.shape_until_scroll(&mut self.system, false);
            for run in buffer.layout_runs().take(1) {
                for glyph in run.glyphs {
                    let (key, _, _) = CacheKey::new(
                        glyph.font_id, glyph.glyph_id, glyph.font_size, (0.0, 0.0), glyph.font_weight, glyph.cache_key_flags,
                    );
                    debug_assert!(key.x_bin == SubpixelBin::Zero);
                    let origin = pt(
                        f64::from(glyph.x + glyph.x_offset * glyph.font_size),
                        top + ascent + f64::from(glyph.y - glyph.y_offset * glyph.font_size),
                    );
                    self.glyph(key, origin, &mut path, &mut pictures);

                    // A cluster of several characters (a ligature) is split evenly.
                    let cluster = shown.get(glyph.start..glyph.end).unwrap_or("");
                    let count = cluster.graphemes(true).count().max(1) as f64;
                    let step = f64::from(glyph.w) / count;
                    for (i, (at, _)) in cluster.grapheme_indices(true).enumerate() {
                        let (x0, x1) = (f64::from(glyph.x) + step * i as f64, f64::from(glyph.x) + step * (i + 1) as f64);
                        let index = start + glyph.start + at;
                        let next = start + glyph.start + cluster[at..].graphemes(true).next().map_or(0, str::len) + at;
                        let (before, after) = if glyph.level.is_rtl() { (x1, x0) } else { (x0, x1) };
                        stops.retain(|s| s.0 != index);
                        stops.push((index, before));
                        stops.retain(|s| s.0 != next);
                        stops.push((next, after));
                    }
                    width = width.max(f64::from(glyph.x + glyph.w));
                }
            }
            stops.sort_by_key(|s| s.0);
            lines.push(Line { start, end: start + content.len(), stops });
            start += line.len() + 1;
        }
        TextLayout { path: path.finish(), pictures, width, line_height, lines }
    }

    /// Ascent and line height of the main font.
    fn metrics(&mut self, attrs: &Attrs) -> (f64, f64) {
        let query = fontdb::Query { families: &[attrs.family], weight: attrs.weight, ..fontdb::Query::default() };
        let main = self.system.db().query(&query);
        let font = main.and_then(|id| self.system.get_font(id, attrs.weight));
        font.map_or((UNIT, UNIT * 1.3), |font| {
            let m = font.metrics();
            let k = UNIT / f64::from(m.units_per_em.max(1));
            let (ascent, descent, gap) = (f64::from(m.ascent), f64::from(m.descent).abs(), f64::from(m.leading).max(0.0));
            ((ascent + gap / 2.0) * k, (ascent + descent + gap) * k)
        })
    }

    fn glyph(&mut self, key: CacheKey, origin: Point, path: &mut PathBuilder, pictures: &mut Vec<(Arc<Picture>, Rect)>) {
        let image = self.cache.get_image_uncached(&mut self.system, key);
        if let Some(image) = image.filter(|i| i.content == SwashContent::Color) {
            let place = image.placement;
            let frame = Rect::new(
                origin.x + f64::from(place.left), origin.y - f64::from(place.top), f64::from(place.width), f64::from(place.height),
            );
            pictures.extend(Picture::from_rgba(place.width, place.height, image.data).map(|p| (p, frame)));
            return;
        }
        let Some(commands) = self.cache.get_outline_commands(&mut self.system, key) else { return };
        // Font outlines have their vertical axis upwards.
        let at = |x: f32, y: f32| (origin.x as f32 + x, origin.y as f32 - y);
        for command in commands {
            match command {
                Command::MoveTo(p) => {
                    let p = at(p.x, p.y);
                    path.move_to(p.0, p.1);
                }
                Command::LineTo(p) => {
                    let p = at(p.x, p.y);
                    path.line_to(p.0, p.1);
                }
                Command::QuadTo(a, p) => {
                    let (a, p) = (at(a.x, a.y), at(p.x, p.y));
                    path.quad_to(a.0, a.1, p.0, p.1);
                }
                Command::CurveTo(a, b, p) => {
                    let (a, b, p) = (at(a.x, a.y), at(b.x, b.y), at(p.x, p.y));
                    path.cubic_to(a.0, a.1, b.0, b.1, p.0, p.1);
                }
                Command::Close => path.close(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_measured() {
        let one = TextLayout::new("Bonjour", SEMIBOLD);
        let two = TextLayout::new("Bonjour\nà tous", SEMIBOLD);
        assert!(one.width(20.0) > 40.0 && one.width(20.0) < 120.0, "{}", one.width(20.0));
        assert_eq!(two.height(20.0), one.height(20.0) * 2.0);
        assert!(TextLayout::new("Bonjour ", SEMIBOLD).width(20.0) > one.width(20.0));
        assert!(one.path.is_some());
    }

    #[test]
    fn the_caret_and_the_pointer_agree() {
        let text = "été 😀\n\nfin";
        let layout = TextLayout::new(text, SEMIBOLD);
        let half = layout.line_height(30.0) / 2.0;
        for (i, _) in text.grapheme_indices(true).chain([(text.len(), "")]) {
            assert_eq!(layout.index_at(layout.caret(i, 30.0) + pt(0.0, half), 30.0), i, "at {i}");
        }
    }

    #[test]
    fn odd_text_does_not_fail() {
        for text in ["", "\n", "a\tb", "a\r\nb", "\u{2028}x", "العربية abc", "\u{0}", "e\u{301}"] {
            let layout = TextLayout::new(text, SEMIBOLD);
            layout.caret(text.len(), 10.0);
            layout.selection(0, text.len(), 10.0);
        }
    }
}
