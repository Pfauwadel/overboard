//! Freehand strokes: smoothing of the input, and the outline that gives them their width.

use tiny_skia::{Path, PathBuilder};

use crate::geom::{Point, Vector, pt};
use crate::paint::Color;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkPoint {
    pub x: f64,
    pub y: f64,
    pub pressure: f64,
}

impl InkPoint {
    pub fn position(&self) -> Point {
        pt(self.x, self.y)
    }

    pub fn at(self, p: Point) -> InkPoint {
        InkPoint { x: p.x, y: p.y, ..self }
    }
}

/// How far each new point lags behind the raw input (0 = none, 1 = never moves).
const STREAMLINE: f64 = 0.45;
const PRESSURE_SMOOTHING: f64 = 0.6;

/// A freehand stroke. Input points are smoothed as they are added.
#[derive(Clone, Debug)]
pub struct Stroke {
    pub color: Color,
    pub size: f64,
    /// Pen input varies the width with pressure; mouse strokes keep a constant width.
    pub uses_pressure: bool,
    pub points: Vec<InkPoint>,
    /// Minimum distance between two points, in the same units as the points.
    precision: f64,
}

impl Stroke {
    pub fn new(color: Color, size: f64, uses_pressure: bool, precision: f64) -> Stroke {
        Stroke { color, size, uses_pressure, points: Vec::new(), precision }
    }

    /// A stroke whose points are already smoothed, as read from a file.
    pub fn from_points(color: Color, size: f64, uses_pressure: bool, points: Vec<InkPoint>) -> Stroke {
        Stroke { points, ..Stroke::new(color, size, uses_pressure, 0.4) }
    }

    pub fn add(&mut self, position: Point, pressure: f64) {
        let pressure = if self.uses_pressure { pressure } else { 0.5 };
        let Some(last) = self.points.last() else {
            self.points.push(InkPoint { x: position.x, y: position.y, pressure });
            return;
        };
        let x = last.x + (position.x - last.x) * (1.0 - STREAMLINE);
        let y = last.y + (position.y - last.y) * (1.0 - STREAMLINE);
        let pressure = last.pressure + (pressure - last.pressure) * (1.0 - PRESSURE_SMOOTHING);
        if (x - last.x).abs() + (y - last.y).abs() < self.precision {
            return;
        }
        self.points.push(InkPoint { x, y, pressure });
    }

    /// Snaps the end of the stroke to where the pointer was released.
    pub fn finish(&mut self, position: Point) {
        let Some(last) = self.points.last() else { return };
        if (position.x - last.x).abs() + (position.y - last.y).abs() >= self.precision {
            self.points.push(last.at(position));
        }
    }

    fn radius(&self, pressure: f64) -> f64 {
        let factor = if self.uses_pressure { (0.25 + 1.5 * pressure).clamp(0.25, 1.75) } else { 1.0 };
        // Never thinner than half a unit, unless the stroke itself is that thin (drawn zoomed in).
        (self.size * factor / 2.0).max((self.size / 2.0).min(0.5))
    }

    /// Turns the stroke into a filled outline: an offset curve on each side of the points, joined by round
    /// caps. Filling an outline (rather than stroking a line) is what allows the width to follow pen pressure.
    pub fn outline(&self) -> Outline {
        let mut out = Outline::default();
        let n = self.points.len();
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else { return out };
        if n == 1 {
            let r = self.radius(first.pressure);
            let center = first.position();
            out.move_to(center + pt(r, 0.0));
            out.arc(center, pt(r, 0.0), 2.0);
            return out;
        }

        let mut left = Vec::with_capacity(n);
        let mut right = Vec::with_capacity(n);
        let mut normal = Vector::ZERO;
        for i in 0..n {
            let d = self.points[(i + 1).min(n - 1)].position() - self.points[i.saturating_sub(1)].position();
            let length = d.length();
            // Keep the previous normal when the direction is undefined.
            if length > 1e-6 {
                normal = pt(-d.y, d.x) / length;
            }
            let side = normal * self.radius(self.points[i].pressure);
            left.push(self.points[i].position() + side);
            right.push(self.points[i].position() - side);
        }

        out.move_to(left[0]);
        out.curve_through(&left);
        out.arc(last.position(), left[n - 1] - last.position(), -1.0);
        right.reverse();
        out.curve_through(&right);
        out.arc(first.position(), right[n - 1] - first.position(), -1.0);
        out
    }
}

/// A closed outline, both as a path to fill and as the polygon used for hit tests.
#[derive(Default)]
pub struct Outline {
    path: PathBuilder,
    pub polygon: Vec<Point>,
}

impl Outline {
    pub fn into_parts(mut self) -> (Option<Path>, Vec<Point>) {
        if !self.path.is_empty() {
            self.path.close();
        }
        (self.path.finish(), self.polygon)
    }

    fn move_to(&mut self, p: Point) {
        self.path.move_to(p.x as f32, p.y as f32);
        self.polygon.push(p);
    }

    fn line_to(&mut self, p: Point) {
        self.path.line_to(p.x as f32, p.y as f32);
        self.polygon.push(p);
    }

    /// Quadratic curves through the midpoints: smooth, and passes near every point.
    fn curve_through(&mut self, points: &[Point]) {
        for pair in points[1..].windows(2) {
            let (control, mid) = (pair[0], (pair[0] + pair[1]) * 0.5);
            let start = self.polygon[self.polygon.len() - 1];
            self.path.quad_to(control.x as f32, control.y as f32, mid.x as f32, mid.y as f32);
            for t in [1.0 / 3.0, 2.0 / 3.0, 1.0] {
                self.polygon.push(start.lerp(control, t).lerp(control.lerp(mid, t), t));
            }
        }
        self.line_to(points[points.len() - 1]);
    }

    /// Turns around `center` from `center + from`, for `half_turns` × 180°.
    fn arc(&mut self, center: Point, from: Vector, half_turns: f64) {
        let quarters = (half_turns.abs() * 2.0).round() as usize;
        let step = half_turns * std::f64::consts::PI / quarters as f64;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let at = |angle: f64| {
            let (sin, cos) = angle.sin_cos();
            pt(from.x * cos - from.y * sin, from.x * sin + from.y * cos)
        };
        for i in 0..quarters {
            let (a, b) = (at(step * i as f64), at(step * (i + 1) as f64));
            let (c1, c2) = (center + a + pt(-a.y, a.x) * k, center + b - pt(-b.y, b.x) * k);
            let end = center + b;
            self.path.cubic_to(c1.x as f32, c1.y as f32, c2.x as f32, c2.y as f32, end.x as f32, end.y as f32);
            self.polygon.extend((1..=4).map(|j| center + at(step * (i as f64 + f64::from(j) / 4.0))));
        }
    }
}
