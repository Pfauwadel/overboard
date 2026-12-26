//! A drawing surface: pointer input for every tool, rendering, undo and redo.
//!
//! Elements live in board coordinates; the view (offset and zoom) maps them to the window, and can be moved
//! and zoomed when `can_navigate` is set. Sizes chosen in the tool settings are on-screen sizes, whatever the zoom.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tiny_skia::Pixmap;
use winit::window::CursorIcon;

use super::cursor::CursorShape;
use super::editor::{INSET, Outcome, TextEditor};
use super::element::{Element, ElementId, ElementRef, Kind, ShapeKind};
use super::picture;
use super::selection::{Handle, REACH, SelectionFrame, grabs, move_sides, render_handle};
use super::settings::{Tool, ToolSettings, display};
use super::stroke::Stroke;
use crate::clipboard::{self, Pasted};
use crate::geom::{Matrix, Point, Rect, Size, Vector, pt};
use crate::keys::{KeyPress, Modifiers};
use crate::paint::{Color, Painter, Pen, Picture, rect_path};

pub const MIN_ZOOM: f64 = 0.1;
pub const MAX_ZOOM: f64 = 10.0;
const HIGHLIGHTER_OPACITY: f64 = 0.4;
const MIN_SHAPE_LENGTH: f64 = 3.0;
const STROKE_PRECISION: f64 = 0.4;
const LASER_LIFETIME: Duration = Duration::from_millis(1000);
const LASER_FRAME: Duration = Duration::from_millis(16);
const LASER_COLOR: Color = Color::rgb(0xff, 0x2d, 0x2d);
const VEIL: Color = Color::argb(170, 0, 0, 0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

struct LaserPoint {
    position: Point,
    time: Instant,
}

/// What the pointer is doing while a button is held. Board coordinates, except for panning.
enum Gesture {
    Pan { from: Point },
    Draw { stroke: Stroke, opacity: f64, drawn: usize },
    Erase { before: Vec<ElementRef>, last: Point },
    Laser,
    Shape { kind: ShapeKind, start: Point, end: Point, color: Color, thickness: f64 },
    /// A rubber band, which adds to the elements already selected when Shift is held.
    Band { from: Point, rect: Rect, keeps: HashSet<ElementId> },
    /// Moving the selection. A double-clicked picture is cropped on release, text edited, unless dragged.
    Move { from: Point, offset: Vector, double_clicked: Option<ElementRef> },
    /// Resizing or rotating the selection from one of its handles, or moving an end of a line.
    Reshape { handle: Handle, frame: Option<SelectionFrame>, from: Point, transform: Matrix, shown: HashMap<ElementId, ElementRef> },
    /// Moving the edges kept of a picture, or the part kept as a whole without a handle.
    Crop { handle: Option<Handle>, from: Point, frame: Rect },
    /// A click that was only that.
    Nothing,
}

/// The picture being cropped, and the part of it kept, in its own coordinates.
struct Cropping {
    element: ElementRef,
    frame: Rect,
}

#[derive(Clone, Copy, PartialEq)]
enum Spotlight {
    Off,
    /// The pointer is elsewhere.
    Dark,
    Lit(Point, f64),
}

/// What has to be drawn again, in window coordinates.
#[derive(Debug, Default)]
pub struct Damage {
    pub everything: bool,
    pub rects: Vec<Rect>,
}

impl Damage {
    pub fn add(&mut self, rect: Rect) {
        if !self.everything {
            self.rects.push(rect);
        }
    }

    pub fn all(&mut self) {
        self.everything = true;
        self.rects.clear();
    }
}

pub struct Canvas {
    /// Whether the view can be moved (Space or middle/right button drag) and zoomed (Ctrl+wheel).
    can_navigate: bool,
    /// The background of pictures made from the canvas (export, copy); transparent if none.
    pub paper: Option<Color>,
    dark: bool,
    elements: Vec<ElementRef>,
    // Snapshots of the element list: elements are immutable, so copying references is enough.
    undo: Vec<Vec<ElementRef>>,
    redo: Vec<Vec<ElementRef>>,

    size: Size,
    /// Physical pixels per window unit, for pictures shown at their own size.
    scale_factor: f64,
    // Board point shown at the top-left corner, scaled: window = board × zoom + offset.
    offset: Vector,
    zoom: f64,
    /// Shown once the size of the window is known.
    pending_area: Option<Rect>,
    pan_key_held: bool,
    /// Last pointer position in the window, if it is over it.
    pointer: Option<Point>,

    gesture: Option<Gesture>,
    selection: HashSet<ElementId>,
    cropping: Option<Cropping>,
    /// What the selection tool would grab under the pointer.
    hover: Option<CursorIcon>,
    editor: Option<TextEditor>,
    /// Laser trails fade point by point.
    laser: Vec<Vec<LaserPoint>>,
    spotlight: Spotlight,

    preview: Option<ElementRef>,
    damage: Damage,
    /// Where the frames, the laser and the text box were last drawn.
    drawn_marks: Vec<Rect>,
    marks_changed: bool,
    drawn_spotlight: Spotlight,
    drawn_caret: bool,
    now: Instant,

    changed: bool,
    view_changed: bool,
}

impl Canvas {
    pub fn new(can_navigate: bool) -> Canvas {
        Canvas {
            can_navigate,
            paper: None,
            dark: false,
            elements: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            size: Size::default(),
            scale_factor: 1.0,
            offset: Vector::ZERO,
            zoom: 1.0,
            pending_area: None,
            pan_key_held: false,
            pointer: None,
            gesture: None,
            selection: HashSet::new(),
            cropping: None,
            hover: None,
            editor: None,
            laser: Vec::new(),
            spotlight: Spotlight::Off,
            preview: None,
            damage: Damage { everything: true, rects: Vec::new() },
            drawn_marks: Vec::new(),
            marks_changed: false,
            drawn_spotlight: Spotlight::Off,
            drawn_caret: false,
            now: Instant::now(),
            changed: false,
            view_changed: false,
        }
    }

    pub fn elements(&self) -> &[ElementRef] {
        &self.elements
    }

    pub fn offset(&self) -> Vector {
        self.offset
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    pub fn can_navigate(&self) -> bool {
        self.can_navigate
    }

    pub fn dark(&self) -> bool {
        self.dark
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
        self.damage.all();
    }

    pub fn is_editing_text(&self) -> bool {
        self.editor.is_some()
    }

    pub fn is_cropping(&self) -> bool {
        self.cropping.is_some()
    }

    /// Whether a button is held for a tool or to move the view.
    pub fn is_drawing(&self) -> bool {
        self.gesture.is_some()
    }

    pub fn has_selection(&self) -> bool {
        !self.selection.is_empty()
    }

    /// Whether the user changed the elements since last asked: drawing, erasing, undo, redo or clearing.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Whether the view moved or zoomed since last asked.
    pub fn take_view_changed(&mut self) -> bool {
        std::mem::take(&mut self.view_changed)
    }

    // View

    pub fn to_board(&self, point: Point) -> Point {
        (point - self.offset) / self.zoom
    }

    fn view(&self) -> Matrix {
        Matrix::new(self.zoom, 0.0, 0.0, self.zoom, self.offset.x, self.offset.y)
    }

    pub fn resize(&mut self, size: Size, scale_factor: f64) {
        self.scale_factor = scale_factor;
        if size == self.size {
            return;
        }
        self.size = size;
        self.damage.all();
        if let Some(area) = self.pending_area.take() {
            self.show_area(area);
        }
    }

    pub fn set_view(&mut self, offset: Vector, zoom: f64) {
        self.commit_text();
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if offset == self.offset && zoom == self.zoom {
            return;
        }
        self.offset = offset;
        self.zoom = zoom;
        self.view_changed = true;
        self.damage.all();
    }

    /// Zooms by `factor`, keeping the board point under `anchor` in place.
    pub fn zoom_at(&mut self, anchor: Point, factor: f64) {
        let board = self.to_board(anchor);
        let zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.set_view(anchor - board * zoom, zoom);
    }

    pub fn zoom_by(&mut self, factor: f64) {
        self.zoom_at(Rect::from_size(self.size).center(), factor);
    }

    pub fn content_bounds(&self) -> Option<Rect> {
        Rect::union_all(self.elements.iter().map(|e| e.bounds))
    }

    /// Shows every element, without enlarging beyond 100 %.
    pub fn fit_content(&mut self) {
        match self.content_bounds() {
            Some(content) => self.show_area(content),
            None => self.set_view(Vector::ZERO, 1.0),
        }
    }

    /// Centers `area` (board coordinates), zoomed out if needed to fit, never enlarged beyond 100 %.
    pub fn show_area(&mut self, area: Rect) {
        const MARGIN: f64 = 48.0;
        let Size { width, height } = self.size;
        if width <= 0.0 || height <= 0.0 {
            self.pending_area = Some(area);
            return;
        }
        let zoom = ((width - 2.0 * MARGIN).max(1.0) / area.width.max(1.0))
            .min((height - 2.0 * MARGIN).max(1.0) / area.height.max(1.0))
            .min(1.0)
            .clamp(MIN_ZOOM, MAX_ZOOM);
        self.set_view(pt(width / 2.0, height / 2.0) - area.center() * zoom, zoom);
    }

    /// While held, the left button moves the view instead of drawing.
    pub fn hold_pan_key(&mut self, held: bool) {
        self.pan_key_held = held && self.can_navigate;
    }

    // Elements

    /// Has the place of an element, as it is shown, drawn again.
    fn redraw(&mut self, element: &Element) {
        // Letters may reach out of their box.
        let reach = element.as_text().map_or(0.0, |t| t.font_size * element.placement.mean_scale() * 0.3);
        self.redraw_area(element.bounds.inflate(reach));
    }

    fn redraw_area(&mut self, board: Rect) {
        self.damage.add(board.transform(&self.view()).inflate(1.5));
    }

    fn push_undo(&mut self) {
        self.undo.push(self.elements.clone());
        self.redo.clear();
    }

    /// Adds elements as one undoable step.
    pub fn add(&mut self, elements: Vec<ElementRef>) {
        self.commit_text();
        if elements.is_empty() {
            return;
        }
        self.push_undo();
        for e in &elements {
            self.redraw(e);
        }
        self.elements.extend(elements);
        self.changed = true;
    }

    /// Finishes what is in progress, before a change from the keyboard or the toolbar.
    fn settle(&mut self, keep_crop: bool) {
        self.commit_text();
        self.end_gesture();
        self.end_crop(keep_crop);
    }

    pub fn undo(&mut self) {
        self.settle(false);
        if let Some(previous) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.elements, previous));
            self.elements_replaced();
        }
    }

    pub fn redo(&mut self) {
        self.settle(false);
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.elements, next));
            self.elements_replaced();
        }
    }

    /// Erases everything, as one undoable step.
    pub fn clear(&mut self) {
        self.settle(false);
        if !self.elements.is_empty() {
            self.push_undo();
            self.elements.clear();
            self.elements_replaced();
        }
    }

    fn elements_replaced(&mut self) {
        self.selection.clear();
        self.damage.all();
        self.changed = true;
    }

    /// Erases everything, history included.
    pub fn reset(&mut self) {
        self.load(Vec::new());
    }

    /// Replaces every element, history included.
    pub fn load(&mut self, elements: Vec<ElementRef>) {
        self.elements = elements;
        self.undo.clear();
        self.redo.clear();
        self.selection.clear();
        self.editor = None;
        self.gesture = None;
        self.cropping = None;
        self.hover = None;
        self.preview = None;
        self.laser.clear();
        self.marks_changed = true;
        self.damage.all();
    }

    /// Replaces an element, or removes it without `replacement`, as one undoable step.
    fn replace(&mut self, element: &Element, replacement: Option<ElementRef>) {
        let Some(index) = self.elements.iter().position(|e| e.id == element.id) else { return };
        self.push_undo();
        self.redraw(element);
        if self.selection.remove(&element.id) {
            self.selection.extend(replacement.as_ref().map(|r| r.id));
        }
        match replacement {
            Some(replacement) => {
                self.redraw(&replacement);
                self.elements[index] = replacement;
            }
            None => drop(self.elements.remove(index)),
        }
        self.marks_changed = true;
        self.changed = true;
    }

    /// Replaces selected elements, in place, as one undoable step; the replacements are selected.
    fn replace_selection(&mut self, mut replacements: HashMap<ElementId, ElementRef>) {
        self.push_undo();
        for i in 0..self.elements.len() {
            if let Some(replacement) = replacements.remove(&self.elements[i].id) {
                let old = std::mem::replace(&mut self.elements[i], replacement.clone());
                self.redraw(&old);
                self.redraw(&replacement);
                self.selection.remove(&old.id);
                self.selection.insert(replacement.id);
            }
        }
        self.marks_changed = true;
        self.changed = true;
    }

    // Selection

    /// The selected elements, in drawing order.
    fn selected(&self) -> Vec<ElementRef> {
        self.elements.iter().filter(|e| self.selection.contains(&e.id)).cloned().collect()
    }

    /// The selection if there is one, otherwise every element.
    fn selected_or_all(&self) -> Vec<ElementRef> {
        if self.has_selection() { self.selected() } else { self.elements.clone() }
    }

    fn transform_selection(&mut self, transform: &Matrix) {
        self.settle(true);
        let replacements = self.selected().iter().map(|e| (e.id, e.transform(transform))).collect();
        self.replace_selection(replacements);
    }

    /// Mirrors the selection across its middle: left and right, or top and bottom. Text stays readable.
    pub fn flip(&mut self, horizontal: bool) {
        self.settle(true);
        if let Some(frame) = SelectionFrame::of(&self.selected()) {
            self.transform_selection(&frame.flip(horizontal));
        }
    }

    /// Moves the selection by an on-screen distance (arrow keys).
    pub fn nudge(&mut self, offset: Vector) {
        if self.has_selection() {
            self.transform_selection(&Matrix::translation(offset / self.zoom));
        }
    }

    pub fn select_all(&mut self, settings: &mut ToolSettings) {
        self.settle(true);
        settings.tool = Tool::Select;
        self.selection = self.elements.iter().map(|e| e.id).collect();
        self.marks_changed = true;
    }

    pub fn clear_selection(&mut self) {
        self.settle(true);
        self.selection.clear();
        self.marks_changed = true;
    }

    pub fn delete_selection(&mut self) {
        self.settle(false);
        if !self.has_selection() {
            return;
        }
        self.push_undo();
        for e in self.selected() {
            self.redraw(&e);
        }
        let selection = std::mem::take(&mut self.selection);
        self.elements.retain(|e| !selection.contains(&e.id));
        self.marks_changed = true;
        self.changed = true;
    }

    /// The selection (or everything) as a picture, as it looks on this canvas.
    pub fn render_picture(&self) -> Option<Pixmap> {
        picture::render(&self.selected_or_all(), self.paper, self.dark)
    }

    /// Copies the selection for pasting in Overboard, and as a picture for pasting in other applications.
    pub fn copy(&mut self) {
        self.settle(true);
        let selected = self.selected();
        if let Some(picture) = picture::render(&selected, self.paper, self.dark) {
            clipboard::copy(selected, picture);
        }
    }

    pub fn cut(&mut self) {
        self.copy();
        self.delete_selection();
    }

    /// Pastes, centered on the pointer (or the view), and selects what was pasted.
    pub fn paste(&mut self, settings: &mut ToolSettings) {
        let view = Rect::from_size(self.size);
        let target = self.pointer.filter(|p| view.contains(*p)).unwrap_or(view.center());
        match clipboard::paste() {
            Pasted::Pictures(pictures) => self.add_pictures(&pictures, target, settings),
            Pasted::Elements(elements) => {
                let Some(copied) = Rect::union_all(elements.iter().map(|e| e.bounds)) else { return };
                let mut offset = self.to_board(target) - copied.center();
                // Pasting in place would hide the copy behind the original.
                if offset.x.abs() * self.zoom < 4.0 && offset.y.abs() * self.zoom < 4.0 {
                    offset = pt(24.0, 24.0) / self.zoom;
                }
                self.add_selected(elements.iter().map(|e| e.translate(offset)).collect(), settings);
            }
        }
    }

    /// Adds pictures side by side, centered on `target` (window coordinates), at their size on screen,
    /// shrunk if needed to fit most of the view.
    pub fn add_pictures(&mut self, pictures: &[Arc<Picture>], target: Point, settings: &mut ToolSettings) {
        const GAP: f64 = 16.0;
        if pictures.is_empty() {
            return;
        }
        let scale = self.scale_factor;
        let sizes: Vec<(f64, f64)> =
            pictures.iter().map(|p| (f64::from(p.width()) / scale, f64::from(p.height()) / scale)).collect();
        let width = sizes.iter().map(|s| s.0).sum::<f64>() + GAP * (sizes.len() - 1) as f64;
        let height = sizes.iter().map(|s| s.1).fold(0.0, f64::max);
        let fit = (self.size.width * 0.8 / width).min(self.size.height * 0.8 / height).min(1.0);
        // Sizes on screen, then in board units.
        let mut x = target.x - width * fit / 2.0;
        let mut added = Vec::new();
        for (picture, (width, height)) in pictures.iter().zip(sizes) {
            let (width, height) = (width * fit, height * fit);
            let origin = self.to_board(pt(x, target.y - height / 2.0));
            let frame = Rect::new(origin.x, origin.y, width / self.zoom, height / self.zoom);
            added.push(Element::image(picture.clone(), frame));
            x += width + GAP * fit;
        }
        self.add_selected(added, settings);
    }

    pub fn duplicate(&mut self, settings: &mut ToolSettings) {
        self.settle(true);
        if self.has_selection() {
            let offset = pt(24.0, 24.0) / self.zoom;
            self.add_selected(self.selected().iter().map(|e| e.translate(offset)).collect(), settings);
        }
    }

    fn add_selected(&mut self, elements: Vec<ElementRef>, settings: &mut ToolSettings) {
        self.settle(true);
        settings.tool = Tool::Select;
        self.selection = elements.iter().map(|e| e.id).collect();
        self.marks_changed = true;
        self.add(elements);
    }

    // Cropping

    /// Whether the selection is a single picture, which can be cropped.
    pub fn can_crop(&self) -> bool {
        self.cropping.is_none() && matches!(self.selected().as_slice(), [single] if single.is_image())
    }

    /// Crops the selected picture: its edges get handles, and what is cut off shows faded.
    pub fn start_crop(&mut self) {
        self.settle(true);
        if self.can_crop() {
            let element = self.selected().remove(0);
            self.start_cropping(element);
        }
    }

    fn start_cropping(&mut self, element: ElementRef) {
        self.hover = None;
        self.marks_changed = true;
        self.cropping = Some(Cropping { frame: element.frame, element });
        self.redraw_cropping();
    }

    fn redraw_cropping(&mut self) {
        if let Some(Cropping { element, .. }) = &self.cropping
            && let Kind::Image(image) = &element.kind
        {
            let area = image.full_frame(element.frame).transform(&element.placement);
            self.redraw_area(area);
        }
    }

    /// Ends cropping, keeping the new edges as one undoable step, or not.
    pub fn end_crop(&mut self, keep: bool) {
        self.redraw_cropping();
        let Some(Cropping { element, frame }) = self.cropping.take() else { return };
        if matches!(self.gesture, Some(Gesture::Crop { .. })) {
            self.gesture = None;
        }
        self.hover = None;
        self.marks_changed = true;
        if keep && frame != element.frame
            && let Kind::Image(image) = &element.kind
        {
            self.replace(&element, Some(image.with_frame(&element, frame)));
        }
    }

    // Text

    pub fn editor(&self) -> Option<&TextEditor> {
        self.editor.as_ref()
    }

    /// Opens a text box at `position` (window coordinates).
    fn start_text(&mut self, position: Point, settings: &ToolSettings) {
        let font_size = settings.font_size();
        // Center the first line on the click.
        let text = pt(position.x - 5.0, position.y - font_size * 0.7 - 3.0) + INSET;
        self.editor = Some(TextEditor::new(text, "", settings.color, font_size, None));
        self.marks_changed = true;
    }

    /// Opens a text box over existing text to change it (shown unturned while typing, at its size on screen).
    fn edit_text(&mut self, element: ElementRef) {
        let Some(text) = element.as_text() else { return };
        let origin = text.origin.transform(&(element.placement * self.view()));
        let font_size = text.font_size * element.placement.mean_scale() * self.zoom;
        self.editor = Some(TextEditor::new(origin, &text.text, text.color, font_size, Some(element.clone())));
        self.redraw(&element);
        self.marks_changed = true;
    }

    /// Turns the text being typed into a text element, or changes the text being edited (removed if emptied).
    pub fn commit_text(&mut self) {
        let Some(editor) = self.editor.take() else { return };
        self.marks_changed = true;
        let text = editor.text().trim_end();
        if let Some(existing) = &editor.existing {
            let Some(old) = existing.as_text() else { return };
            if text == old.text {
                self.redraw(existing);
            } else {
                let new = (!text.is_empty()).then(|| old.with_text(text.to_owned(), existing.placement));
                self.replace(existing, new);
            }
        } else if !text.is_empty() {
            let origin = self.to_board(editor.origin());
            let element = Element::text(text.to_owned(), origin, editor.color, editor.font_size / self.zoom, Matrix::IDENTITY);
            self.add(vec![element]);
        }
    }

    /// A key typed while editing text.
    pub fn editor_key(&mut self, key: &KeyPress) {
        self.marks_changed = true;
        if self.editor.as_mut().is_some_and(|e| e.key(key) == Outcome::Done) {
            self.commit_text();
        }
    }

    pub fn compose(&mut self, preedit: String) {
        if let Some(editor) = &mut self.editor {
            editor.compose(preedit);
            self.marks_changed = true;
        }
    }

    pub fn composed(&mut self, text: &str) {
        if let Some(editor) = &mut self.editor {
            editor.composed(text);
            self.marks_changed = true;
        }
    }

    // Pointer

    /// `pressure`: how hard a pen presses, from 0 to 1; none for a mouse.
    pub fn pointer_pressed(
        &mut self,
        position: Point,
        button: Button,
        modifiers: Modifiers,
        clicks: u32,
        pressure: Option<f64>,
        settings: &mut ToolSettings,
    ) {
        self.pointer = Some(position);
        if self.gesture.is_some() {
            return;
        }
        if self.can_navigate && (button != Button::Left || self.pan_key_held) {
            self.commit_text();
            self.gesture = Some(Gesture::Pan { from: position });
            return;
        }
        if button != Button::Left {
            return;
        }
        if let Some(editor) = &mut self.editor
            && editor.frame().contains(position)
        {
            editor.press(position, modifiers.shift, clicks);
            self.marks_changed = true;
            return;
        }
        self.commit_text();

        let at = self.to_board(position);
        let draw = |size: f64, by_pen: bool, opacity: f64| {
            let mut stroke = Stroke::new(settings.color, size / self.zoom, by_pen, STROKE_PRECISION / self.zoom);
            stroke.add(at, pressure.unwrap_or(0.5));
            Gesture::Draw { stroke, opacity, drawn: 0 }
        };
        let shape = |kind| Gesture::Shape {
            kind,
            start: at,
            end: at,
            color: settings.color,
            thickness: settings.size() / self.zoom,
        };
        let gesture = match settings.tool {
            Tool::Text => {
                // On existing text: edits it.
                match self.element_at(at).filter(|e| e.as_text().is_some()) {
                    Some(text) => self.edit_text(text),
                    None => self.start_text(position, settings),
                }
                return;
            }
            Tool::Spotlight => return,
            Tool::Pen => draw(settings.size(), pressure.is_some(), 1.0),
            Tool::Highlighter => draw(settings.highlighter_size(), false, HIGHLIGHTER_OPACITY),
            Tool::Eraser => {
                let before = self.elements.clone();
                self.erase_along(at, at, settings);
                Gesture::Erase { before, last: at }
            }
            Tool::Laser => {
                self.laser.push(vec![LaserPoint { position: at, time: Instant::now() }]);
                self.marks_changed = true;
                Gesture::Laser
            }
            Tool::Line => shape(ShapeKind::Line),
            Tool::Arrow => shape(ShapeKind::Arrow),
            Tool::Rectangle => shape(ShapeKind::Rectangle),
            Tool::Ellipse => shape(ShapeKind::Ellipse),
            Tool::Select => self.start_select(at, modifiers.shift, clicks),
        };
        self.gesture = Some(gesture);
    }

    pub fn pointer_moved(&mut self, position: Point, modifiers: Modifiers, pressure: Option<f64>, settings: &ToolSettings) {
        self.pointer = Some(position);
        self.update_spotlight(settings);
        if let Some(editor) = &mut self.editor {
            self.marks_changed |= editor.drag(position);
        }
        let at = self.to_board(position);
        let zoom = self.zoom;
        // Taken out while it works on the canvas.
        let Some(mut gesture) = self.gesture.take() else {
            if settings.tool == Tool::Select {
                self.update_hover(at);
            }
            return;
        };
        match &mut gesture {
            Gesture::Pan { from } => {
                let by = position - *from;
                *from = position;
                self.set_view(self.offset + by, zoom);
            }
            Gesture::Draw { stroke, .. } => stroke.add(at, pressure.unwrap_or(0.5)),
            Gesture::Erase { last, .. } => {
                self.erase_along(*last, at, settings);
                *last = at;
            }
            Gesture::Laser => {
                if let Some(trail) = self.laser.last_mut() {
                    trail.push(LaserPoint { position: at, time: Instant::now() });
                }
                self.marks_changed = true;
            }
            Gesture::Shape { kind, start, end, .. } => {
                *end = if modifiers.shift { kind.constrain(*start, at) } else { at };
            }
            Gesture::Band { from, rect, keeps } => {
                *rect = Rect::from_points(*from, at);
                self.selection = keeps.clone();
                self.selection.extend(self.elements.iter().filter(|e| rect.contains_rect(&e.bounds)).map(|e| e.id));
                self.marks_changed = true;
            }
            Gesture::Move { from, offset, .. } => {
                let before = std::mem::replace(offset, at - *from);
                for e in self.selected() {
                    self.redraw_moved(&e, before);
                    self.redraw_moved(&e, *offset);
                }
                self.marks_changed = true;
            }
            Gesture::Reshape { handle, frame, from, transform, shown } => {
                let selected = self.selected();
                let next: HashMap<ElementId, ElementRef> = match (*handle, frame) {
                    (Handle::Start | Handle::End, _) => selected
                        .iter()
                        .filter_map(|e| Some((e.id, e.as_line()?)))
                        .map(|(id, line)| {
                            // Shift: 45° angles from the other end.
                            let other = if *handle == Handle::Start { line.end } else { line.start };
                            let end = if modifiers.shift { line.kind.constrain(other, at) } else { at };
                            let (start, end) = if *handle == Handle::Start { (end, other) } else { (other, end) };
                            (id, line.with_ends(start, end))
                        })
                        .collect(),
                    (handle, Some(frame)) => {
                        *transform = if handle == Handle::Rotate {
                            frame.rotate(*from, at, modifiers.shift)
                        } else {
                            // Pictures, text and several elements keep their proportions, the others with Shift.
                            let keeps = selected.len() > 1 || selected.iter().any(|e| e.keeps_proportions());
                            frame.resize(handle, at, handle.is_corner() && keeps != modifiers.shift, 8.0 / zoom)
                        };
                        selected.iter().map(|e| (e.id, e.transform(transform))).collect()
                    }
                    (_, None) => HashMap::new(),
                };
                for e in selected.iter().filter(|e| !shown.contains_key(&e.id)) {
                    self.redraw(e);
                }
                for e in shown.values().chain(next.values()) {
                    self.redraw(e);
                }
                *shown = next;
                self.marks_changed = true;
            }
            Gesture::Crop { handle, from, frame } => self.drag_crop(at, *handle, *from, *frame),
            Gesture::Nothing => {}
        }
        self.gesture = Some(gesture);
    }

    pub fn pointer_released(&mut self, position: Point, button: Button, modifiers: Modifiers, settings: &ToolSettings) {
        if let Some(editor) = &mut self.editor {
            editor.release();
        }
        match &mut self.gesture {
            None => return,
            // Only the button that started a gesture ends it; panning can start with any of them.
            Some(Gesture::Pan { .. }) => {}
            Some(_) if button != Button::Left => return,
            Some(Gesture::Draw { stroke, .. }) => {
                let at = (position - self.offset) / self.zoom;
                stroke.finish(at);
            }
            Some(Gesture::Shape { .. }) => self.pointer_moved(position, modifiers, None, settings),
            Some(_) => {}
        }
        self.end_gesture();
    }

    pub fn pointer_left(&mut self, settings: &ToolSettings) {
        if self.gesture.is_none() {
            self.pointer = None;
            self.update_spotlight(settings);
        }
    }

    /// The wheel over the canvas, in lines, away from the user.
    pub fn wheel(&mut self, lines: f64, modifiers: Modifiers, settings: &mut ToolSettings) {
        if self.can_navigate && modifiers.command {
            let center = Rect::from_size(self.size).center();
            self.zoom_at(self.pointer.unwrap_or(center), 1.2f64.powf(lines));
        } else {
            settings.grow(lines.signum());
        }
    }

    /// Ends the gesture in progress, as if the button was released.
    pub fn end_gesture(&mut self) {
        let Some(gesture) = self.gesture.take() else { return };
        self.preview = None;
        self.marks_changed = true;
        match gesture {
            Gesture::Pan { .. } | Gesture::Laser | Gesture::Band { .. } | Gesture::Crop { .. } | Gesture::Nothing => {}
            Gesture::Draw { stroke, opacity, .. } => self.add(vec![Element::stroke(stroke, opacity, Matrix::IDENTITY)]),
            Gesture::Erase { before, .. } => {
                if before.len() != self.elements.len() {
                    self.undo.push(before);
                    self.redo.clear();
                    self.changed = true;
                }
            }
            Gesture::Shape { kind, start, end, color, thickness } => {
                let element = Element::shape(kind, start, end, color, thickness, Matrix::IDENTITY);
                if start.distance(end) * self.zoom >= MIN_SHAPE_LENGTH {
                    self.add(vec![element]);
                } else {
                    self.redraw(&element);
                }
            }
            Gesture::Move { offset, double_clicked, .. } => {
                if offset != Vector::ZERO {
                    for e in self.selected() {
                        self.redraw_moved(&e, offset);
                    }
                    let moved = self.selected().iter().map(|e| (e.id, e.translate(offset))).collect();
                    self.replace_selection(moved);
                } else if let Some(element) = double_clicked {
                    if element.is_image() {
                        self.start_cropping(element);
                    } else {
                        self.edit_text(element);
                    }
                }
            }
            Gesture::Reshape { shown, .. } => {
                if !shown.is_empty() {
                    self.replace_selection(shown);
                }
            }
        }
    }

    fn redraw_moved(&mut self, element: &Element, by: Vector) {
        let reach = element.as_text().map_or(0.0, |t| t.font_size * element.placement.mean_scale() * 0.3);
        self.redraw_area(element.bounds.translate(by).inflate(reach));
    }

    /// The topmost element under `point`, with a few pixels of tolerance.
    fn element_at(&self, point: Point) -> Option<ElementRef> {
        self.elements.iter().rev().find(|e| e.hit_test(point, 6.0 / self.zoom)).cloned()
    }

    /// A handle resizes or rotates the selection, or moves an end of a line. Clicking an element selects it
    /// (Shift: adds or removes it) and starts moving the selection; double-clicking a picture crops it,
    /// double-clicking text edits it. Clicking elsewhere starts a rubber band, which selects the elements it fully encloses.
    fn start_select(&mut self, at: Point, adding: bool, clicks: u32) -> Gesture {
        self.marks_changed = true;
        if let Some(gesture) = self.start_crop_gesture(at, clicks) {
            return gesture;
        }
        // Handles first, even with Shift held: it keeps proportions or snaps the angle.
        if let Some(handle) = self.handle_at(at) {
            let frame = SelectionFrame::of(&self.selected());
            return Gesture::Reshape { handle, frame, from: at, transform: Matrix::IDENTITY, shown: HashMap::new() };
        }
        let Some(hit) = self.element_at(at) else {
            if !adding {
                self.selection.clear();
            }
            return Gesture::Band { from: at, rect: Rect::from_points(at, at), keeps: self.selection.clone() };
        };
        if adding && self.selection.remove(&hit.id) {
            return Gesture::Nothing;
        }
        if !adding && !self.selection.contains(&hit.id) {
            self.selection.clear();
        }
        self.selection.insert(hit.id);
        let editable = hit.is_image() || hit.as_text().is_some();
        let double_clicked = (clicks == 2 && !adding && editable).then_some(hit);
        Gesture::Move { from: at, offset: Vector::ZERO, double_clicked }
    }

    /// The handle of the selection under `at`: an end of a single line or arrow, else the frame's.
    fn handle_at(&self, at: Point) -> Option<Handle> {
        let selected = self.selected();
        if let [single] = selected.as_slice()
            && let Some(line) = single.as_line()
        {
            let ends = [(Handle::End, line.end), (Handle::Start, line.start)];
            return ends.into_iter().find(|(_, p)| grabs(*p, at, self.zoom)).map(|(h, _)| h);
        }
        SelectionFrame::of(&selected)?.handle_at(at, self.zoom, true)
    }

    fn crop_frame(&self) -> Option<SelectionFrame> {
        let crop = self.cropping.as_ref()?;
        Some(SelectionFrame { rect: crop.frame, to_board: crop.element.placement, sides: true })
    }

    /// While cropping: a handle moves the edges, inside moves the part kept. A double-click, or a click
    /// elsewhere, ends cropping. None if the click was not for cropping.
    fn start_crop_gesture(&mut self, at: Point, clicks: u32) -> Option<Gesture> {
        let frame = self.crop_frame()?;
        let handle = frame.handle_at(at, self.zoom, false);
        let inside = handle.is_some() || frame.contains(at);
        if inside && clicks < 2 {
            return Some(Gesture::Crop { handle, from: at, frame: frame.rect });
        }
        self.end_crop(true);
        inside.then_some(Gesture::Nothing)
    }

    fn drag_crop(&mut self, at: Point, handle: Option<Handle>, from: Point, start: Rect) {
        self.redraw_cropping();
        self.marks_changed = true;
        let zoom = self.zoom;
        let Some(Cropping { element, frame }) = &mut self.cropping else { return };
        let (Kind::Image(image), Some(to_image)) = (&element.kind, element.placement.invert()) else { return };
        let full = image.full_frame(element.frame);
        let point = at.transform(&to_image);
        *frame = if let Some(handle) = handle {
            let min = 8.0 / zoom / element.placement.mean_scale().max(1e-12);
            move_sides(start, handle, point, full, min)
        } else {
            // The part kept slides over the picture, without leaving it.
            let moved = start.translate(point - from.transform(&to_image));
            Rect {
                x: moved.x.min(full.right() - moved.width).max(full.x),
                y: moved.y.min(full.bottom() - moved.height).max(full.y),
                ..moved
            }
        };
    }

    /// Removes every element touched by the eraser moving between two points.
    fn erase_along(&mut self, from: Point, to: Point, settings: &ToolSettings) {
        let radius = settings.eraser_size() / 2.0 / self.zoom;
        let steps = (from.distance(to) / (radius / 2.0)).ceil().max(1.0) as usize;
        let path = Rect::from_points(from, to).inflate(radius);
        let touched = |e: &ElementRef| {
            e.is_erasable()
                && e.bounds.intersects(&path)
                && (0..=steps).any(|i| e.hit_test(from.lerp(to, i as f64 / steps as f64), radius))
        };
        let erased: Vec<ElementRef> = self.elements.iter().filter(|e| touched(e)).cloned().collect();
        for e in &erased {
            self.redraw(e);
        }
        self.elements.retain(|e| !erased.iter().any(|x| x.id == e.id));
    }

    // Cursor

    fn update_hover(&mut self, at: Point) {
        let icon = |handle: Handle| match handle {
            Handle::TopLeft => CursorIcon::NwResize,
            Handle::TopRight => CursorIcon::NeResize,
            Handle::BottomRight => CursorIcon::SeResize,
            Handle::BottomLeft => CursorIcon::SwResize,
            Handle::Top => CursorIcon::NResize,
            Handle::Bottom => CursorIcon::SResize,
            Handle::Left => CursorIcon::WResize,
            Handle::Right => CursorIcon::EResize,
            Handle::Start | Handle::End => CursorIcon::Crosshair,
            Handle::Rotate => CursorIcon::Pointer,
        };
        let (handle, grabs) = match self.crop_frame() {
            Some(frame) => (frame.handle_at(at, self.zoom, false), frame.contains(at)),
            None => (self.handle_at(at), self.element_at(at).is_some()),
        };
        self.hover = handle.map(icon).or(grabs.then_some(CursorIcon::AllScroll));
    }

    /// The cursor to show over the canvas.
    pub fn cursor(&self, settings: &ToolSettings) -> CursorShape {
        if self.pan_key_held || matches!(self.gesture, Some(Gesture::Pan { .. })) {
            return CursorShape::Icon(CursorIcon::AllScroll);
        }
        if let (Some(editor), Some(pointer)) = (&self.editor, self.pointer)
            && editor.frame().contains(pointer)
        {
            return CursorShape::Icon(CursorIcon::Text);
        }
        let color = display(settings.color, self.dark);
        match settings.tool {
            Tool::Pen => CursorShape::Brush { color, size: settings.size() },
            Tool::Highlighter => {
                CursorShape::Brush { color: color.faded(HIGHLIGHTER_OPACITY), size: settings.highlighter_size() }
            }
            Tool::Eraser => CursorShape::Eraser { size: settings.eraser_size() },
            Tool::Text => CursorShape::Icon(CursorIcon::Text),
            Tool::Laser => CursorShape::Brush { color: LASER_COLOR, size: 12.0 },
            Tool::Select => CursorShape::Icon(self.hover.unwrap_or(CursorIcon::Default)),
            // The bright circle is the cursor.
            Tool::Spotlight => CursorShape::Hidden,
            Tool::Line | Tool::Arrow | Tool::Rectangle | Tool::Ellipse => CursorShape::Icon(CursorIcon::Crosshair),
        }
    }

    /// Tells the canvas that the tool, color or size may have changed.
    pub fn settings_changed(&mut self, settings: &ToolSettings) {
        // The selection only shows, and only applies, with the selection tool.
        if settings.tool != Tool::Select && (self.has_selection() || self.cropping.is_some()) {
            self.end_crop(true);
            self.selection.clear();
            self.marks_changed = true;
        }
        if settings.tool != Tool::Select {
            self.hover = None;
        }
        self.update_spotlight(settings);
    }

    fn update_spotlight(&mut self, settings: &ToolSettings) {
        self.spotlight = match (settings.tool, self.pointer) {
            (Tool::Spotlight, Some(p)) => Spotlight::Lit(p, settings.spotlight_radius()),
            (Tool::Spotlight, None) => Spotlight::Dark,
            _ => Spotlight::Off,
        };
    }

    // Rendering

    /// When the canvas next changes by itself, if it does.
    pub fn next_frame(&self, now: Instant) -> Option<Instant> {
        if self.laser.iter().any(|t| !t.is_empty()) {
            return Some(now + LASER_FRAME);
        }
        self.editor.as_ref().map(|e| e.next_blink(now))
    }

    /// Gets ready to draw; returns what has to be drawn again since the last time.
    pub fn prepare(&mut self, now: Instant) -> Damage {
        self.now = now;
        self.prepare_preview();

        if !self.laser.is_empty() {
            self.marks_changed = true;
            for trail in &mut self.laser {
                trail.retain(|p| now.duration_since(p.time) < LASER_LIFETIME);
            }
            // The trail being drawn stays, even faded out: the next move continues it.
            let active = matches!(self.gesture, Some(Gesture::Laser)).then(|| self.laser.len() - 1);
            let mut index = 0;
            self.laser.retain(|t| {
                index += 1;
                !t.is_empty() || active == Some(index - 1)
            });
        }
        let caret = self.editor.as_ref().is_some_and(|e| e.is_caret_shown(now));
        if caret != self.drawn_caret {
            self.drawn_caret = caret;
            self.marks_changed = true;
        }
        if std::mem::take(&mut self.marks_changed) {
            let marks = self.marks();
            for rect in self.drawn_marks.iter().chain(&marks) {
                self.damage.add(*rect);
            }
            self.drawn_marks = marks;
        }
        if self.spotlight != self.drawn_spotlight {
            if (self.spotlight == Spotlight::Off) != (self.drawn_spotlight == Spotlight::Off) {
                self.damage.all();
            }
            for state in [self.drawn_spotlight, self.spotlight] {
                if let Spotlight::Lit(p, r) = state {
                    self.damage.add(Rect::new(p.x, p.y, 0.0, 0.0).inflate(r + 2.0));
                }
            }
            self.drawn_spotlight = self.spotlight;
        }
        std::mem::take(&mut self.damage)
    }

    /// The stroke or shape being drawn.
    fn prepare_preview(&mut self) {
        let view = self.view();
        let next = match &mut self.gesture {
            Some(Gesture::Draw { stroke, opacity, drawn }) => {
                if *drawn == stroke.points.len() {
                    return;
                }
                // Only the end of the outline changes with new points.
                let tail = &stroke.points[drawn.saturating_sub(3)..];
                *drawn = stroke.points.len();
                if let Some(area) = Rect::around(tail.iter().map(|p| p.position())) {
                    self.damage.add(area.inflate(stroke.size).transform(&view).inflate(1.5));
                }
                Some(Element::stroke(stroke.clone(), *opacity, Matrix::IDENTITY))
            }
            Some(Gesture::Shape { kind, start, end, color, thickness }) => {
                Some(Element::shape(*kind, *start, *end, *color, *thickness, Matrix::IDENTITY))
            }
            _ => None,
        };
        let drawing = matches!(self.gesture, Some(Gesture::Draw { .. }));
        if let Some(old) = std::mem::replace(&mut self.preview, next.clone())
            && !drawing
        {
            self.redraw(&old);
        }
        if let Some(next) = next
            && !drawing
        {
            self.redraw(&next);
        }
    }

    /// Where the frames, the laser and the text box are drawn, in the window.
    fn marks(&self) -> Vec<Rect> {
        let view = self.view();
        let mut marks = Vec::new();
        if let Some(crop) = &self.cropping
            && let Kind::Image(image) = &crop.element.kind
        {
            let full = image.full_frame(crop.element.frame).transform(&(crop.element.placement * view));
            marks.push(full.inflate(REACH));
        }
        let gesture = self.selection_transform();
        for e in self.selected() {
            marks.push(e.frame.transform(&(e.placement * gesture * view)).inflate(REACH));
        }
        if self.selection.len() > 1
            && let Some(all) = SelectionFrame::of(&self.selected())
        {
            marks.push(all.rect.transform(&(gesture * view)).inflate(REACH));
        }
        if let Some(Gesture::Reshape { shown, .. }) = &self.gesture {
            marks.extend(shown.values().map(|e| e.bounds.transform(&view).inflate(REACH)));
        }
        if let Some(Gesture::Band { rect, .. }) = &self.gesture {
            marks.push(rect.transform(&view).inflate(2.0));
        }
        for trail in &self.laser {
            marks.extend(Rect::around(trail.iter().map(|p| p.position.transform(&view))).map(|r| r.inflate(10.0)));
        }
        marks.extend(self.editor.as_ref().map(TextEditor::ink_bounds));
        marks
    }

    fn accent(&self) -> Color {
        if self.dark { Color::rgb(0x60, 0xa5, 0xfa) } else { Color::rgb(0x25, 0x63, 0xeb) }
    }

    /// What the gesture in progress does to the selection.
    fn selection_transform(&self) -> Matrix {
        match &self.gesture {
            Some(Gesture::Move { offset, .. }) => Matrix::translation(*offset),
            Some(Gesture::Reshape { transform, .. }) => *transform,
            _ => Matrix::IDENTITY,
        }
    }

    /// Draws the part of the canvas within `area` (window coordinates).
    pub fn render(&self, painter: &mut Painter, area: Rect) {
        let view = self.view();
        let visible = Rect::from_points(self.to_board(area.position()), self.to_board(pt(area.right(), area.bottom())));
        let editing = self.editor.as_ref().and_then(|e| e.existing.as_ref()).map(|e| e.id);
        for element in &self.elements {
            if self.cropping.as_ref().is_some_and(|c| c.element.id == element.id) {
                self.render_cropping(painter, &view);
                continue;
            }
            if editing == Some(element.id) {
                continue;
            }
            // The selection being moved, resized or rotated is drawn as it will be.
            let (shown, offset) = match &self.gesture {
                Some(Gesture::Reshape { shown, .. }) => (shown.get(&element.id).unwrap_or(element), Vector::ZERO),
                Some(Gesture::Move { offset, .. }) if self.selection.contains(&element.id) => (element, *offset),
                _ => (element, Vector::ZERO),
            };
            let reach = shown.as_text().map_or(0.0, |t| t.font_size * shown.placement.mean_scale() * 0.3);
            if shown.bounds.translate(offset).inflate(reach).intersects(&visible) {
                shown.render(painter, &(Matrix::translation(offset) * view), self.dark);
            }
        }
        if let Some(preview) = &self.preview {
            preview.render(painter, &view, self.dark);
        }
        self.render_laser(painter, &view);
        self.render_selection(painter, &view);
        if let Some(editor) = &self.editor {
            editor.render(painter, display(editor.color, self.dark), self.accent(), self.now);
        }
        self.render_spotlight(painter);
    }

    /// The picture being cropped: whole and faded, with the part kept on top.
    fn render_cropping(&self, painter: &mut Painter, view: &Matrix) {
        let Some(Cropping { element, frame }) = &self.cropping else { return };
        let Kind::Image(image) = &element.kind else { return };
        image.with_frame(element, image.full_frame(element.frame)).render_faded(painter, view, self.dark, 0.35);
        image.with_frame(element, *frame).render(painter, view, self.dark);
    }

    /// The selection frame and its handles, a dashed frame around each element when several are selected,
    /// and the rubber band. While cropping, the picture's edges and the handles of the part kept.
    fn render_selection(&self, painter: &mut Painter, view: &Matrix) {
        let (zoom, accent) = (self.zoom, self.accent());
        if let (Some(crop), Some(frame)) = (&self.cropping, self.crop_frame()) {
            if let Kind::Image(image) = &crop.element.kind {
                let full = SelectionFrame { rect: image.full_frame(crop.element.frame), ..frame };
                full.render_outline(painter, view, zoom, accent, true);
            }
            frame.render(painter, view, zoom, accent, false);
            return;
        }
        if self.editor.as_ref().is_some_and(|e| e.existing.is_some()) {
            return;
        }
        let selected = self.selected();
        let gesture = self.selection_transform();
        let band = if let Some(Gesture::Band { rect, .. }) = &self.gesture { Some(*rect) } else { None };
        if let ([single], None) = (selected.as_slice(), band)
            && single.as_line().is_some()
        {
            // A line or arrow: a handle at each end.
            let shown = match &self.gesture {
                Some(Gesture::Reshape { shown, .. }) => shown.get(&single.id).unwrap_or(single),
                _ => single,
            };
            if let Some(line) = shown.as_line() {
                for end in [line.start, line.end] {
                    render_handle(painter, end.transform(&gesture), view, zoom, accent, true);
                }
            }
            return;
        }
        if selected.len() > 1 {
            for e in &selected {
                SelectionFrame::around(e).transform(&gesture).render_outline(painter, view, zoom, accent, true);
            }
        }
        if let Some(band) = band {
            painter.fill_rect(band, view, accent.faded(0.08));
            if let Some(path) = rect_path(band) {
                painter.stroke(&path, view, Pen::new(accent.faded(0.7), 1.0 / zoom));
            }
        } else if let Some(frame) = SelectionFrame::of(&selected) {
            frame.transform(&gesture).render(painter, view, zoom, accent, true);
        }
    }

    /// A red glow with a bright core, thinning and fading along the trail.
    fn render_laser(&self, painter: &mut Painter, view: &Matrix) {
        for trail in &self.laser {
            for pair in trail.windows(2) {
                let age = self.now.duration_since(pair[0].time).as_secs_f64() / LASER_LIFETIME.as_secs_f64();
                let life = 1.0 - age;
                if life <= 0.0 {
                    continue;
                }
                for (opacity, width) in [(0.3 * life, 6.0 + 10.0 * life), (life, 2.0 + 3.0 * life)] {
                    let pen = Pen::new(LASER_COLOR.faded(opacity), width / self.zoom);
                    painter.line(pair[0].position, pair[1].position, view, pen);
                }
            }
        }
    }

    /// Darkens everything but a circle around the pointer.
    fn render_spotlight(&self, painter: &mut Painter) {
        let all = Rect::from_size(self.size);
        match self.spotlight {
            Spotlight::Off => {}
            Spotlight::Dark => painter.fill_rect(all, &Matrix::IDENTITY, VEIL),
            Spotlight::Lit(p, r) => {
                let mut path = tiny_skia::PathBuilder::new();
                if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, all.width as f32, all.height as f32) {
                    path.push_rect(rect);
                }
                path.push_circle(p.x as f32, p.y as f32, r as f32);
                if let Some(path) = path.finish() {
                    painter.fill_even_odd(&path, &Matrix::IDENTITY, VEIL);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ink::shortcuts;
    use winit::keyboard::NamedKey;

    const NONE: Modifiers = Modifiers { shift: false, command: false, alt: false };
    const SHIFT: Modifiers = Modifiers { shift: true, ..NONE };
    const COMMAND: Modifiers = Modifiers { command: true, ..NONE };

    struct Bench {
        canvas: Canvas,
        settings: ToolSettings,
    }

    impl Bench {
        fn new(tool: Tool) -> Bench {
            let mut canvas = Canvas::new(true);
            canvas.resize(Size { width: 1000.0, height: 800.0 }, 1.0);
            let mut settings = ToolSettings::default();
            settings.tool = tool;
            Bench { canvas, settings }
        }

        fn drag_with(&mut self, points: &[(f64, f64)], modifiers: Modifiers, clicks: u32) {
            let at = |i: usize| pt(points[i].0, points[i].1);
            self.canvas.settings_changed(&self.settings);
            self.canvas.pointer_pressed(at(0), Button::Left, modifiers, clicks, None, &mut self.settings);
            for i in 1..points.len() {
                self.canvas.pointer_moved(at(i), modifiers, None, &self.settings);
                self.canvas.prepare(Instant::now());
            }
            self.canvas.pointer_released(at(points.len() - 1), Button::Left, modifiers, &self.settings);
        }

        fn drag(&mut self, points: &[(f64, f64)]) {
            self.drag_with(points, NONE, 1);
        }

        fn key(&mut self, key: KeyPress) {
            if self.canvas.is_editing_text() {
                self.canvas.editor_key(&key);
            } else {
                shortcuts::handle(&key, &mut self.settings, &mut self.canvas);
                self.canvas.settings_changed(&self.settings);
            }
        }

        fn bounds(&self, index: usize) -> Rect {
            self.canvas.elements[index].bounds
        }
    }

    #[test]
    fn drawing_undoing_and_redoing() {
        let mut b = Bench::new(Tool::Pen);
        b.drag(&[(10.0, 10.0), (50.0, 50.0), (90.0, 10.0)]);
        b.drag(&[(10.0, 100.0), (50.0, 150.0)]);
        assert_eq!(b.canvas.elements.len(), 2);
        assert!(b.canvas.take_changed() && !b.canvas.take_changed());
        b.key(KeyPress::typed('z', COMMAND));
        assert_eq!(b.canvas.elements.len(), 1);
        b.key(KeyPress::typed('y', COMMAND));
        assert_eq!(b.canvas.elements.len(), 2);
        b.key(KeyPress::pressed(NamedKey::Delete, NONE));
        assert!(b.canvas.elements.is_empty());
        b.canvas.undo();
        assert_eq!(b.canvas.elements.len(), 2);
    }

    #[test]
    fn a_click_is_not_a_shape() {
        let mut b = Bench::new(Tool::Rectangle);
        b.drag(&[(10.0, 10.0), (11.0, 11.0)]);
        assert!(b.canvas.elements.is_empty());
        b.drag_with(&[(10.0, 10.0), (60.0, 30.0)], SHIFT, 1);
        assert_eq!(b.canvas.elements[0].frame, Rect::new(10.0, 10.0, 50.0, 50.0));
    }

    #[test]
    fn the_eraser_spares_pictures_and_is_one_step() {
        let mut b = Bench::new(Tool::Line);
        let picture = Picture::from_rgba(100, 100, vec![255; 40000]).unwrap();
        b.canvas.add(vec![Element::image(picture, Rect::new(0.0, 0.0, 100.0, 100.0))]);
        b.drag(&[(20.0, 0.0), (20.0, 100.0)]);
        b.drag(&[(60.0, 0.0), (60.0, 100.0)]);
        b.settings.tool = Tool::Eraser;
        b.drag(&[(0.0, 50.0), (100.0, 50.0)]);
        assert_eq!(b.canvas.elements.len(), 1);
        b.canvas.undo();
        assert_eq!(b.canvas.elements.len(), 3);
    }

    #[test]
    fn selecting_moving_and_resizing() {
        let mut b = Bench::new(Tool::Rectangle);
        b.drag(&[(100.0, 100.0), (200.0, 200.0)]);
        b.settings.tool = Tool::Select;
        // By its outline: it is hollow.
        b.drag(&[(100.0, 130.0), (110.0, 140.0)]);
        assert_eq!(b.canvas.elements[0].frame.position(), pt(110.0, 110.0));
        b.drag(&[(210.0, 210.0), (310.0, 260.0)]);
        let frame = b.canvas.elements[0].frame.transform(&b.canvas.elements[0].placement);
        assert!((frame.width - 200.0).abs() < 1e-6 && (frame.height - 150.0).abs() < 1e-6, "{frame:?}");
        b.key(KeyPress::pressed(NamedKey::ArrowRight, SHIFT));
        // The line got thicker, as much as the frame got larger on average.
        let half = 4.0 * 3.0f64.sqrt() / 2.0;
        assert!((b.bounds(0).x - (120.0 - half)).abs() < 1e-6, "{:?}", b.bounds(0));
        for _ in 0..3 {
            b.canvas.undo();
        }
        assert_eq!(b.canvas.elements[0].frame, Rect::new(100.0, 100.0, 100.0, 100.0));
    }

    #[test]
    fn a_rubber_band_selects_what_it_encloses() {
        let mut b = Bench::new(Tool::Line);
        b.drag(&[(100.0, 100.0), (200.0, 100.0)]);
        b.drag(&[(100.0, 200.0), (200.0, 200.0)]);
        b.drag(&[(100.0, 300.0), (600.0, 300.0)]);
        b.settings.tool = Tool::Select;
        b.drag(&[(300.0, 350.0), (50.0, 50.0)]);
        assert_eq!(b.canvas.selection.len(), 2);
        // Shift+click on the third adds it, on the first removes it.
        b.drag_with(&[(400.0, 300.0)], SHIFT, 1);
        b.drag_with(&[(150.0, 100.0)], SHIFT, 1);
        assert_eq!(b.canvas.selection.len(), 2);
        b.settings.tool = Tool::Pen;
        b.canvas.settings_changed(&b.settings);
        assert!(!b.canvas.has_selection());
    }

    #[test]
    fn copied_elements_are_pasted_at_the_pointer() {
        let mut b = Bench::new(Tool::Rectangle);
        b.drag(&[(100.0, 100.0), (200.0, 200.0)]);
        b.key(KeyPress::typed('a', COMMAND));
        b.key(KeyPress::typed('c', COMMAND));
        b.canvas.pointer_moved(pt(500.0, 400.0), NONE, None, &b.settings);
        b.key(KeyPress::typed('v', COMMAND));
        assert_eq!(b.canvas.elements.len(), 2);
        assert_eq!(b.bounds(1).center(), pt(500.0, 400.0));
        assert_eq!(b.canvas.selection.len(), 1);
    }

    #[test]
    fn text_is_typed_changed_and_removed() {
        let mut b = Bench::new(Tool::Text);
        b.drag(&[(300.0, 300.0)]);
        for c in "salut".chars() {
            b.key(KeyPress::typed(c, NONE));
        }
        b.key(KeyPress::pressed(NamedKey::Enter, NONE));
        assert_eq!(b.canvas.elements[0].as_text().unwrap().text, "salut");
        let before = b.bounds(0);
        b.settings.tool = Tool::Select;
        let middle = before.center();
        b.drag_with(&[(middle.x, middle.y)], NONE, 2);
        assert!(b.canvas.is_editing_text());
        b.key(KeyPress::typed('!', NONE));
        b.key(KeyPress::pressed(NamedKey::Escape, NONE));
        assert_eq!(b.canvas.elements[0].as_text().unwrap().text, "salut!");
        assert_eq!(b.bounds(0).position(), before.position());
        b.drag_with(&[(middle.x, middle.y)], NONE, 2);
        b.key(KeyPress::typed('a', COMMAND));
        b.key(KeyPress::pressed(NamedKey::Backspace, NONE));
        b.canvas.commit_text();
        assert!(b.canvas.elements.is_empty());
    }

    #[test]
    fn cropping_with_a_handle_then_moving_the_part_kept() {
        let mut b = Bench::new(Tool::Select);
        let picture = Picture::from_rgba(200, 100, vec![255; 80000]).unwrap();
        b.canvas.add(vec![Element::image(picture, Rect::new(100.0, 100.0, 200.0, 100.0))]);
        b.drag_with(&[(200.0, 150.0)], NONE, 2);
        assert!(b.canvas.is_cropping());
        b.drag(&[(100.0, 150.0), (150.0, 150.0)]);
        b.drag(&[(200.0, 150.0), (190.0, 180.0)]);
        b.key(KeyPress::pressed(NamedKey::Enter, NONE));
        assert_eq!(b.canvas.elements[0].frame, Rect::new(140.0, 100.0, 150.0, 100.0));
        b.canvas.undo();
        assert_eq!(b.canvas.elements[0].frame, Rect::new(100.0, 100.0, 200.0, 100.0));
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let mut b = Bench::new(Tool::Pen);
        let at = pt(300.0, 200.0);
        b.canvas.set_view(pt(17.0, -40.0), 0.8);
        let board = b.canvas.to_board(at);
        b.canvas.pointer_moved(at, NONE, None, &b.settings);
        b.canvas.wheel(3.0, COMMAND, &mut b.settings);
        assert!(b.canvas.to_board(at).distance(board) < 1e-9);
        assert!(b.canvas.take_view_changed());
        b.canvas.wheel(1.0, NONE, &mut b.settings);
        assert_eq!(b.settings.size(), 5.0);
    }

    #[test]
    fn undoing_in_the_middle_of_a_gesture_is_safe() {
        for tool in [Tool::Pen, Tool::Eraser, Tool::Select, Tool::Line, Tool::Laser] {
            let mut b = Bench::new(Tool::Pen);
            b.drag(&[(10.0, 10.0), (90.0, 90.0)]);
            b.settings.tool = tool;
            b.canvas.pointer_pressed(pt(10.0, 10.0), Button::Left, NONE, 1, None, &mut b.settings);
            b.canvas.pointer_moved(pt(60.0, 60.0), NONE, None, &b.settings);
            b.canvas.undo();
            b.canvas.redo();
            b.canvas.pointer_moved(pt(70.0, 60.0), NONE, None, &b.settings);
            b.canvas.pointer_released(pt(70.0, 60.0), Button::Left, NONE, &b.settings);
            b.canvas.prepare(Instant::now());
        }
    }
}
