//! Everything a window shows and reacts to, without the window itself: background, canvas, toolbar, help, questions.
//!
//! The picture is kept between frames, and only the parts that changed are drawn again, on every core.

use std::time::Instant;

use rayon::prelude::*;
use tiny_skia::Pixmap;

use super::dialog::SaveChangesDialog;
use super::hud::Hud;
use super::toolbar::Toolbar;
use super::Action;
use crate::geom::{Matrix, PixelRect, Point, Rect, Size, pt};
use crate::ink::canvas::{Button, Canvas, Damage};
use crate::ink::cursor::CursorShape;
use crate::ink::settings::ToolSettings;
use crate::keys::Modifiers;
use crate::paint::{Color, Painter, Pen};

/// What is behind the drawing.
#[derive(Clone, Copy, PartialEq)]
pub enum Background {
    /// The screen. Nearly invisible rather than fully: the window has to receive clicks everywhere.
    Screen,
    /// The board's paper: light or dark, with a grid that follows the view.
    Paper { dark: bool, grid: bool },
}

pub fn paper(dark: bool) -> Color {
    if dark { Color::rgb(0x1c, 0x1c, 0x1f) } else { Color::rgb(0xfa, 0xfa, 0xfa) }
}

pub struct View {
    pub canvas: Canvas,
    pub toolbar: Toolbar,
    pub hud: Hud,
    pub dialog: Option<SaveChangesDialog>,
    background: Background,
    size: Size,
    scale: f64,
    pixels: Pixmap,
    damage: Damage,
    drawn_toolbar: Option<Rect>,
    toolbar_changed: bool,
    drawn_hud: Option<Rect>,
    drawn_dialog: bool,
    dialog_changed: bool,
}

impl View {
    pub fn new(canvas: Canvas, toolbar: Toolbar, background: Background) -> View {
        View {
            canvas,
            toolbar,
            hud: Hud::default(),
            dialog: None,
            background,
            size: Size::default(),
            scale: 1.0,
            pixels: Pixmap::new(1, 1).expect("one pixel"),
            damage: Damage::default(),
            drawn_toolbar: None,
            toolbar_changed: true,
            drawn_hud: None,
            drawn_dialog: false,
            dialog_changed: false,
        }
    }

    /// The last picture drawn.
    pub fn pixels(&self) -> &Pixmap {
        &self.pixels
    }

    /// `width` and `height` in pixels.
    pub fn resize(&mut self, width: u32, height: u32, scale: f64) {
        if (width, height, scale) == (self.pixels.width(), self.pixels.height(), self.scale) {
            return;
        }
        let Some(pixels) = Pixmap::new(width, height) else { return };
        self.pixels = pixels;
        self.scale = scale;
        self.size = Size { width: f64::from(width) / scale, height: f64::from(height) / scale };
        self.canvas.resize(self.size, scale);
        self.toolbar.resize(self.size);
        self.damage.all();
    }

    pub fn background(&self) -> Background {
        self.background
    }

    pub fn set_background(&mut self, background: Background) {
        self.background = background;
        self.damage.all();
    }

    /// Draws everything again.
    pub fn invalidate(&mut self) {
        self.damage.all();
    }

    // Input, in window units

    pub fn pointer_pressed(
        &mut self,
        position: Point,
        button: Button,
        modifiers: Modifiers,
        clicks: u32,
        pressure: Option<f64>,
        settings: &mut ToolSettings,
    ) {
        if let Some(dialog) = &mut self.dialog {
            if button == Button::Left {
                dialog.press(position, self.size);
                self.dialog_changed = true;
            }
        } else if self.toolbar.contains(position) {
            if button == Button::Left {
                self.canvas.commit_text();
                self.toolbar.press(position);
                self.toolbar_changed = true;
            }
        } else {
            self.canvas.pointer_pressed(position, button, modifiers, clicks, pressure, settings);
        }
    }

    pub fn pointer_moved(&mut self, position: Point, modifiers: Modifiers, pressure: Option<f64>, settings: &ToolSettings) {
        if let Some(dialog) = &mut self.dialog {
            dialog.moved(position, self.size);
            self.dialog_changed = true;
            return;
        }
        if !self.canvas.is_drawing() {
            self.toolbar_changed |= self.toolbar.moved(position);
            if self.toolbar.is_held() {
                return;
            }
        }
        self.canvas.pointer_moved(position, modifiers, pressure, settings);
    }

