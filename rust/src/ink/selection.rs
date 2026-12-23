//! The frame around the selection, with its handles, and the transforms these make.

use std::f64::consts::PI;

use super::element::{Element, ElementRef};
use crate::geom::{Matrix, Point, Rect, pt};
use crate::paint::{Color, Painter, Pen, ellipse_path, lines_path, rounded_path};

/// A handle of the selection frame, named after its place on the frame before any rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
    Rotate,
    /// The ends of a line or arrow.
    Start,
    End,
}

impl Handle {
    const CORNERS: [Handle; 4] = [Handle::TopLeft, Handle::TopRight, Handle::BottomRight, Handle::BottomLeft];
    const EDGES: [Handle; 4] = [Handle::Top, Handle::Right, Handle::Bottom, Handle::Left];

    pub fn is_corner(self) -> bool {
        Handle::CORNERS.contains(&self)
    }

    /// Which side of the box a handle is on, horizontally and vertically: −1, 0 (middle) or 1.
    fn side(self) -> (f64, f64) {
        match self {
            Handle::TopLeft => (-1.0, -1.0),
            Handle::Top => (0.0, -1.0),
            Handle::TopRight => (1.0, -1.0),
            Handle::Right => (1.0, 0.0),
            Handle::BottomRight => (1.0, 1.0),
            Handle::Bottom => (0.0, 1.0),
            Handle::BottomLeft => (-1.0, 1.0),
            Handle::Left => (-1.0, 0.0),
            Handle::Rotate | Handle::Start | Handle::End => (0.0, 0.0),
        }
    }
}

/// On-screen sizes.
const HANDLE_SIZE: f64 = 9.0;
const ROTATE_DISTANCE: f64 = 26.0;
const MIN_SIDE_HANDLES_LENGTH: f64 = 36.0;
const LINE_WIDTH: f64 = 1.25;
/// How far the frame and its handles reach outside of the selection.
pub const REACH: f64 = ROTATE_DISTANCE + HANDLE_SIZE;

/// The frame around the selection: a single element's own box, turned and scaled with it, or the box
/// around several elements.
#[derive(Clone, Copy, Debug)]
pub struct SelectionFrame {
    /// The frame in its own coordinates.
    pub rect: Rect,
    /// Maps the frame's coordinates to the board.
    pub to_board: Matrix,
    /// Whether the sides have handles, to stretch in one direction.
    pub sides: bool,
}

fn at(rect: Rect, side: (f64, f64)) -> Point {
    let c = rect.center();
    pt(c.x + side.0 * rect.width / 2.0, c.y + side.1 * rect.height / 2.0)
}

impl SelectionFrame {
    /// The frame of these elements: its own for a single one, else the box around them all.
    pub fn of(elements: &[ElementRef]) -> Option<SelectionFrame> {
        match elements {
            [single] => Some(SelectionFrame { sides: single.can_stretch(), ..SelectionFrame::around(single) }),
            _ => Rect::union_all(elements.iter().map(|e| e.bounds)).map(|rect| SelectionFrame {
                rect,
                to_board: Matrix::IDENTITY,
                sides: false,
            }),
        }
    }

    /// An element's own box, without side handles.
    pub fn around(element: &Element) -> SelectionFrame {
        SelectionFrame { rect: element.frame, to_board: element.placement, sides: false }
    }

    /// The same frame, with `transform` (board coordinates) applied.
    pub fn transform(self, transform: &Matrix) -> SelectionFrame {
        SelectionFrame { to_board: self.to_board * *transform, ..self }
    }

    fn on_board(&self, x: f64, y: f64) -> Point {
        at(self.rect, (x, y)).transform(&self.to_board)
    }

    /// The handles shown at this zoom, with their place on the board.
    pub fn handles(&self, zoom: f64, rotate: bool) -> Vec<(Handle, Point)> {
        let place = |h: Handle| (h, self.on_board(h.side().0, h.side().1));
        let mut handles = Vec::with_capacity(9);
        if rotate {
            handles.push((Handle::Rotate, self.rotate_position(zoom)));
        }
        handles.extend(Handle::CORNERS.map(place));
        if self.sides {
            // Side handles on a small frame would cover the corners.
            let width = self.on_board(-1.0, 0.0).distance(self.on_board(1.0, 0.0)) * zoom;
            let height = self.on_board(0.0, -1.0).distance(self.on_board(0.0, 1.0)) * zoom;
            let fits = |h: &Handle| (if h.side().0 == 0.0 { width } else { height }) >= MIN_SIDE_HANDLES_LENGTH;
            handles.extend(Handle::EDGES.into_iter().filter(fits).map(place));
        }
        handles
    }

