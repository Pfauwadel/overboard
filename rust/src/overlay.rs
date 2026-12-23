//! Drawing mode: a transparent window over each screen, from the shortcut to Escape.

use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::NamedKey;
use winit::monitor::MonitorHandle;
use winit::window::{Window, WindowAttributes, WindowId, WindowLevel};

use crate::geom::{PixelRect, Size};
use crate::ink::canvas::Canvas;
use crate::ink::element::ElementRef;
use crate::ink::settings::ToolSettings;
use crate::ink::{picture, shortcuts};
use crate::paint::Picture;
use crate::ui::hud::Part;
use crate::ui::toolbar::{Entry, Toolbar};
use crate::ui::view::{Background, View};
use crate::ui::{self, Action};
use crate::window::foreground;
use crate::window::shell::{Request, Shell};
use crate::{input, screen};

/// Leaves time for the overlays to vanish from the screen before capturing it.
const CAPTURE_DELAY: Duration = Duration::from_millis(300);

const CLOSE: Entry = (Action::Close, "Quitter le dessin (Échap)", "M6 6 L18 18 M18 6 L6 18");
const EXTRA: [Entry; 2] = [
    (
        Action::SendToBoard,
        "Envoyer au tableau (Ctrl+B)",
        "M3 4 H21 V15 H3 Z M12 15 V20 M8 20 H16 M8.5 9.5 H15 M12.5 7 L15 9.5 L12.5 12",
    ),
    (
        Action::OpenBoard,
        "Ouvrir le tableau blanc, sans garder le dessin",
        "M3 4 H21 V16 H3 Z M12 2 V4 M9 16 L7 21 M15 16 L17 21 M7 12 L10 9 L12.5 11 L17 7",
    ),
];

/// A screen as sent to the board: its picture, if the platform allows one, and the annotations drawn over it.
pub struct ScreenCapture {
    pub screenshot: Option<Arc<Picture>>,
    /// The size of the screen in the unit of the annotations.
    pub size: Size,
    pub elements: Vec<ElementRef>,
}

/// A screen left with its annotations, to capture once the overlays are gone.
struct Annotated {
    area: PixelRect,
    scale: f64,
    size: Size,
    elements: Vec<ElementRef>,
}

/// Captures the screens. Blocks.
pub fn capture(screens: AnnotatedScreens) -> Vec<ScreenCapture> {
    std::thread::sleep(CAPTURE_DELAY);
    let grab = |s: Annotated| ScreenCapture { screenshot: screen::grab(s.area, s.scale), size: s.size, elements: s.elements };
    screens.0.into_iter().map(grab).collect()
}

pub struct AnnotatedScreens(Vec<Annotated>);

struct OverlayWindow {
    shell: Shell,
    area: PixelRect,
}

/// The windows of drawing mode. Dropping them leaves it.
pub struct Overlay {
    windows: Vec<OverlayWindow>,
}

fn area(monitor: &MonitorHandle) -> PixelRect {
    let (position, size) = (monitor.position(), monitor.size());
    PixelRect::new(position.x, position.y, size.width as i32, size.height as i32)
}

fn under_cursor(area: PixelRect, scale: f64) -> bool {
    input::cursor_position(scale).is_some_and(|(x, y)| area.contains(x, y))
}

fn attributes(monitor: &MonitorHandle) -> WindowAttributes {
    let attributes = Window::default_attributes()
        .with_title("Overboard")
        .with_decorations(false)
        .with_resizable(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
        .with_position(monitor.position())
        .with_inner_size(monitor.size());
    #[cfg(windows)]
    {
        use winit::platform::windows::WindowAttributesExtWindows;
        // Transparency comes from the layered window itself.
        attributes.with_skip_taskbar(true).with_undecorated_shadow(false)
    }
    #[cfg(target_os = "linux")]
    {
        use winit::window::Fullscreen;
        // The only way over panels, whatever the window manager.
        attributes.with_transparent(true).with_fullscreen(Some(Fullscreen::Borderless(Some(monitor.clone()))))
    }
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::WindowAttributesExtMacOS;
        attributes.with_transparent(true).with_has_shadow(false).with_accepts_first_mouse(true)
    }
}

/// Above the menu bar and the Dock, on whichever desktop is shown.
#[cfg(target_os = "macos")]
fn cover_everything(window: &Window) {
    use objc2_app_kit::{NSScreenSaverWindowLevel, NSView, NSWindowCollectionBehavior};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(RawWindowHandle::AppKit(handle)) = window.window_handle().map(|h| h.as_raw()) else { return };
    // SAFETY: winit's view, on the main thread.
    let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
    if let Some(window) = view.window() {
        window.setLevel(NSScreenSaverWindowLevel);
        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
    }
}

