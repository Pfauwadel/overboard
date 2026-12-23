//! Points, rectangles and matrices, in `f64`: boards are infinite.

use std::ops::{Add, Div, Mul, Sub};

/// A point, or a vector between two points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

pub type Vector = Point;

pub const fn pt(x: f64, y: f64) -> Point {
    Point { x, y }
}

impl Point {
    pub const ZERO: Point = pt(0.0, 0.0);

    pub fn length(self) -> f64 {
        self.x.hypot(self.y)
    }

    pub fn distance(self, other: Point) -> f64 {
        (self - other).length()
    }

    pub fn transform(self, m: &Matrix) -> Point {
        pt(self.x * m.m11 + self.y * m.m21 + m.m31, self.x * m.m12 + self.y * m.m22 + m.m32)
    }

    pub fn lerp(self, to: Point, t: f64) -> Point {
        self + (to - self) * t
    }
}

impl Add for Point {
    type Output = Point;
    fn add(self, o: Point) -> Point {
        pt(self.x + o.x, self.y + o.y)
    }
}

impl Sub for Point {
    type Output = Point;
    fn sub(self, o: Point) -> Point {
        pt(self.x - o.x, self.y - o.y)
    }
}

impl Mul<f64> for Point {
    type Output = Point;
    fn mul(self, k: f64) -> Point {
        pt(self.x * k, self.y * k)
    }
}

impl Div<f64> for Point {
    type Output = Point;
    fn div(self, k: f64) -> Point {
        pt(self.x / k, self.y / k)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

/// An axis-aligned rectangle; its width and height are never negative.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { x, y, width, height }
    }

    pub fn from_points(a: Point, b: Point) -> Rect {
        Rect::new(a.x.min(b.x), a.y.min(b.y), (a.x - b.x).abs(), (a.y - b.y).abs())
    }

    pub fn from_size(size: Size) -> Rect {
        Rect::new(0.0, 0.0, size.width, size.height)
    }

    /// The smallest rectangle around these points.
    pub fn around(points: impl IntoIterator<Item = Point>) -> Option<Rect> {
        let mut points = points.into_iter();
        let first = points.next()?;
        let (mut min, mut max) = (first, first);
        for p in points {
            min = pt(min.x.min(p.x), min.y.min(p.y));
            max = pt(max.x.max(p.x), max.y.max(p.y));
        }
        Some(Rect::from_points(min, max))
    }

    /// The smallest rectangle around all of these.
    pub fn union_all(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
        rects.into_iter().reduce(Rect::union)
    }

    pub fn right(&self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.height
    }

    pub fn position(&self) -> Point {
        pt(self.x, self.y)
    }

    pub fn center(&self) -> Point {
        pt(self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    pub fn corners(&self) -> [Point; 4] {
        [
            pt(self.x, self.y),
            pt(self.right(), self.y),
            pt(self.right(), self.bottom()),
            pt(self.x, self.bottom()),
        ]
    }

    pub fn union(self, o: Rect) -> Rect {
        Rect::from_points(
            pt(self.x.min(o.x), self.y.min(o.y)),
            pt(self.right().max(o.right()), self.bottom().max(o.bottom())),
        )
    }

    pub fn inflate(self, by: f64) -> Rect {
        Rect::new(
            self.x - by,
            self.y - by,
            (self.width + by * 2.0).max(0.0),
            (self.height + by * 2.0).max(0.0),
        )
    }

    pub fn translate(self, by: Vector) -> Rect {
        Rect::new(self.x + by.x, self.y + by.y, self.width, self.height)
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
    }

    pub fn contains_rect(&self, o: &Rect) -> bool {
        o.x >= self.x && o.y >= self.y && o.right() <= self.right() && o.bottom() <= self.bottom()
    }

    /// Whether they touch, edges included: straight lines have an empty box.
    pub fn intersects(&self, o: &Rect) -> bool {
        o.x <= self.right() && self.x <= o.right() && o.y <= self.bottom() && self.y <= o.bottom()
    }

    /// The box around this rectangle once transformed.
    pub fn transform(&self, m: &Matrix) -> Rect {
        Rect::around(self.corners().map(|p| p.transform(m))).unwrap_or_default()
    }
}

/// An affine transform for row vectors: `a * b` applies `a`, then `b`. Its six numbers are those of .overboard files.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub m11: f64,
    pub m12: f64,
    pub m21: f64,
    pub m22: f64,
    pub m31: f64,
    pub m32: f64,
}

impl Default for Matrix {
    fn default() -> Self {
        Matrix::IDENTITY
    }
}

impl Matrix {
    pub const IDENTITY: Matrix = Matrix::new(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);