    /// The handle under `point` (board coordinates), if any.
    pub fn handle_at(&self, point: Point, zoom: f64, rotate: bool) -> Option<Handle> {
        self.handles(zoom, rotate).into_iter().find(|(_, p)| grabs(*p, point, zoom)).map(|(h, _)| h)
    }

    pub fn contains(&self, point: Point) -> bool {
        self.to_board.invert().is_some_and(|m| self.rect.contains(point.transform(&m)))
    }

    /// Above the top side, whichever way the frame is turned.
    fn rotate_position(&self, zoom: f64) -> Point {
        let up = pt(-self.to_board.m21, -self.to_board.m22);
        let length = up.length();
        let up = if length > 1e-12 { up / length } else { pt(0.0, -1.0) };
        self.on_board(0.0, -1.0) + up * (ROTATE_DISTANCE / zoom)
    }

    /// The transform made by dragging `handle` to `pointer` (board coordinates): a scale along the frame's
    /// sides, keeping the opposite side or corner in place. The frame shrinks to `min_size` board units at least.
    pub fn resize(&self, handle: Handle, pointer: Point, proportional: bool, min_size: f64) -> Matrix {
        let Some(to_box) = self.to_board.invert() else { return Matrix::IDENTITY };
        let (hx, hy) = handle.side();
        let anchor = at(self.rect, (-hx, -hy));
        let p = pointer.transform(&to_box) - anchor;
        let min = min_size / self.to_board.mean_scale().max(1e-12);
        let (mut sx, mut sy) = (1.0, 1.0);
        if hx != 0.0 && self.rect.width > 1e-9 {
            sx = (p.x * hx).max(min) / self.rect.width;
        }
        if hy != 0.0 && self.rect.height > 1e-9 {
            sy = (p.y * hy).max(min) / self.rect.height;
        }
        if proportional && hx != 0.0 && hy != 0.0 {
            // The pointer projected on the diagonal.
            let diagonal = at(self.rect, (hx, hy)) - anchor;
            let length2 = diagonal.x * diagonal.x + diagonal.y * diagonal.y;
            if length2 > 1e-18 {
                let s = (p.x * diagonal.x + p.y * diagonal.y) / length2;
                sx = s.max(min / self.rect.width.max(self.rect.height));
                sy = sx;
            }
        }
        to_box * Matrix::scale(sx, sy).around(anchor) * self.to_board
    }

    /// The rotation around the frame's center made by dragging the rotation handle between two board points;
    /// `snap` stops the frame at every 15°.
    pub fn rotate(&self, from: Point, to: Point, snap: bool) -> Matrix {
        const STEP: f64 = PI / 12.0;
        let c = self.on_board(0.0, 0.0);
        let mut turn = (to.y - c.y).atan2(to.x - c.x) - (from.y - c.y).atan2(from.x - c.x);
        if snap {
            let angle = self.to_board.angle();
            turn = ((angle + turn) / STEP).round() * STEP - angle;
        }
        Matrix::rotation(turn).around(c)
    }

    /// The mirror image across the frame's middle, along its own sides: left and right, or top and bottom.
    pub fn flip(&self, horizontal: bool) -> Matrix {
        let Some(to_box) = self.to_board.invert() else { return Matrix::IDENTITY };
        let mirror = if horizontal { Matrix::scale(-1.0, 1.0) } else { Matrix::scale(1.0, -1.0) };
        to_box * mirror.around(self.rect.center()) * self.to_board
    }

    /// Draws the outline alone; `view` maps the board to the window.
    pub fn render_outline(&self, painter: &mut Painter, view: &Matrix, zoom: f64, color: Color, dashed: bool) {
        let pen = Pen { dash: dashed.then_some((4.0, 3.0)), ..Pen::new(color, LINE_WIDTH / zoom) };
        let corners = self.rect.corners().map(|p| p.transform(&self.to_board));
        if let Some(path) = lines_path(&corners, true) {
            painter.stroke(&path, view, pen);
        }
    }

