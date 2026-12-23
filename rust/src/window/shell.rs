//! A window and the view it shows: translates the system's events, and shows what changed.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{Cursor, CustomCursor, Window, WindowAttributes, WindowId};

use super::presenter::Presenter;
use crate::geom::{PixelRect, Point, pt};
use crate::ink::canvas::Button;
use crate::ink::cursor::{self, CursorShape};
use crate::ink::settings::ToolSettings;
use crate::keys::{KeyPress, Modifiers};
use crate::ui::Action;
use crate::ui::view::View;

const DOUBLE_CLICK: Duration = Duration::from_millis(500);
/// The mouse can move much more often than the screen shows it.
const MIN_FRAME: Duration = Duration::from_millis(5);

/// What the window leaves to its owner.
#[derive(Debug)]
pub enum Request {
    Action(Action),
    /// A key the text box and the question on screen have no use for.
    Key(KeyPress),
    KeyReleased(NamedKey),
    Dropped(PathBuf, Point),
    Close,
    LostFocus,
}

pub struct Shell {
    pub window: Arc<Window>,
    pub view: View,
    presenter: Presenter,
    modifiers: Modifiers,
    pointer: Option<Point>,
    last_click: Option<(Instant, Point, u32)>,
    /// The finger or pen drawing.
    touch: Option<u64>,
    /// Wheel movement not amounting to a line yet.
    wheel: f64,
    cursor: Option<(CursorShape, u64)>,
    text_input: bool,
    presented_at: Instant,
    /// Whether the system lost what the window showed.
    exposed: bool,
}

impl Shell {
    pub fn new(event_loop: &ActiveEventLoop, attributes: WindowAttributes, view: View, transparent: bool) -> Option<Shell> {
        // Shown once drawn, or it would flash.
        let window = Arc::new(event_loop.create_window(attributes.with_visible(false)).ok()?);
        let presenter = Presenter::new(&window, transparent)?;
        let mut shell = Shell {
            window,
            view,
            presenter,
            modifiers: Modifiers::default(),
            pointer: None,
            last_click: None,
            touch: None,
            wheel: 0.0,
            cursor: None,
            text_input: false,
            presented_at: Instant::now() - MIN_FRAME,
            exposed: true,
        };
        shell.resize();
        Some(shell)
    }

    pub fn id(&self) -> WindowId {
        self.window.id()
    }

    fn resize(&mut self) {
        let size = self.window.inner_size();
        self.view.resize(size.width, size.height, self.window.scale_factor());
        self.exposed = true;
    }

    fn to_view(&self, position: PhysicalPosition<f64>) -> Point {
        let p = position.to_logical::<f64>(self.window.scale_factor());
        pt(p.x, p.y)
    }

    fn count_clicks(&mut self, position: Point) -> u32 {
        let now = Instant::now();
        let clicks = match self.last_click {
            Some((at, place, count)) if now - at < DOUBLE_CLICK && place.distance(position) < 4.0 && count < 2 => count + 1,
            _ => 1,
        };
        self.last_click = Some((now, position, clicks));
        clicks
    }

    fn press(&mut self, position: Point, button: Button, pressure: Option<f64>, settings: &mut ToolSettings) {
        let clicks = if button == Button::Left { self.count_clicks(position) } else { 1 };
        self.view.pointer_pressed(position, button, self.modifiers, clicks, pressure, settings);
    }

    fn release(&mut self, position: Point, button: Button, settings: &ToolSettings) -> Option<Request> {
        self.view.pointer_released(position, button, self.modifiers, settings).map(Request::Action)
    }

