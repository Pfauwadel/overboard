//! Floating tool palette, dragged by its background.

use std::time::{Duration, Instant};

use tiny_skia::Path;

use super::{ACCENT, Action, FOREGROUND, HOVER, PANEL, icon};
use crate::geom::{Matrix, Point, Rect, Size, Vector, pt};
use crate::ink::settings::{PALETTE, Tool, ToolSettings, display};
use crate::paint::{Color, Painter, Pen, circle_path, rounded_path};
use crate::text::{MEDIUM, SEMIBOLD, TextLayout};

const BUTTON: f64 = 38.0;
/// A button and the margin around it.
const CELL: f64 = BUTTON + 2.0;
/// Border and padding.
const EDGE: f64 = 6.0;
const SEPARATOR: f64 = 11.0;
const MARGIN: f64 = 16.0;
const WIDTH: f64 = CELL * 2.0 + EDGE * 2.0;
const SIZE_BUTTON: f64 = 24.0;
const SHADOW: f64 = 26.0;
const TIP_DELAY: Duration = Duration::from_millis(400);

pub type Entry = (Action, &'static str, &'static str);

const TOOLS: [Entry; 11] = [
    (Action::Tool(Tool::Select), "Sélection (V)", "M6 3 V18 L10 14 L13 20.5 L15.5 19.5 L12.5 13 H18 Z"),
    (Action::Tool(Tool::Pen), "Stylo (P)", "M4 20 L5 15 L15 5 L19 9 L9 19 Z M13 7 L17 11"),
    (Action::Tool(Tool::Highlighter), "Surligneur (S)", "M14 4 L20 10 L12 18 L6 12 Z M6 12 L4 18 L6 20 L12 18 M3 21 L5 19"),
    (Action::Tool(Tool::Eraser), "Gomme (G)", "M8 20 L3 15 L13 5 L20 12 L12 20 Z M12 20 H21 M8 10 L15 17"),
    (Action::Tool(Tool::Text), "Texte (T)", "M5 7 V4 H19 V7 M12 4 V20 M9 20 H15"),
    (Action::Tool(Tool::Line), "Ligne (L)", "M5 19 L19 5"),
    (Action::Tool(Tool::Arrow), "Flèche (F)", "M5 19 L19 5 M10 5 H19 V14"),
    (Action::Tool(Tool::Rectangle), "Rectangle (R)", "M4 6 H20 V18 H4 Z"),
    (Action::Tool(Tool::Ellipse), "Ellipse (E)", "M3 12 A9 7 0 1 0 21 12 A9 7 0 1 0 3 12 Z"),
    (
        Action::Tool(Tool::Laser),
        "Pointeur laser (K)",
        "M4 20 L10.5 13.5 M14 7.5 A2.5 2.5 0 1 0 14 12.5 A2.5 2.5 0 1 0 14 7.5 Z M19 5 L20.5 3.5 M19.5 10 H22 M14 3 V1",
    ),
    (Action::Tool(Tool::Spotlight), "Projecteur (O)", "M3 4 H21 V20 H3 Z M12 7 A5 5 0 1 0 12 17 A5 5 0 1 0 12 7 Z"),
];

const ACTIONS: [Entry; 3] = [
    (Action::Undo, "Annuler (Ctrl+Z)", "M9 14 L4 9 L9 4 M4 9 H14 A5.5 5.5 0 0 1 14 20 H11"),
    (Action::Redo, "Rétablir (Ctrl+Y)", "M15 14 L20 9 L15 4 M20 9 H10 A5.5 5.5 0 0 0 10 20 H13"),
    (Action::Clear, "Tout effacer (Suppr)", "M4 7 H20 M10 11 V17 M14 11 V17 M6 7 L7 20 H17 L18 7 M9 7 V4 H15 V7"),
];

enum Face {
    Icon(Option<Path>),
    Swatch(Color),
}