    pub fn pointer_released(
        &mut self,
        position: Point,
        button: Button,
        modifiers: Modifiers,
        settings: &ToolSettings,
    ) -> Option<Action> {
        if let Some(dialog) = &mut self.dialog {
            self.dialog_changed = true;
            return dialog.release(position, self.size).map(Action::Answer);
        }
        if self.toolbar.is_held() {
            self.toolbar_changed = true;
            return if button == Button::Left { self.toolbar.release(position) } else { None };
        }
        self.canvas.pointer_released(position, button, modifiers, settings);
        None
    }

    pub fn pointer_left(&mut self, settings: &ToolSettings) {
        self.toolbar_changed |= self.toolbar.left();
        self.canvas.pointer_left(settings);
    }

    pub fn wheel(&mut self, position: Point, lines: f64, modifiers: Modifiers, settings: &mut ToolSettings) {
        if self.dialog.is_some() {
        } else if self.toolbar.contains(position) {
            settings.grow(lines.signum());
        } else {
            self.canvas.wheel(lines, modifiers, settings);
        }
    }

    pub fn dialog_key_pressed(&mut self) {
        self.dialog_changed = true;
    }

    /// The cursor to show at `position`.
    pub fn cursor(&self, position: Option<Point>, settings: &ToolSettings) -> CursorShape {
        let over_controls = position.is_some_and(|p| self.toolbar.contains(p)) && !self.canvas.is_drawing();
        if self.dialog.is_some() || self.toolbar.is_held() || over_controls {
            return CursorShape::Icon(winit::window::CursorIcon::Default);
        }
        self.canvas.cursor(settings)
    }

    // Drawing

    /// When the view next changes by itself, if it does.
    pub fn next_frame(&self, now: Instant) -> Option<Instant> {
        [self.canvas.next_frame(now), self.hud.next_frame(now), self.toolbar.next_frame()].into_iter().flatten().min()
    }

    /// Draws what changed since the last time. Returns the parts of the picture that did.
    pub fn draw(&mut self, now: Instant, settings: &ToolSettings) -> Vec<PixelRect> {
        self.canvas.settings_changed(settings);
        let mut damage = std::mem::take(&mut self.damage);
        let canvas = self.canvas.prepare(now);
        damage.everything |= canvas.everything;
        damage.rects.extend(canvas.rects);

        let grid = matches!(self.background, Background::Paper { grid: true, .. });
        self.toolbar_changed |= self.toolbar.update(settings, self.canvas.dark(), grid);
        self.toolbar_changed |= self.toolbar.prepare(now);
        let toolbar = self.toolbar.visible.then(|| self.toolbar.drawn_area());
        if std::mem::take(&mut self.toolbar_changed) || toolbar != self.drawn_toolbar {
            damage.rects.extend(self.drawn_toolbar.into_iter().chain(toolbar));
            self.drawn_toolbar = toolbar;
        }
        let hud_changes = self.hud.next_frame(now).is_some();
        self.hud.prepare(now);
        let hud = self.hud.frame(self.size);
        if hud_changes || hud != self.drawn_hud {
            damage.rects.extend(self.drawn_hud.into_iter().chain(hud).map(|r| r.inflate(1.0)));
            self.drawn_hud = hud;
        }
        let dialog = self.dialog.is_some();
        if std::mem::take(&mut self.dialog_changed) || dialog != self.drawn_dialog {
            damage.everything = true;
            self.drawn_dialog = dialog;
        }

        let areas = self.areas(&damage);
        for area in &areas {
            self.draw_area(*area);
        }
        areas
    }

    /// The damage in pixels, without overlaps.
    fn areas(&self, damage: &Damage) -> Vec<PixelRect> {
        let all = PixelRect::new(0, 0, self.pixels.width() as i32, self.pixels.height() as i32);
        if damage.everything {
            return vec![all];
        }
        let mut areas: Vec<PixelRect> = Vec::new();
        for rect in &damage.rects {
            let mut area = PixelRect::covering(*rect, self.scale).intersection(all);
            if area.is_empty() {
                continue;
            }
            // Joined with those it touches, or nearly so: drawing a little more is cheaper than drawing twice.
            while let Some(i) = areas.iter().position(|a| a.union(area).area() <= (a.area() + area.area()) * 5 / 4 || !a.intersection(area).is_empty()) {
                area = area.union(areas.swap_remove(i));
            }
            areas.push(area);
        }
        areas
    }