    pub const fn new(m11: f64, m12: f64, m21: f64, m22: f64, m31: f64, m32: f64) -> Matrix {
        Matrix { m11, m12, m21, m22, m31, m32 }
    }

    pub const fn translation(by: Vector) -> Matrix {
        Matrix::new(1.0, 0.0, 0.0, 1.0, by.x, by.y)
    }

    pub const fn scale(x: f64, y: f64) -> Matrix {
        Matrix::new(x, 0.0, 0.0, y, 0.0, 0.0)
    }

    pub fn rotation(angle: f64) -> Matrix {
        let (sin, cos) = angle.sin_cos();
        Matrix::new(cos, sin, -sin, cos, 0.0, 0.0)
    }

    /// `self`, with `center` as its fixed point rather than the origin.
    pub fn around(self, center: Point) -> Matrix {
        Matrix::translation(center * -1.0) * self * Matrix::translation(center)
    }

    pub fn is_identity(&self) -> bool {
        *self == Matrix::IDENTITY
    }

    pub fn is_translation(&self) -> bool {
        self.m11 == 1.0 && self.m12 == 0.0 && self.m21 == 0.0 && self.m22 == 1.0
    }

    pub fn offset(&self) -> Vector {
        pt(self.m31, self.m32)
    }

    pub fn determinant(&self) -> f64 {
        self.m11 * self.m22 - self.m12 * self.m21
    }

    /// How much lengths are enlarged, on average.
    pub fn mean_scale(&self) -> f64 {
        self.determinant().abs().sqrt()
    }

    /// Direction of the transformed horizontal axis, in radians.
    pub fn angle(&self) -> f64 {
        self.m12.atan2(self.m11)
    }

    pub fn invert(&self) -> Option<Matrix> {
        let d = self.determinant();
        if d == 0.0 || !d.is_finite() {
            return None;
        }
        Some(Matrix::new(
            self.m22 / d,
            -self.m12 / d,
            -self.m21 / d,
            self.m11 / d,
            (self.m21 * self.m32 - self.m31 * self.m22) / d,
            (self.m31 * self.m12 - self.m11 * self.m32) / d,
        ))
    }
}

impl Mul for Matrix {
    type Output = Matrix;
    fn mul(self, b: Matrix) -> Matrix {
        let a = self;
        Matrix::new(
            a.m11 * b.m11 + a.m12 * b.m21,
            a.m11 * b.m12 + a.m12 * b.m22,
            a.m21 * b.m11 + a.m22 * b.m21,
            a.m21 * b.m12 + a.m22 * b.m22,
            a.m31 * b.m11 + a.m32 * b.m21 + b.m31,
            a.m31 * b.m12 + a.m32 * b.m22 + b.m32,
        )
    }
}

/// A rectangle of pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl PixelRect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> PixelRect {
        PixelRect { x, y, width, height }
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub fn right(&self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.y + self.height
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn intersection(self, o: PixelRect) -> PixelRect {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        PixelRect::new(x, y, (self.right().min(o.right()) - x).max(0), (self.bottom().min(o.bottom()) - y).max(0))
    }

    pub fn union(self, o: PixelRect) -> PixelRect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        PixelRect::new(x, y, self.right().max(o.right()) - x, self.bottom().max(o.bottom()) - y)
    }

    pub fn area(&self) -> i64 {
        i64::from(self.width) * i64::from(self.height)
    }

    /// The pixels covered by `rect`, at `scale` pixels per unit.
    pub fn covering(rect: Rect, scale: f64) -> PixelRect {
        // Saturating casts, kept far enough from the limits for sums to stay in range.
        let px = |v: f64| v.clamp(-1e8, 1e8) as i32;
        let (x, y) = (px((rect.x * scale).floor()), px((rect.y * scale).floor()));
        PixelRect::new(x, y, px((rect.right() * scale).ceil()) - x, px((rect.bottom() * scale).ceil()) - y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrices_apply_left_to_right() {
        let m = Matrix::scale(2.0, 3.0) * Matrix::translation(pt(10.0, 20.0));
        assert_eq!(pt(1.0, 1.0).transform(&m), pt(12.0, 23.0));
    }

    #[test]
    fn inverse_undoes() {
        let m = Matrix::rotation(0.7) * Matrix::scale(2.0, -0.5) * Matrix::translation(pt(5.0, -8.0));
        let p = pt(3.0, 4.0);
        assert!(p.transform(&m).transform(&m.invert().unwrap()).distance(p) < 1e-9);
        assert!(Matrix::scale(0.0, 1.0).invert().is_none());
    }

    #[test]
    fn pixels_cover_the_whole_rect() {
        assert_eq!(PixelRect::covering(Rect::new(0.4, -0.2, 1.0, 1.0), 2.0), PixelRect::new(0, -1, 3, 3));
    }
}
