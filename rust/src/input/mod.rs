//! What Overboard listens to whichever application has focus: the shortcut, the mouse's side buttons, and Escape
//! while drawing. None of them reaches the other applications.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;
#[cfg(windows)]
#[path = "windows.rs"]
mod platform;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

pub const TOGGLE_LABEL: &str = "Ctrl+Shift+D";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The drawing shortcut, or its mouse button.
    Toggle,
    /// The board's mouse button.
    Board,
    Escape,
    /// The shortcut cannot work.
    Failed,
}

/// Read by the thread that listens.
#[derive(Default)]
struct Shared {
    drawing: AtomicBool,
    toggle_button: AtomicU8,
    board_button: AtomicU8,
}

impl Shared {
    /// What a side button (4 or 5) does.
    fn button(&self, button: u8) -> Option<Event> {
        if button == self.toggle_button.load(Ordering::Relaxed) {
            Some(Event::Toggle)
        } else if button == self.board_button.load(Ordering::Relaxed) {
            Some(Event::Board)
        } else {
            None
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn is_drawing(&self) -> bool {
        self.drawing.load(Ordering::Relaxed)
    }
}

pub struct GlobalInput {
    shared: Arc<Shared>,
    platform: platform::Listener,
}

impl GlobalInput {
    /// `send` is called from another thread and must be quick: it can delay every input of the system.
    pub fn start(send: impl Fn(Event) + Send + Sync + 'static) -> GlobalInput {
        let shared = Arc::new(Shared::default());
        GlobalInput { platform: platform::Listener::start(shared.clone(), Box::new(send)), shared }
    }

    /// Side buttons as numbered in the preferences, 0 for none.
    pub fn set_buttons(&self, toggle: u8, board: u8) {
        self.shared.toggle_button.store(toggle, Ordering::Relaxed);
        self.shared.board_button.store(board, Ordering::Relaxed);
        self.platform.changed(&self.shared);
    }

    /// Escape is only taken while drawing.
    pub fn set_drawing(&self, drawing: bool) {
        self.shared.drawing.store(drawing, Ordering::Relaxed);
        self.platform.changed(&self.shared);
    }
}

type Sender = Box<dyn Fn(Event) + Send + Sync>;

/// Where the pointer is on the screens, in pixels. macOS counts in points: `scale` is that of the screen considered.
pub fn cursor_position(scale: f64) -> Option<(i32, i32)> {
    platform::cursor_position(scale)
}
