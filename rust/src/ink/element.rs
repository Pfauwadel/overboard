//! What a canvas holds: strokes, shapes, text and pictures.

use std::f64::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tiny_skia::{Path, PathBuilder};

use super::settings::display;
use super::stroke::Stroke;
use crate::geom::{Matrix, Point, Rect, Vector, pt};
use crate::paint::{Color, Painter, Pen, Picture, WHOLE, ellipse_path, lines_path, rect_path};
use crate::text::{SEMIBOLD, TextLayout};

/// Tells elements apart, even identical ones.
pub type ElementId = u64;

/// Something drawn on a canvas. Elements are immutable once created. Each has its own coordinates,
/// placed on the board by its placement: the rotation and scale it was given, if any.
pub struct Element {
    pub id: ElementId,
    pub kind: Kind,
    /// Maps the element's own coordinates to the board.
    pub placement: Matrix,
    /// Area covered on the board, axis-aligned.
    pub bounds: Rect,
    /// The element's box in its own coordinates: what the selection frame and its handles follow.
    pub frame: Rect,
}

pub type ElementRef = Arc<Element>;

pub enum Kind {
    Stroke(StrokeElement),
    Shape(ShapeElement),
    Text(TextElement),
    Image(ImageElement),
}

/// A freehand stroke, filled as an outline. Highlighter strokes are translucent.
pub struct StrokeElement {
    pub stroke: Stroke,
    pub opacity: f64,
    /// On the board.
    outline: Option<Path>,
    polygon: Vec<Point>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeKind {
    Line,
    Arrow,
    Rectangle,
    Ellipse,
}

/// A line, arrow, rectangle or ellipse. Lines and arrows are transformed through their ends; rectangles
/// and ellipses keep a placement, drawn with an even line width.
pub struct ShapeElement {
    pub kind: ShapeKind,
    pub start: Point,
    pub end: Point,
    pub color: Color,
    pub thickness: f64,
    /// On the board.
    path: Option<Path>,
    lines: Vec<Vec<Point>>,
}

pub struct TextElement {
    pub text: String,
    pub origin: Point,
    pub color: Color,
    pub font_size: f64,
    layout: Arc<TextLayout>,
}

/// A picture, such as a screen capture. Always shown as is, whatever the background.
/// Cropping only hides the edges: the whole picture is kept, and can be uncropped.
pub struct ImageElement {
    pub picture: Arc<Picture>,
    /// The part shown in the element's frame, as a fraction of the picture's size.
    pub crop: Rect,
    /// The picture as it is written in files: encoded once.
    png: Arc<std::sync::OnceLock<Vec<u8>>>,
}

fn next_id() -> ElementId {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Element {
    fn build(kind: Kind, placement: Matrix, bounds: Rect, frame: Rect) -> ElementRef {
        Arc::new(Element { id: next_id(), kind, placement, bounds, frame })
    }

    pub fn stroke(stroke: Stroke, opacity: f64, placement: Matrix) -> ElementRef {
        let (outline, polygon) = if placement.is_identity() {
            stroke.outline()
        } else {
            // Placed points, so the outline keeps an even width whatever the stretching.
            let points = stroke.points.iter().map(|p| p.at(p.position().transform(&placement))).collect();
            Stroke::from_points(stroke.color, stroke.size * placement.mean_scale(), stroke.uses_pressure, points).outline()
        }
        .into_parts();
        let bounds = Rect::around(polygon.iter().copied()).unwrap_or_default();
        let frame = Rect::around(stroke.points.iter().map(|p| p.position()))
            .map_or(Rect::default(), |r| r.inflate(stroke.size / 2.0));
        let kind = Kind::Stroke(StrokeElement { stroke, opacity, outline, polygon });
        Element::build(kind, placement, bounds, frame)
    }

    pub fn shape(kind: ShapeKind, start: Point, end: Point, color: Color, thickness: f64, placement: Matrix) -> ElementRef {
        let frame = Rect::from_points(start, end);
        let lines: Vec<Vec<Point>> = match kind {
            ShapeKind::Line => vec![vec![start, end]],
            ShapeKind::Arrow => arrow(start, end, thickness),
            ShapeKind::Rectangle => {
                let c = frame.corners();
                vec![vec![c[0], c[1], c[2], c[3], c[0]]]
            }
            ShapeKind::Ellipse => {
                let c = frame.center();
                let at = |i: i32| {
                    let (sin, cos) = (f64::from(i) * PI / 48.0).sin_cos();
                    pt(c.x + cos * frame.width / 2.0, c.y + sin * frame.height / 2.0)
                };
                vec![(0..=96).map(at).collect()]
            }
        };
        let path = match kind {
            ShapeKind::Rectangle if frame.width > 0.0 && frame.height > 0.0 => rect_path(frame),
            ShapeKind::Ellipse if frame.width > 0.0 && frame.height > 0.0 => ellipse_path(frame),
            _ => {
                let mut path = PathBuilder::new();
                for line in &lines {
                    if let Some(line) = lines_path(line, false) {
                        path.push_path(&line);
                    }
                }
                path.finish()
            }
        };
        let path = path.and_then(|p| p.transform(to_skia(&placement)));
        let lines: Vec<Vec<Point>> =
            lines.into_iter().map(|l| l.into_iter().map(|p| p.transform(&placement)).collect()).collect();
        let bounds = Rect::around(lines.iter().flatten().copied())
            .unwrap_or_default()
            .inflate(thickness * placement.mean_scale() / 2.0);
        let kind = Kind::Shape(ShapeElement { kind, start, end, color, thickness, path, lines });
        Element::build(kind, placement, bounds, frame)
    }

    pub fn text(text: String, origin: Point, color: Color, font_size: f64, placement: Matrix) -> ElementRef {
        let layout = Arc::new(TextLayout::new(&text, SEMIBOLD));
        Element::text_laid_out(TextElement { text, origin, color, font_size, layout }, placement)
    }

    fn text_laid_out(text: TextElement, placement: Matrix) -> ElementRef {
        let (width, height) = (text.layout.width(text.font_size), text.layout.height(text.font_size));
        let frame = Rect::new(text.origin.x, text.origin.y, width, height);
        Element::build(Kind::Text(text), placement, frame.transform(&placement), frame)
    }

    /// A whole picture shown in `frame`.
    pub fn image(picture: Arc<Picture>, frame: Rect) -> ElementRef {
        let image = ImageElement { picture, crop: WHOLE, png: Arc::default() };
        Element::image_placed(image, frame, Matrix::IDENTITY)
    }

    /// `png`: the picture as read from a file, so it is written back as it was.
    pub fn image_from_png(picture: Arc<Picture>, png: Vec<u8>, frame: Rect, crop: Rect, placement: Matrix) -> ElementRef {
        let image = ImageElement { picture, crop, png: Arc::new(png.into()) };
        Element::image_placed(image, frame, placement)
    }

    fn image_placed(image: ImageElement, frame: Rect, placement: Matrix) -> ElementRef {
        Element::build(Kind::Image(image), placement, frame.transform(&placement), frame)
    }

    /// Whether the eraser removes the element: it removes what is drawn over a picture, never the picture itself.
    pub fn is_erasable(&self) -> bool {
        !matches!(self.kind, Kind::Image(_))
    }

    /// Whether resizing by a corner keeps the proportions (unless Shift is held).
    pub fn keeps_proportions(&self) -> bool {
        matches!(self.kind, Kind::Image(_) | Kind::Text(_))
    }

    /// Whether the sides of the selection frame stretch it in one direction. Stretched letters only look wrong.
    pub fn can_stretch(&self) -> bool {
        !matches!(self.kind, Kind::Text(_))
    }

    pub fn as_text(&self) -> Option<&TextElement> {
        if let Kind::Text(text) = &self.kind { Some(text) } else { None }
    }

    pub fn is_image(&self) -> bool {
        matches!(self.kind, Kind::Image(_))
    }

    /// Lines and arrows are edited by their ends.
    pub fn as_line(&self) -> Option<&ShapeElement> {
        match &self.kind {
            Kind::Shape(s) if matches!(s.kind, ShapeKind::Line | ShapeKind::Arrow) => Some(s),
            _ => None,
        }
    }

    /// Maps a board point to the element's own coordinates.
    fn to_local(&self, point: Point) -> Point {
        self.placement.invert().map_or(point, |m| point.transform(&m))
    }

    /// Draws the element; `view` maps the board to the window.
    pub fn render(&self, painter: &mut Painter, view: &Matrix, dark: bool) {
        self.render_faded(painter, view, dark, 1.0);
    }

    pub fn render_faded(&self, painter: &mut Painter, view: &Matrix, dark: bool, opacity: f64) {
        match &self.kind {
            Kind::Stroke(s) => {
                if let Some(outline) = &s.outline {
                    painter.fill(outline, view, display(s.stroke.color, dark).faded(s.opacity * opacity));
                }
            }
            Kind::Shape(s) => {
                if let Some(path) = &s.path {
                    let width = s.thickness * self.placement.mean_scale();
                    painter.stroke(path, view, Pen::new(display(s.color, dark).faded(opacity), width));
                }
            }
            Kind::Text(t) => {
                let color = display(t.color, dark).faded(opacity);
                painter.text(&t.layout, t.origin, t.font_size, &(self.placement * *view), color);
            }
            Kind::Image(i) => painter.picture(&i.picture, i.crop, self.frame, &(self.placement * *view), opacity),
        }
    }

    /// Whether a circle of the given radius around `point` touches the element.
    pub fn hit_test(&self, point: Point, radius: f64) -> bool {
        if !self.bounds.inflate(radius).contains(point) {
            return false;
        }
        match &self.kind {
            Kind::Stroke(s) => near(&s.polygon, true, point, radius) || inside(&s.polygon, point),
            Kind::Shape(s) => {
                let reach = s.thickness * self.placement.mean_scale() / 2.0 + radius;
                s.lines.iter().any(|line| near(line, false, point, reach))
            }
            Kind::Text(_) | Kind::Image(_) => {
                let scale = self.placement.mean_scale().max(1e-12);
                self.frame.inflate(radius / scale).contains(self.to_local(point))
            }
        }
    }

    /// The same element, with `transform` (board coordinates) applied after its placement. A mere move is
    /// applied to the content itself: files stay readable by earlier versions.
    pub fn transform(&self, transform: &Matrix) -> ElementRef {
        let placement = self.placement * *transform;
        let moved = placement.is_translation().then(|| placement.offset());
        match &self.kind {
            Kind::Stroke(s) => match moved {
                None => Element::stroke(s.stroke.clone(), s.opacity, placement),
                Some(by) => {
                    let mut stroke = s.stroke.clone();
                    for p in &mut stroke.points {
                        *p = p.at(p.position() + by);
                    }
                    Element::stroke(stroke, s.opacity, Matrix::IDENTITY)
                }
            },
            Kind::Shape(s) => {
                if self.as_line().is_none() && moved.is_none() {
                    return Element::shape(s.kind, s.start, s.end, s.color, s.thickness, placement);
                }
                // Through the ends: a line stays a line, with its arrow head upright.
                let (start, end) = (s.start.transform(&placement), s.end.transform(&placement));
                Element::shape(s.kind, start, end, s.color, s.thickness * placement.mean_scale(), Matrix::IDENTITY)
            }
            Kind::Text(t) => {
                let placement = if placement.determinant() < 0.0 { self.readable(&placement) } else { placement };
                let (origin, placement) = if placement.is_translation() {
                    (t.origin + placement.offset(), Matrix::IDENTITY)
                } else {
                    (t.origin, placement)
                };
                let text = TextElement { text: t.text.clone(), layout: t.layout.clone(), origin, ..*t };
                Element::text_laid_out(text, placement)
            }
            Kind::Image(i) => {
                let image = ImageElement { picture: i.picture.clone(), png: i.png.clone(), crop: i.crop };
                match moved {
                    Some(by) => Element::image_placed(image, self.frame.translate(by), Matrix::IDENTITY),
                    None => Element::image_placed(image, self.frame, placement),
                }
            }
        }
    }

    pub fn translate(&self, by: Vector) -> ElementRef {
        self.transform(&Matrix::translation(by))
    }

    /// Text is never shown mirrored: flipped, it goes where its mirror image would be, mirrored once more
    /// about its own center, along the axis that keeps it closest to its previous direction.
    fn readable(&self, mirrored: &Matrix) -> Matrix {
        let center = self.frame.center();
        let mirror = |x: f64, y: f64| Matrix::scale(x, y).around(center) * *mirrored;
        let turned = |m: &Matrix| {
            let turn = (m.angle() - self.placement.angle()).rem_euclid(2.0 * PI);
            turn.min(2.0 * PI - turn)
        };
        let (horizontal, vertical) = (mirror(-1.0, 1.0), mirror(1.0, -1.0));
        if turned(&horizontal) <= turned(&vertical) { horizontal } else { vertical }
    }
}

impl StrokeElement {
    pub fn points(&self) -> &[super::stroke::InkPoint] {
        &self.stroke.points
    }
}

impl ShapeElement {
    /// The same line or arrow, between other ends.
    pub fn with_ends(&self, start: Point, end: Point) -> ElementRef {
        Element::shape(self.kind, start, end, self.color, self.thickness, Matrix::IDENTITY)
    }
}

impl TextElement {
    /// The same text, saying something else.
    pub fn with_text(&self, text: String, placement: Matrix) -> ElementRef {
        Element::text(text, self.origin, self.color, self.font_size, placement)
    }
}

impl ImageElement {
    /// The picture as PNG, encoded once.
    pub fn png(&self) -> &[u8] {
        self.png.get_or_init(|| self.picture.encode_png())
    }

    /// Where the whole picture lies when its shown part is in `frame`, in the element's own coordinates.
    pub fn full_frame(&self, frame: Rect) -> Rect {
        let (width, height) = (frame.width / self.crop.width, frame.height / self.crop.height);
        Rect::new(frame.x - self.crop.x * width, frame.y - self.crop.y * height, width, height)
    }

    /// The same picture showing only what lies within `frame`; `element` is the one holding it.
    pub fn with_frame(&self, element: &Element, frame: Rect) -> ElementRef {
        let full = self.full_frame(element.frame);
        let crop = Rect::new(
            (frame.x - full.x) / full.width,
            (frame.y - full.y) / full.height,
            frame.width / full.width,
            frame.height / full.height,
        );
        let image = ImageElement { picture: self.picture.clone(), png: self.png.clone(), crop };
        Element::image_placed(image, frame, element.placement)
    }
}

impl ShapeKind {
    /// Applies the Shift constraint: 45° angles for lines, squares and circles for the others.
    pub fn constrain(self, start: Point, end: Point) -> Point {
        let d = end - start;
        match self {
            ShapeKind::Line | ShapeKind::Arrow => {
                let step = PI / 4.0;
                let (sin, cos) = ((d.y.atan2(d.x) / step).round() * step).sin_cos();
                start + pt(cos, sin) * d.length()
            }
            ShapeKind::Rectangle | ShapeKind::Ellipse => {
                let side = d.x.abs().max(d.y.abs());
                start + pt(side.copysign(d.x), side.copysign(d.y))
            }
        }
    }
}

fn arrow(start: Point, end: Point, thickness: f64) -> Vec<Vec<Point>> {
    const SPREAD: f64 = PI / 7.0;
    let d = end - start;
    let head = (thickness * 3.5).max(12.0).min(d.length().max(1e-6) * 0.6);
    let angle = d.y.atan2(d.x);
    let wing = |turn: f64| {
        let (sin, cos) = (angle + turn).sin_cos();
        end - pt(cos, sin) * head
    };
    vec![vec![start, end], vec![wing(-SPREAD), end, wing(SPREAD)]]
}

fn to_skia(m: &Matrix) -> tiny_skia::Transform {
    tiny_skia::Transform::from_row(m.m11 as f32, m.m12 as f32, m.m21 as f32, m.m22 as f32, m.m31 as f32, m.m32 as f32)
}

/// Whether `point` is within `reach` of a line through these points.
fn near(line: &[Point], closed: bool, point: Point, reach: f64) -> bool {
    let close = (closed && line.len() > 1).then(|| [line[line.len() - 1], line[0]]);
    let distance = |a: Point, b: Point| {
        let d = b - a;
        let length2 = d.x * d.x + d.y * d.y;
        let t = if length2 > 0.0 { (((point.x - a.x) * d.x + (point.y - a.y) * d.y) / length2).clamp(0.0, 1.0) } else { 0.0 };
        point.distance(a + d * t)
    };
    line.windows(2).any(|s| distance(s[0], s[1]) <= reach) || close.is_some_and(|s| distance(s[0], s[1]) <= reach)
}

/// Whether `point` is inside the polygon (non-zero winding).
fn inside(polygon: &[Point], point: Point) -> bool {
    let mut winding = 0;
    for (i, a) in polygon.iter().enumerate() {
        let b = polygon[(i + 1) % polygon.len()];
        if (a.y <= point.y) != (b.y <= point.y) {
            let side = (b.x - a.x) * (point.y - a.y) - (point.x - a.x) * (b.y - a.y);
            if b.y > a.y && side > 0.0 {
                winding += 1;
            } else if b.y <= a.y && side < 0.0 {
                winding -= 1;
            }
        }
    }
    winding != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ink::settings::INK;
    use crate::ink::stroke::InkPoint;

    fn line_stroke(size: f64) -> ElementRef {
        let points = (0..=10).map(|i| InkPoint { x: f64::from(i) * 10.0, y: 0.0, pressure: 0.5 }).collect();
        Element::stroke(Stroke::from_points(INK, size, false, points), 1.0, Matrix::IDENTITY)
    }

    fn close(a: Rect, b: Rect) -> bool {
        a.position().distance(b.position()) < 0.05 && (a.width - b.width).abs() < 0.1 && (a.height - b.height).abs() < 0.1
    }

    #[test]
    fn strokes_have_round_ends_and_the_right_width() {
        let e = line_stroke(20.0);
        assert!(close(e.bounds, Rect::new(-10.0, -10.0, 120.0, 20.0)), "{:?}", e.bounds);
        assert!(e.hit_test(pt(50.0, 9.0), 0.0) && !e.hit_test(pt(50.0, 11.0), 0.0) && e.hit_test(pt(50.0, 12.0), 3.0));
        assert!(e.hit_test(pt(-8.0, 0.0), 0.0) && !e.hit_test(pt(-9.0, -9.0), 0.0));
    }

    #[test]
    fn a_single_point_is_a_dot() {
        let point = InkPoint { x: 5.0, y: 5.0, pressure: 0.5 };
        let e = Element::stroke(Stroke::from_points(INK, 8.0, false, vec![point]), 1.0, Matrix::IDENTITY);
        assert!(close(e.bounds, Rect::new(1.0, 1.0, 8.0, 8.0)), "{:?}", e.bounds);
        assert!(e.hit_test(pt(5.0, 5.0), 0.0));
    }

    #[test]
    fn moving_leaves_no_placement_but_turning_does() {
        let e = line_stroke(4.0);
        assert!(e.translate(pt(5.0, 5.0)).placement.is_identity());
        let turned = e.transform(&Matrix::rotation(PI / 2.0));
        assert!(!turned.placement.is_identity());
        assert!(close(turned.bounds, Rect::new(-2.0, -2.0, 4.0, 104.0)), "{:?}", turned.bounds);
    }

    #[test]
    fn rectangles_are_hollow() {
        let e = Element::shape(ShapeKind::Rectangle, pt(100.0, 50.0), pt(0.0, 0.0), INK, 4.0, Matrix::IDENTITY);
        assert!(e.hit_test(pt(0.0, 25.0), 0.0) && !e.hit_test(pt(50.0, 25.0), 6.0));
        assert!(close(e.bounds, Rect::new(-2.0, -2.0, 104.0, 54.0)));
    }

    #[test]
    fn flat_shapes_are_still_drawn() {
        let e = Element::shape(ShapeKind::Rectangle, pt(0.0, 0.0), pt(50.0, 0.0), INK, 4.0, Matrix::IDENTITY);
        let Kind::Shape(s) = &e.kind else { unreachable!() };
        assert!(s.path.is_some());
    }

    #[test]
    fn flipped_text_stays_readable() {
        let e = Element::text("Bonjour".into(), pt(100.0, 0.0), INK, 20.0, Matrix::IDENTITY);
        let flipped = e.transform(&Matrix::scale(-1.0, 1.0));
        assert!(flipped.placement.determinant() > 0.0);
        assert!(close(flipped.bounds, e.bounds.transform(&Matrix::scale(-1.0, 1.0))));
        assert!(flipped.placement.angle().abs() < 1e-9);
    }

    #[test]
    fn cropping_can_be_undone() {
        let picture = Picture::from_rgba(100, 50, vec![255; 100 * 50 * 4]).unwrap();
        let e = Element::image(picture, Rect::new(10.0, 10.0, 200.0, 100.0));
        let Kind::Image(image) = &e.kind else { unreachable!() };
        let cropped = image.with_frame(&e, Rect::new(60.0, 10.0, 100.0, 50.0));
        let Kind::Image(shown) = &cropped.kind else { unreachable!() };
        assert_eq!(shown.crop, Rect::new(0.25, 0.0, 0.5, 0.5));
        assert_eq!(shown.full_frame(cropped.frame), e.frame);
    }
}