    fn draw_area(&mut self, area: PixelRect) {
        const TILE_HEIGHT: i32 = 64;
        let tiles: Vec<PixelRect> = (area.y..area.bottom())
            .step_by(TILE_HEIGHT as usize)
            .map(|y| PixelRect::new(area.x, y, area.width, TILE_HEIGHT.min(area.bottom() - y)))
            .collect();
        let view = &*self;
        let drawn: Vec<Option<Pixmap>> = tiles.par_iter().map(|t| view.draw_tile(*t)).collect();
        let stride = self.pixels.width() as usize * 4;
        for (tile, pixels) in tiles.iter().zip(drawn) {
            let Some(pixels) = pixels else { continue };
            let width = tile.width as usize * 4;
            for (row, source) in pixels.data().chunks_exact(width).enumerate() {
                let start = (tile.y as usize + row) * stride + tile.x as usize * 4;
                self.pixels.data_mut()[start..start + width].copy_from_slice(source);
            }
        }
    }

    fn draw_tile(&self, tile: PixelRect) -> Option<Pixmap> {
        let mut pixels = Pixmap::new(tile.width as u32, tile.height as u32)?;
        let origin = pt(f64::from(tile.x), f64::from(tile.y));
        let to_pixels = Matrix::scale(self.scale, self.scale) * Matrix::translation(origin * -1.0);
        let mut painter = Painter::new(pixels.as_mut(), to_pixels);
        let area = Rect::new(origin.x, origin.y, f64::from(tile.width), f64::from(tile.height));
        let k = 1.0 / self.scale;
        let area = Rect::new(area.x * k, area.y * k, area.width * k, area.height * k);

        self.draw_background(&mut painter, area);
        self.canvas.render(&mut painter, area);
        if self.toolbar.visible && self.toolbar.drawn_area().intersects(&area) {
            self.toolbar.render(&mut painter);
        }
        if self.hud.frame(self.size).is_some_and(|f| f.inflate(1.0).intersects(&area)) {
            self.hud.render(&mut painter, self.size);
        }
        if let Some(dialog) = &self.dialog {
            dialog.render(&mut painter, self.size, self.canvas.dark());
        }
        Some(pixels)
    }