struct Button {
    /// Relative to the toolbar.
    rect: Rect,
    tip: String,
    face: Face,
    action: Action,
}

pub struct Toolbar {
    pub visible: bool,
    buttons: Vec<Button>,
    separators: Vec<f64>,
    size_area: Rect,
    height: f64,
    /// How far it was dragged from its usual place.
    offset: Vector,
    window: Size,
    dragging: Option<Point>,
    hovered: Option<(usize, Instant)>,
    pressed: Option<usize>,
    /// Shown as they were last drawn, to redraw only what changed.
    settings: ToolSettings,
    dark: bool,
    pub grid: bool,
    tip_shown: bool,
}

/// Places the sections one under the other.
struct Builder {
    buttons: Vec<Button>,
    separators: Vec<f64>,
    y: f64,
}

impl Builder {
    fn grid(&mut self, entries: impl IntoIterator<Item = (Action, String, Face)>) {
        let mut count = 0;
        for (action, tip, face) in entries {
            let (column, row) = (f64::from(count % 2), f64::from(count / 2));
            let rect = Rect::new(EDGE + 1.0 + column * CELL, self.y + 1.0 + row * CELL, BUTTON, BUTTON);
            self.buttons.push(Button { rect, tip, face, action });
            count += 1;
        }
        self.y += f64::from((count + 1) / 2) * CELL;
    }

    fn separator(&mut self) {
        self.separators.push(self.y + 5.0);
        self.y += SEPARATOR;
    }
}

fn with_icons(entries: &[Entry]) -> impl Iterator<Item = (Action, String, Face)> {
    entries.iter().map(|(action, tip, data)| (*action, (*tip).to_owned(), Face::Icon(icon::parse(data))))
}

impl Toolbar {
    /// `close`: the button beside "erase everything", if any; `extra`: a last group of buttons.
    pub fn new(close: Option<Entry>, extra: &[Entry]) -> Toolbar {
        let mut b = Builder { buttons: Vec::new(), separators: Vec::new(), y: EDGE };
        b.grid(with_icons(&TOOLS));
        b.separator();
        b.grid(PALETTE.iter().enumerate().map(|(i, c)| (Action::Color(*c), format!("Couleur ({})", i + 1), Face::Swatch(*c))));
        b.separator();
        let size_area = Rect::new(EDGE, b.y, CELL * 2.0, CELL);
        let sizes = [(Action::Smaller, "Plus fin (−)", "M7 12 H17"), (Action::Larger, "Plus épais (+)", "M7 12 H17 M12 7 V17")];
        for (i, (action, tip, face)) in with_icons(&sizes).enumerate() {
            let x = if i == 0 { size_area.x + 1.0 } else { size_area.right() - 1.0 - SIZE_BUTTON };
            b.buttons.push(Button { rect: Rect::new(x, b.y + 1.0, SIZE_BUTTON, BUTTON), tip, face, action });
        }
        b.y += CELL;
        b.separator();
        b.grid(with_icons(&ACTIONS).chain(with_icons(close.as_slice())));
        if !extra.is_empty() {
            b.separator();
            b.grid(with_icons(extra));
        }
        Toolbar {
            visible: true,
            buttons: b.buttons,
            separators: b.separators,
            size_area,
            height: b.y + EDGE,
            offset: Vector::ZERO,
            window: Size::default(),
            dragging: None,
            hovered: None,
            pressed: None,
            settings: ToolSettings::default(),
            dark: false,
            grid: false,
            tip_shown: false,
        }
    }

    pub fn resize(&mut self, window: Size) {
        self.window = window;
    }

    fn frame(&self) -> Rect {
        let place = pt(MARGIN, (self.window.height - self.height) / 2.0) + self.offset;
        // Always within reach, whatever the size of the window.
        const LEFT: f64 = 40.0;
        let x = place.x.min(self.window.width - LEFT).max(LEFT - WIDTH);
        let y = place.y.min(self.window.height - LEFT).max(LEFT - self.height);
        Rect::new(x, y, WIDTH, self.height)
    }