impl Overlay {
    /// Covers every screen; the tools are on the one under the cursor.
    pub fn open(event_loop: &ActiveEventLoop, settings: &ToolSettings) -> Option<Overlay> {
        let mut windows = Vec::new();
        for monitor in event_loop.available_monitors() {
            let area = area(&monitor);
            if area.is_empty() {
                continue;
            }
            let view = View::new(Canvas::new(false), Toolbar::new(Some(CLOSE), &EXTRA), Background::Screen);
            if let Some(shell) = Shell::new(event_loop, attributes(&monitor), view, true) {
                windows.push(OverlayWindow { shell, area });
            }
        }
        let target = windows.iter().position(|w| under_cursor(w.area, w.shell.window.scale_factor())).unwrap_or(0);
        for (i, OverlayWindow { shell, .. }) in windows.iter_mut().enumerate() {
            shell.view.toolbar.visible = i == target;
            if i == target {
                show_help(&mut shell.view);
            }
            // Before being shown, or whatever the window held first would flash.
            shell.update(event_loop, settings);
            shell.window.set_visible(true);
            #[cfg(target_os = "macos")]
            cover_everything(&shell.window);
        }
        foreground::bring(&windows.get(target)?.shell.window);
        Some(Overlay { windows })
    }

    pub fn owns(&self, id: WindowId) -> bool {
        self.windows.iter().any(|w| w.shell.id() == id)
    }

    /// Returns what the user asks for that is not about drawing.
    pub fn event(&mut self, id: WindowId, event: WindowEvent, settings: &mut ToolSettings) -> Option<Action> {
        let window = self.windows.iter_mut().find(|w| w.shell.id() == id)?;
        let request = window.shell.event(event, settings)?;
        let canvas = &mut window.shell.view.canvas;
        match request {
            Request::Action(action) => ui::apply(action, settings, canvas),
            Request::Key(key) if key.modifiers.command && key.character() == Some('b') => Some(Action::SendToBoard),
            Request::Key(key) if shortcuts::handle(&key, settings, canvas) => None,
            Request::Key(key) if key.named() == Some(NamedKey::Escape) => self.escape().then_some(Action::Close),
            Request::Dropped(file, position) => {
                canvas.add_pictures(&picture::load(&[file]), position, settings);
                None
            }
            Request::Close => Some(Action::Close),
            Request::Key(_) | Request::KeyReleased(_) | Request::LostFocus => None,
        }
    }

    /// Escape validates the text being typed, or cancels cropping. Otherwise it leaves drawing mode: returns whether to.
    pub fn escape(&mut self) -> bool {
        let mut canvases = self.windows.iter_mut().map(|w| &mut w.shell.view.canvas);
        match canvases.find(|c| c.is_editing_text() || c.is_cropping()) {
            Some(canvas) if canvas.is_editing_text() => canvas.commit_text(),
            Some(canvas) => canvas.end_crop(false),
            None => return true,
        }
        false
    }

    pub fn update(&mut self, event_loop: &ActiveEventLoop, settings: &ToolSettings) -> Option<Instant> {
        self.windows.iter_mut().filter_map(|w| w.shell.update(event_loop, settings)).min()
    }

    /// Leaves drawing mode with every annotated screen, or the one under the cursor.
    pub fn into_annotated(mut self) -> AnnotatedScreens {
        self.windows.iter_mut().for_each(|w| w.shell.view.canvas.commit_text());
        self.windows.sort_by_key(|w| w.area.x);
        if self.windows.iter().any(|w| !w.shell.view.canvas.elements().is_empty()) {
            self.windows.retain(|w| !w.shell.view.canvas.elements().is_empty());
        } else {
            let under = self.windows.iter().position(|w| under_cursor(w.area, w.shell.window.scale_factor()));
            self.windows = vec![self.windows.swap_remove(under.unwrap_or(0))];
        }
        let annotate = |w: &OverlayWindow| {
            let (scale, pixels) = (w.shell.window.scale_factor(), w.shell.view.pixels());
            let size = Size { width: f64::from(pixels.width()) / scale, height: f64::from(pixels.height()) / scale };
            Annotated { area: w.area, scale, size, elements: w.shell.view.canvas.elements().to_vec() }
        };
        AnnotatedScreens(self.windows.iter().map(annotate).collect())
    }
}

fn show_help(view: &mut View) {
    view.hud.show(
        Duration::from_millis(3500),
        &[
            Part::Key("Échap"),
            Part::Text("quitter"),
            Part::Key("P S G T L F R E"),
            Part::Text("outils"),
            Part::Key("K"),
            Part::Text("laser"),
            Part::Key("O"),
            Part::Text("projecteur"),
            Part::Key("1–6"),
            Part::Text("couleurs"),
            Part::Key("Molette"),
            Part::Text("taille"),
            Part::Key("Ctrl+B"),
            Part::Text("vers le tableau"),
        ],
    );
}