    pub fn event(&mut self, event: WindowEvent, settings: &mut ToolSettings) -> Option<Request> {
        match event {
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.resize(),
            WindowEvent::RedrawRequested => self.exposed = true,
            WindowEvent::CloseRequested => return Some(Request::Close),
            WindowEvent::Focused(false) => {
                self.modifiers = Modifiers::default();
                return Some(Request::LostFocus);
            }
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = to_modifiers(modifiers.state()),
            WindowEvent::KeyboardInput { event, is_synthetic, .. } => {
                let key = KeyPress {
                    key: event.key_without_modifiers(),
                    physical: event.physical_key,
                    text: event.text.clone(),
                    modifiers: self.modifiers,
                };
                if event.state == ElementState::Released {
                    return key.named().map(Request::KeyReleased);
                }
                if !is_synthetic {
                    return self.key(key);
                }
            }
            WindowEvent::Ime(Ime::Preedit(text, _)) => self.view.canvas.compose(text),
            WindowEvent::Ime(Ime::Commit(text)) => self.view.canvas.composed(&text),
            WindowEvent::CursorMoved { position, .. } if self.touch.is_none() => {
                let position = self.to_view(position);
                self.pointer = Some(position);
                self.view.pointer_moved(position, self.modifiers, None, settings);
            }
            WindowEvent::CursorLeft { .. } => {
                self.pointer = None;
                self.view.pointer_left(settings);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let button = match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Middle => Button::Middle,
                    MouseButton::Right => Button::Right,
                    _ => return None,
                };
                let position = self.pointer.unwrap_or_else(|| self.system_pointer());
                if state == ElementState::Released {
                    return self.release(position, button, settings);
                }
                self.press(position, button, None, settings);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => f64::from(y),
                    MouseScrollDelta::PixelDelta(p) => p.y / (40.0 * self.window.scale_factor()),
                };
                let position = self.pointer?;
                if self.modifiers.command {
                    self.view.wheel(position, lines, self.modifiers, settings);
                    return None;
                }
                // Touchpads send many small movements: sizes change once per line.
                self.wheel += lines;
                while self.wheel.abs() >= 1.0 {
                    self.view.wheel(position, self.wheel.signum(), self.modifiers, settings);
                    self.wheel -= self.wheel.signum();
                }
            }
            WindowEvent::PinchGesture { delta, .. } => {
                let position = self.pointer?;
                if self.view.canvas.can_navigate() {
                    self.view.canvas.zoom_at(position, 1.0 + delta);
                }
            }
            WindowEvent::Touch(touch) => {
                if self.touch.is_some_and(|id| id != touch.id) {
                    return None;
                }
                let position = self.to_view(touch.location);
                let pressure = touch.force.map(|f| f.normalized());
                self.pointer = Some(position);
                match touch.phase {
                    TouchPhase::Started => {
                        self.touch = Some(touch.id);
                        self.view.pointer_moved(position, self.modifiers, pressure, settings);
                        self.press(position, Button::Left, pressure, settings);
                    }
                    TouchPhase::Moved => self.view.pointer_moved(position, self.modifiers, pressure, settings),
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        self.touch = None;
                        return self.release(position, Button::Left, settings);
                    }
                }
            }
            WindowEvent::DroppedFile(path) => return Some(Request::Dropped(path, self.system_pointer())),
            _ => {}
        }
        None
    }

    fn key(&mut self, key: KeyPress) -> Option<Request> {
        if let Some(dialog) = &mut self.view.dialog {
            let answer = dialog.key(&key);
            self.view.dialog_key_pressed();
            return answer.map(|a| Request::Action(Action::Answer(a)));
        }
        // Keys typed in a text box belong to the text.
        if self.view.canvas.is_editing_text() {
            self.view.canvas.editor_key(&key);
            return None;
        }
        // Modifiers alone are no shortcut.
        let alone = matches!(key.key, Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Super));
        (!alone).then_some(Request::Key(key))
    }

    /// Where the pointer is when no event told: under dropped files, for one. The middle if it is elsewhere.
    fn system_pointer(&self) -> Point {
        let size = self.window.inner_size().to_logical::<f64>(self.window.scale_factor());
        let middle = pt(size.width / 2.0, size.height / 2.0);
        let (Some((x, y)), Ok(origin)) = (crate::input::cursor_position(self.window.scale_factor()), self.window.inner_position()) else { return middle };
        let p = self.to_view(PhysicalPosition::new(f64::from(x - origin.x), f64::from(y - origin.y)));
        if p.x >= 0.0 && p.y >= 0.0 && p.x <= size.width && p.y <= size.height { p } else { middle }
    }

    // Output

    /// Draws and shows what changed. Returns when to do it again, if the window is waiting for something.
    pub fn update(&mut self, event_loop: &ActiveEventLoop, settings: &ToolSettings) -> Option<Instant> {
        self.update_cursor(event_loop, settings);
        self.update_text_input();
        let now = Instant::now();
        if now < self.presented_at + MIN_FRAME && !self.exposed {
            return Some(self.presented_at + MIN_FRAME);
        }
        let mut areas = self.view.draw(now, settings);
        if std::mem::take(&mut self.exposed) {
            let pixels = self.view.pixels();
            areas = vec![PixelRect::new(0, 0, pixels.width() as i32, pixels.height() as i32)];
        }
        if !areas.is_empty() {
            self.presenter.present(self.view.pixels(), &areas);
            self.presented_at = now;
        }
        self.view.next_frame(Instant::now())
    }

    fn update_cursor(&mut self, event_loop: &ActiveEventLoop, settings: &ToolSettings) {
        let shape = self.view.cursor(self.pointer, settings);
        let scale = self.window.scale_factor();
        if self.cursor == Some((shape, scale.to_bits())) {
            return;
        }
        self.cursor = Some((shape, scale.to_bits()));
        self.window.set_cursor_visible(shape != CursorShape::Hidden);
        let pixels = match shape {
            CursorShape::Hidden => return,
            CursorShape::Icon(icon) => return self.window.set_cursor(icon),
            CursorShape::Brush { color, size } => cursor::brush(color, size, scale),
            CursorShape::Eraser { size } => cursor::eraser(size, scale),
        };
        let middle = pixels.side / 2;
        if let Ok(source) = CustomCursor::from_rgba(pixels.rgba, pixels.side, pixels.side, middle, middle) {
            self.window.set_cursor(Cursor::Custom(event_loop.create_custom_cursor(source)));
        }
    }

    /// Input methods only get in the way of single-key shortcuts, except while typing.
    fn update_text_input(&mut self) {
        let caret = self.view.canvas.editor().map(|e| e.caret_rect());
        if caret.is_some() != self.text_input {
            self.text_input = caret.is_some();
            self.window.set_ime_allowed(self.text_input);
        }
        if let Some(caret) = caret {
            let size = LogicalSize::new(caret.width, caret.height);
            self.window.set_ime_cursor_area(LogicalPosition::new(caret.x, caret.y), size);
        }
    }
}

fn to_modifiers(state: ModifiersState) -> Modifiers {
    // AltGr types characters: Windows reports it as Ctrl+Alt.
    let alt_gr = cfg!(windows) && state.control_key() && state.alt_key();
    Modifiers {
        shift: state.shift_key(),
        command: (state.control_key() || state.super_key()) && !alt_gr,
        alt: state.alt_key(),
    }
}
