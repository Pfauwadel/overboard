//! Draws a board with one of everything to a PNG: `cargo run --example tour -- picture.png`. Also gives drawing times.

use std::time::{Duration, Instant};

use overboard::geom::{Matrix, Rect, pt};
use overboard::ink::canvas::{Button, Canvas};
use overboard::ink::element::{Element, ShapeKind};
use overboard::ink::settings::{INK, PALETTE, Tool, ToolSettings};
use overboard::ink::stroke::Stroke;
use overboard::keys::Modifiers;
use overboard::paint::{Picture, encode_png};
use overboard::ui::hud::Part;
use overboard::ui::toolbar::Toolbar;
use overboard::ui::view::{Background, View};

fn main() {
    let path = std::env::args().nth(1).unwrap_or("tour.png".into());
    let dark = std::env::args().any(|a| a == "dark");
    let scale: f64 = std::env::var("SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let mut view = View::new(Canvas::new(true), Toolbar::new(None, &[]), Background::Paper { dark, grid: true });
    view.canvas.set_dark(dark);
    view.resize((1280.0 * scale) as u32, (800.0 * scale) as u32, scale);

    let mut settings = ToolSettings::default();
    let wave = |y: f64, pen: bool, size: f64, color| {
        let mut stroke = Stroke::new(color, size, pen, 0.4);
        for i in 0..160 {
            let t = f64::from(i) / 160.0;
            stroke.add(pt(180.0 + t * 380.0, y + (t * 14.0).sin() * 30.0), 0.5 + 0.5 * (t * 9.0).sin());
        }
        stroke
    };
    let id = Matrix::IDENTITY;
    let photo = Picture::from_rgba(320, 200, (0..200u32).flat_map(|y| (0..320u32).flat_map(move |x| {
        let c = if (x / 20 + y / 20) % 2 == 0 { 220 } else { 90 };
        [c, (x * 255 / 320) as u8, (y * 255 / 200) as u8, 255]
    })).collect()).unwrap();
    let turned = Matrix::rotation(0.2).around(pt(900.0, 250.0));
    view.canvas.add(vec![
        Element::stroke(wave(120.0, false, 4.0, PALETTE[0]), 1.0, id),
        Element::stroke(wave(230.0, true, 12.0, PALETTE[1]), 1.0, id),
        Element::text("Voilà un texte à surligner 😀".into(), pt(190.0, 320.0), INK, 26.0, id),
        Element::stroke(wave(340.0, false, 24.0, PALETTE[3]), 0.4, id),
        Element::shape(ShapeKind::Arrow, pt(200.0, 450.0), pt(380.0, 560.0), PALETTE[2], 5.0, id),
        Element::shape(ShapeKind::Ellipse, pt(420.0, 440.0), pt(580.0, 560.0), PALETTE[0], 4.0, id),
        Element::image(photo, Rect::new(740.0, 150.0, 320.0, 200.0)).transform(&turned),
        Element::text("Tourné,\nsur deux lignes".into(), pt(760.0, 430.0), PALETTE[1], 32.0, Matrix::rotation(-0.15).around(pt(760.0, 430.0))),
    ]);
    settings.tool = Tool::Select;
    let none = Modifiers::default();
    view.pointer_pressed(pt(900.0, 250.0), Button::Left, none, 1, None, &mut settings);
    view.pointer_released(pt(900.0, 250.0), Button::Left, none, &settings);
    view.pointer_moved(pt(80.0, 190.0), none, None, &settings);
    view.hud.show(Duration::from_secs(4), &[Part::Key("Espace + glisser"), Part::Text("déplacer"), Part::Key("Ctrl+0"), Part::Text("tout voir")]);
    view.draw(Instant::now(), &settings);

    let start = Instant::now();
    for _ in 0..10 {
        view.invalidate();
        view.draw(start + Duration::from_secs(1), &settings);
    }
    println!("tout redessiner : {:.1} ms", start.elapsed().as_secs_f64() * 100.0);
    std::fs::write(path, encode_png(view.pixels())).unwrap();
}