    /// The frame, its handles and the rotation handle, at a constant on-screen size.
    pub fn render(&self, painter: &mut Painter, view: &Matrix, zoom: f64, accent: Color, rotate: bool) {
        self.render_outline(painter, view, zoom, accent, false);
        for (handle, position) in self.handles(zoom, rotate) {
            if handle == Handle::Rotate {
                painter.line(self.on_board(0.0, -1.0), position, view, Pen::new(accent, LINE_WIDTH / zoom));
            }
            render_handle(painter, position, view, zoom, accent, handle == Handle::Rotate);
        }
    }
}

/// A handle at a constant on-screen size: a square, or a round one.
pub fn render_handle(painter: &mut Painter, position: Point, view: &Matrix, zoom: f64, accent: Color, round: bool) {
    let half = HANDLE_SIZE / 2.0 / zoom;
    let rect = Rect::new(position.x - half, position.y - half, half * 2.0, half * 2.0);
    let path = if round { ellipse_path(rect) } else { rounded_path(rect, 1.5 / zoom) };
    if let Some(path) = path {
        painter.fill(&path, view, Color::WHITE);
        painter.stroke(&path, view, Pen::new(accent, LINE_WIDTH / zoom));
    }
}

/// Whether a handle drawn at `handle` is under `point` (board coordinates).
pub fn grabs(handle: Point, point: Point, zoom: f64) -> bool {
    let reach = (HANDLE_SIZE / 2.0 + 3.0) / zoom;
    (point.x - handle.x).abs() <= reach && (point.y - handle.y).abs() <= reach
}

/// `rect` with the sides of `handle` moved to `point` (same coordinates), staying within `limits` and at least
/// `min` wide and high.
pub fn move_sides(rect: Rect, handle: Handle, point: Point, limits: Rect, min: f64) -> Rect {
    let (hx, hy) = handle.side();
    let (mut left, mut top, mut right, mut bottom) = (rect.x, rect.y, rect.right(), rect.bottom());
    if hx < 0.0 {
        left = point.x.min(right - min).max(limits.x);
    } else if hx > 0.0 {
        right = point.x.max(left + min).min(limits.right());
    }
    if hy < 0.0 {
        top = point.y.min(bottom - min).max(limits.y);
    } else if hy > 0.0 {
        bottom = point.y.max(top + min).min(limits.bottom());
    }
    Rect::from_points(pt(left, top), pt(right, bottom))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: SelectionFrame =
        SelectionFrame { rect: Rect::new(0.0, 0.0, 100.0, 50.0), to_board: Matrix::IDENTITY, sides: true };

    #[test]
    fn a_corner_keeps_the_opposite_one_in_place() {
        let m = FRAME.resize(Handle::BottomRight, pt(200.0, 50.0), false, 1.0);
        assert_eq!(FRAME.rect.transform(&m), Rect::new(0.0, 0.0, 200.0, 50.0));
        let m = FRAME.resize(Handle::TopLeft, pt(-100.0, -50.0), true, 1.0);
        assert_eq!(FRAME.rect.transform(&m), Rect::new(-100.0, -50.0, 200.0, 100.0));
    }

    #[test]
    fn resizing_never_turns_inside_out() {
        let m = FRAME.resize(Handle::Right, pt(-500.0, 0.0), false, 8.0);
        assert!((FRAME.rect.transform(&m).width - 8.0).abs() < 1e-9);
    }

    #[test]
    fn rotation_snaps() {
        let c = FRAME.rect.center();
        let m = FRAME.rotate(c + pt(0.0, -50.0), c + pt(48.0, 5.0), true);
        assert!((m.angle() - PI / 2.0).abs() < 1e-9);
    }

    #[test]
    fn flipping_twice_changes_nothing() {
        let frame = FRAME.transform(&Matrix::rotation(0.4));
        let m = frame.flip(true) * frame.flip(true);
        assert!(pt(3.0, 4.0).transform(&m).distance(pt(3.0, 4.0)) < 1e-9);
    }
}