    pub fn contains(&self, position: Point) -> bool {
        self.visible && self.frame().contains(position)
    }

    /// Everything drawn: shadow and tip included.
    pub fn drawn_area(&self) -> Rect {
        let frame = self.frame().inflate(SHADOW);
        self.tip_area().map_or(frame, |tip| frame.union(tip.inflate(2.0)))
    }

    fn button_at(&self, position: Point) -> Option<usize> {
        let p = position - self.frame().position();
        self.buttons.iter().position(|b| b.rect.contains(p))
    }

    /// Returns whether the click was for the toolbar.
    pub fn press(&mut self, position: Point) -> bool {
        if !self.contains(position) {
            return false;
        }
        self.hovered = None;
        self.pressed = self.button_at(position);
        if self.pressed.is_none() {
            self.offset = self.frame().position() - pt(MARGIN, (self.window.height - self.height) / 2.0);
            self.dragging = Some(position - self.offset);
        }
        true
    }

    /// Whether the pointer was pressed on the toolbar, and not released yet.
    pub fn is_held(&self) -> bool {
        self.pressed.is_some() || self.dragging.is_some()
    }

    /// Returns whether the toolbar has to be drawn again.
    pub fn moved(&mut self, position: Point) -> bool {
        if let Some(origin) = self.dragging {
            self.offset = position - origin;
            return true;
        }
        let over = if self.contains(position) { self.button_at(position) } else { None };
        if over == self.hovered.map(|h| h.0) {
            return false;
        }
        self.hovered = over.map(|i| (i, Instant::now()));
        true
    }

    /// Returns whether the toolbar has to be drawn again.
    pub fn left(&mut self) -> bool {
        self.hovered.take().is_some()
    }

    pub fn release(&mut self, position: Point) -> Option<Action> {
        self.dragging = None;
        let pressed = self.pressed.take()?;
        (self.button_at(position) == Some(pressed)).then(|| self.buttons[pressed].action)
    }

    /// Returns whether the toolbar has to be drawn again.
    pub fn update(&mut self, settings: &ToolSettings, dark: bool, grid: bool) -> bool {
        let changed = (self.settings, self.dark, self.grid) != (*settings, dark, grid);
        (self.settings, self.dark, self.grid) = (*settings, dark, grid);
        changed
    }

    /// When a tip is to appear, if one is.
    pub fn next_frame(&self) -> Option<Instant> {
        self.hovered.filter(|_| self.visible && !self.tip_shown).map(|(_, since)| since + TIP_DELAY)
    }

    /// Returns whether a tip appeared or disappeared.
    pub fn prepare(&mut self, now: Instant) -> bool {
        let shown = self.visible && self.hovered.is_some_and(|(_, since)| now >= since + TIP_DELAY);
        std::mem::replace(&mut self.tip_shown, shown) != shown
    }

    fn tip_area(&self) -> Option<Rect> {
        const SIZE: f64 = 12.5;
        let button = &self.buttons[self.hovered.filter(|_| self.tip_shown)?.0];
        let text = TextLayout::label(&button.tip, MEDIUM);
        let (width, height) = (text.width(SIZE) + 16.0, text.height(SIZE) + 10.0);
        let frame = self.frame();
        let y = frame.y + button.rect.center().y - height / 2.0;
        let right = frame.right() + 8.0;
        // On the other side at the right of the window.
        let x = if right + width > self.window.width { frame.x - 8.0 - width } else { right };
        Some(Rect::new(x, y, width, height))
    }

    fn is_selected(&self, action: Action) -> bool {
        match action {
            Action::Tool(tool) => tool == self.settings.tool,
            Action::Color(color) => color == self.settings.color,
            Action::ToggleGrid => self.grid,
            _ => false,
        }
    }