    fn draw_background(&self, painter: &mut Painter, area: Rect) {
        /// Grid spacing in board units; halved or doubled to stay between the on-screen limits.
        const GRID_STEP: f64 = 40.0;
        const MIN_SCREEN_STEP: f64 = 24.0;
        let Background::Paper { dark, grid } = self.background else {
            painter.clear(Color::argb(1, 0, 0, 0));
            return;
        };
        painter.clear(paper(dark));
        if !grid {
            return;
        }
        let mut step = GRID_STEP * self.canvas.zoom();
        while step < MIN_SCREEN_STEP {
            step *= 2.0;
        }
        while step >= MIN_SCREEN_STEP * 2.0 {
            step /= 2.0;
        }
        let pen = Pen::new(if dark { Color::argb(22, 255, 255, 255) } else { Color::argb(20, 0, 0, 0) }, 1.0);
        let offset = self.canvas.offset();
        let lines = |offset: f64, from: f64, to: f64| {
            let first = ((from - 1.0 - offset) / step).floor() as i64;
            let last = ((to + 1.0 - offset) / step).ceil() as i64;
            (first..=last).map(move |i| (offset + i as f64 * step).round())
        };
        for x in lines(offset.x, area.x, area.right()) {
            painter.fill_rect(Rect::new(x, area.y, pen.width, area.height), &Matrix::IDENTITY, pen.color);
        }
        for y in lines(offset.y, area.y, area.bottom()) {
            painter.fill_rect(Rect::new(area.x, y, area.width, pen.width), &Matrix::IDENTITY, pen.color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ink::element::Element;
    use crate::ink::settings::{PALETTE, Tool};
    use crate::paint::Picture;
    use crate::ui::hud::Part;
    use std::time::Duration;

    const NONE: Modifiers = Modifiers { shift: false, command: false, alt: false };

    fn board(scale: f64) -> View {
        let mut view = View::new(Canvas::new(true), Toolbar::new(None, &[]), Background::Paper { dark: false, grid: true });
        view.resize(1000, 800, scale);
        view
    }

    /// Everything that can move, one step after the other: what is drawn in part must be what drawing it all gives.
    #[test]
    fn partial_drawing_gives_the_same_picture() {
        for scale in [1.0, 1.5] {
            let mut view = board(scale);
            let mut settings = ToolSettings::default();
            let picture = Picture::from_rgba(90, 60, (0..90 * 60).flat_map(|i| [i as u8, 90, 200, 255]).collect()).unwrap();
            view.canvas.add(vec![
                Element::image(picture, Rect::new(180.0, 300.0, 90.0, 60.0)),
                Element::text("Âgé".into(), pt(300.0, 320.0), PALETTE[1], 40.0, Matrix::IDENTITY),
            ]);
            let now = Instant::now();
            let check = |view: &mut View, settings: &ToolSettings, what: &str| {
                view.draw(now, settings);
                let partial = view.pixels.clone();
                view.invalidate();
                view.draw(now, settings);
                // Antialiasing depends slightly on where tiles start, a pixel here and there: blocks of pixels do not.
                const BLOCK: usize = 4;
                let average = |pixels: &Pixmap, x: usize, y: usize| -> [i32; 3] {
                    let places = (0..BLOCK * BLOCK).map(|i| (y + i / BLOCK) * 1000 + x + i % BLOCK);
                    let sum = places.map(|i| pixels.pixels()[i]).fold([0; 3], |sum, p| {
                        [sum[0] + i32::from(p.red()), sum[1] + i32::from(p.green()), sum[2] + i32::from(p.blue())]
                    });
                    sum.map(|s| s / (BLOCK * BLOCK) as i32)
                };
                for (x, y) in (0..800).step_by(BLOCK).flat_map(|y| (0..1000).step_by(BLOCK).map(move |x| (x, y))) {
                    let (a, b) = (average(&partial, x, y), average(&view.pixels, x, y));
                    assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 24), "{what} at {scale}, ({x}, {y}): {a:?} {b:?}");
                }
            };
            // As dense as what a mouse sends.
            let turns = [pt(200.0, 330.0), pt(260.0, 380.0), pt(330.0, 340.0), pt(340.0, 250.0), pt(330.0, 340.0)];
            let path: Vec<Point> = turns.windows(2).flat_map(|p| (0..=8).map(|i| p[0].lerp(p[1], f64::from(i) / 8.0))).collect();
            for tool in [
                Tool::Pen, Tool::Highlighter, Tool::Line, Tool::Arrow, Tool::Rectangle, Tool::Ellipse, Tool::Select, Tool::Eraser,
                Tool::Spotlight,
            ] {
                settings.tool = tool;
                check(&mut view, &settings, "tool");
                view.pointer_pressed(path[0], Button::Left, NONE, 1, None, &mut settings);
                for p in &path {
                    view.pointer_moved(*p, NONE, None, &settings);
                    check(&mut view, &settings, &format!("{tool:?}"));
                }
                view.pointer_released(pt(330.0, 340.0), Button::Left, NONE, &settings);
                check(&mut view, &settings, &format!("{tool:?} released"));
            }
            view.canvas.select_all(&mut settings);
            check(&mut view, &settings, "all selected");
            view.canvas.nudge(pt(10.0, 5.0));
            check(&mut view, &settings, "nudged");
            view.canvas.flip(true);
            check(&mut view, &settings, "flipped");
            view.canvas.delete_selection();
            check(&mut view, &settings, "deleted");
            view.hud.show(Duration::from_secs(1), &[Part::Key("P"), Part::Text("stylo")]);
            check(&mut view, &settings, "help");
            view.pointer_moved(pt(60.0, 200.0), NONE, None, &settings);
            check(&mut view, &settings, "button under the pointer");
        }
    }

    #[test]
    fn nothing_new_means_nothing_drawn() {
        let mut view = board(1.0);
        let settings = ToolSettings::default();
        let now = Instant::now();
        assert!(!view.draw(now, &settings).is_empty());
        assert!(view.draw(now, &settings).is_empty());
        assert!(view.next_frame(now).is_none());
    }
}
