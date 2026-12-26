//! Line icons, written as SVG path data on a 24×24 grid.

use std::f64::consts::PI;

use tiny_skia::{Path, PathBuilder};

use crate::geom::{Point, pt};

/// Reads the commands icons use: M, L, H, V, A and Z, all absolute.
pub fn parse(data: &str) -> Option<Path> {
    let mut path = PathBuilder::new();
    let mut tokens = data.split_whitespace().peekable();
    let (mut command, mut at) = (' ', Point::ZERO);
    while let Some(token) = tokens.peek() {
        let mut first = None;
        if let Some(letter) = token.chars().next().filter(char::is_ascii_alphabetic) {
            command = letter;
            // The first number may be stuck to the letter.
            first = Some(&token[1..]).filter(|rest| !rest.is_empty());
            tokens.next();
        }
        let mut number = || first.take().or_else(|| tokens.next())?.parse::<f64>().ok();
        match command {
            'M' => {
                at = pt(number()?, number()?);
                path.move_to(at.x as f32, at.y as f32);
                // More points after a move are lines.
                command = 'L';
                continue;
            }
            'L' => at = pt(number()?, number()?),
            'H' => at.x = number()?,
            'V' => at.y = number()?,
            'A' => {
                let radii = pt(number()?, number()?);
                number()?;
                let (large, sweep) = (number()? != 0.0, number()? != 0.0);
                let to = pt(number()?, number()?);
                arc(&mut path, at, to, radii, large, sweep);
                at = to;
            }
            'Z' => {
                path.close();
                continue;
            }
            _ => return None,
        }
        path.line_to(at.x as f32, at.y as f32);
    }
    path.finish()
}

/// An arc of an upright ellipse, as short lines.
fn arc(path: &mut PathBuilder, from: Point, to: Point, radii: Point, large: bool, sweep: bool) {
    // On a circle of radius 1.
    let (a, b) = (pt(from.x / radii.x, from.y / radii.y), pt(to.x / radii.x, to.y / radii.y));
    let half = (b - a) / 2.0;
    let length = half.length().min(1.0);
    if length == 0.0 {
        return;
    }
    let side = if large == sweep { -1.0 } else { 1.0 };
    let center = a + half + pt(-half.y, half.x) / half.length() * ((1.0 - length * length).sqrt() * side);
    let angle = |p: Point| (p.y - center.y).atan2(p.x - center.x);
    let (start, mut turn) = (angle(a), angle(b) - angle(a));
    if sweep && turn < 0.0 {
        turn += 2.0 * PI;
    } else if !sweep && turn > 0.0 {
        turn -= 2.0 * PI;
    }
    const STEPS: u32 = 24;
    for i in 1..=STEPS {
        let (sin, cos) = (start + turn * f64::from(i) / f64::from(STEPS)).sin_cos();
        path.line_to(((center.x + cos) * radii.x) as f32, ((center.y + sin) * radii.y) as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcs_turn_the_right_way() {
        // An ellipse in two halves, as drawn on its button.
        let bounds = parse("M3 12 A9 7 0 1 0 21 12 A9 7 0 1 0 3 12 Z").unwrap().bounds();
        for (value, expected) in [(bounds.left(), 3.0), (bounds.right(), 21.0), (bounds.top(), 5.0), (bounds.bottom(), 19.0)] {
            assert!((value - expected).abs() < 0.1, "{bounds:?}");
        }
        // The arrow of the undo button: its loop is on the right.
        let bounds = parse("M4 9 H14 A5.5 5.5 0 0 1 14 20 H11").unwrap().bounds();
        assert!((bounds.right() - 19.5).abs() < 0.1, "{bounds:?}");
        // The moon: its large arc is on the left, its small one hollows it.
        let bounds = parse("M20 14 A8 8 0 1 1 10 4 A6 6 0 0 0 20 14 Z").unwrap().bounds();
        assert!(bounds.left() < 6.0 && bounds.bottom() > 18.0, "{bounds:?}");
    }

    #[test]
    fn bad_data_is_refused() {
        assert!(parse("M1 2 Q3 4 5 6").is_none());
        assert!(parse("L").is_none());
    }
}