    pub fn render(&self, painter: &mut Painter) {
        let frame = self.frame();
        let id = Matrix::IDENTITY;
        let m = Matrix::translation(frame.position());
        painter.shadow(frame.translate(pt(0.0, 6.0)), 12.0, 24.0, Color::argb(89, 0, 0, 0), &id);
        if let Some(path) = rounded_path(frame, 12.0) {
            painter.fill(&path, &id, PANEL);
        }
        if let Some(path) = rounded_path(frame.inflate(-0.5), 11.5) {
            painter.stroke(&path, &id, Pen::new(Color::argb(30, 255, 255, 255), 1.0));
        }
        for y in &self.separators {
            painter.fill_rect(Rect::new(EDGE + 4.0, *y, CELL * 2.0 - 8.0, 1.0), &m, HOVER);
        }
        for (i, button) in self.buttons.iter().enumerate() {
            let hovered = self.hovered.is_some_and(|h| h.0 == i) || self.pressed == Some(i);
            let background = if self.is_selected(button.action) { Some(ACCENT) } else { hovered.then_some(HOVER) };
            if let (Some(color), Some(path)) = (background, rounded_path(button.rect, 8.0)) {
                painter.fill(&path, &m, color);
            }
            let center = button.rect.center();
            match &button.face {
                Face::Icon(Some(icon)) => {
                    painter.stroke(icon, &(Matrix::translation(center - pt(12.0, 12.0)) * m), Pen::new(FOREGROUND, 1.75));
                }
                Face::Icon(None) => {}
                Face::Swatch(color) => {
                    if let Some(path) = circle_path(center, 10.0) {
                        painter.fill(&path, &m, display(*color, self.dark));
                    }
                    if let Some(path) = circle_path(center, 9.5) {
                        painter.stroke(&path, &m, Pen::new(Color::argb(90, 255, 255, 255), 1.0));
                    }
                }
            }
        }
        let size = TextLayout::label(&format!("{:.0}", self.settings.size()), SEMIBOLD);
        let center = self.size_area.center();
        painter.text(&size, center - pt(size.width(13.0), size.height(13.0)) / 2.0, 13.0, &m, FOREGROUND);

        if let (Some(area), Some((hovered, _))) = (self.tip_area(), self.hovered) {
            if let Some(path) = rounded_path(area, 6.0) {
                painter.fill(&path, &id, Color::argb(245, 39, 39, 42));
                painter.stroke(&path, &id, Pen::new(Color::argb(40, 255, 255, 255), 1.0));
            }
            let text = TextLayout::label(&self.buttons[hovered].tip, MEDIUM);
            painter.text(&text, area.position() + pt(8.0, 5.0), 12.5, &id, FOREGROUND);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_drawn() {
        let bar = Toolbar::new(None, &[]);
        assert!(bar.buttons.iter().all(|b| !matches!(b.face, Face::Icon(None))));
    }

    #[test]
    fn a_click_needs_both_ends_on_the_button() {
        let mut bar = Toolbar::new(None, &[]);
        bar.resize(Size { width: 1000.0, height: 1000.0 });
        let pen = bar.buttons[1].rect.center() + bar.frame().position();
        assert!(bar.press(pen));
        assert_eq!(bar.release(pen), Some(Action::Tool(Tool::Pen)));
        bar.press(pen);
        assert_eq!(bar.release(pt(500.0, 500.0)), None);
        assert!(!bar.press(pt(500.0, 500.0)));
    }

    #[test]
    fn it_cannot_be_lost_outside() {
        let mut bar = Toolbar::new(None, &[]);
        let window = Size { width: 800.0, height: 1000.0 };
        bar.resize(window);
        bar.press(bar.frame().position() + pt(2.0, 200.0));
        bar.moved(pt(-5000.0, 5000.0));
        bar.release(pt(-5000.0, 5000.0));
        assert!(bar.frame().intersects(&Rect::from_size(window).inflate(-30.0)));
    }
}
