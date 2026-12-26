//! X11 key and button grabs. Under Wayland, they only work while an X11 application has focus: the compositor keeps
//! the rest for itself.

use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock};

use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::Event as XEvent;
use x11rb::protocol::xkb::{self, ConnectionExt as _, PerClientFlag};
use x11rb::protocol::xproto::{ButtonIndex, ConnectionExt as _, EventMask, GrabMode, Keycode, ModMask, Window};
use x11rb::rust_connection::RustConnection;

use super::{Event, Sender, Shared};

const KEYSYM_D: u32 = 0x64;
const KEYSYM_ESCAPE: u32 = 0xff1b;
/// Caps Lock and Num Lock do not change the shortcut, but X11 tells them apart.
fn locks() -> [ModMask; 4] {
    [ModMask::default(), ModMask::LOCK, ModMask::M2, ModMask::LOCK | ModMask::M2]
}

pub struct Listener {
    display: Option<Arc<Display>>,
}

struct Display {
    connection: RustConnection,
    root: Window,
}

impl Display {
    fn open() -> Option<Display> {
        let (connection, screen) = RustConnection::connect(None).ok()?;
        let root = connection.setup().roots[screen].root;
        Some(Display { connection, root })
    }

    fn keycodes(&self, keysym: u32) -> Vec<Keycode> {
        let setup = self.connection.setup();
        let (first, count) = (setup.min_keycode, setup.max_keycode - setup.min_keycode + 1);
        let mapping = self.connection.get_keyboard_mapping(first, count).ok().and_then(|c| c.reply().ok());
        let Some(mapping) = mapping else { return Vec::new() };
        let per_key = usize::from(mapping.keysyms_per_keycode).max(1);
        // The first symbol is the one without modifiers.
        let of_key = mapping.keysyms.chunks(per_key).enumerate();
        of_key.filter(|(_, symbols)| symbols.first() == Some(&keysym)).map(|(i, _)| first + i as u8).collect()
    }

    fn grab_shortcut(&self) -> Result<Vec<Keycode>, ReplyError> {
        let keys = self.keycodes(KEYSYM_D);
        for key in &keys {
            for lock in locks() {
                let modifiers = ModMask::CONTROL | ModMask::SHIFT | lock;
                self.connection.grab_key(false, self.root, modifiers, *key, GrabMode::ASYNC, GrabMode::ASYNC)?.check()?;
            }
        }
        Ok(keys)
    }
}

impl Listener {
    pub fn start(shared: Arc<Shared>, send: Sender) -> Listener {
        let Some(display) = Display::open().map(Arc::new) else {
            send(Event::Failed);
            return Listener { display: None };
        };
        let listening = display.clone();
        std::thread::spawn(move || {
            // Released keys are then told apart from repeated ones.
            let xkb = &listening.connection;
            let repeat = PerClientFlag::DETECTABLE_AUTO_REPEAT;
            if xkb.xkb_use_extension(1, 0).is_ok_and(|c| c.reply().is_ok()) {
                let device = u16::from(xkb::ID::USE_CORE_KBD);
                let none = xkb::BoolCtrl::default();
                let _ = xkb.xkb_per_client_flags(device, repeat, repeat, none, none, none).map(|c| c.reply());
            }
            listen(&listening, &shared, &send);
        });
        Listener { display: Some(display) }
    }

    pub fn changed(&self, shared: &Shared) {
        let Some(Display { connection, root }) = self.display.as_deref() else { return };
        let root = *root;
        for (number, index) in [(4, 8u8), (5, 9)] {
            // Back is button 8 and forward button 9: 4 and 5 are the wheel.
            let index = ButtonIndex::from(index);
            let _ = if shared.button(number).is_some() {
                let events = EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE;
                let mode = GrabMode::ASYNC;
                connection
                    .grab_button(false, root, events, mode, mode, x11rb::NONE, x11rb::NONE, index, ModMask::ANY)
                    .map(|c| c.ignore_error())
            } else {
                connection.ungrab_button(index, root, ModMask::ANY).map(|c| c.ignore_error())
            };
        }
        for key in self.display.as_deref().map(|d| d.keycodes(KEYSYM_ESCAPE)).unwrap_or_default() {
            for lock in locks() {
                let _ = if shared.drawing.load(Ordering::Relaxed) {
                    connection
                        .grab_key(false, root, lock, key, GrabMode::ASYNC, GrabMode::ASYNC)
                        .map(|c| c.ignore_error())
                } else {
                    connection.ungrab_key(key, root, lock).map(|c| c.ignore_error())
                };
            }
        }
        let _ = connection.flush();
    }
}

fn listen(display: &Display, shared: &Shared, send: &Sender) {
    let mut shortcut = display.grab_shortcut().unwrap_or_default();
    if shortcut.is_empty() {
        // Another application has it.
        send(Event::Failed);
    }
    let mut held = false;
    while let Ok(event) = display.connection.wait_for_event() {
        match event {
            XEvent::KeyPress(e) if shortcut.contains(&e.detail) => {
                if !std::mem::replace(&mut held, true) {
                    send(Event::Toggle);
                }
            }
            // The only other key grabbed.
            XEvent::KeyPress(_) => send(Event::Escape),
            XEvent::KeyRelease(e) if shortcut.contains(&e.detail) => held = false,
            XEvent::ButtonPress(e) => {
                shared.button(if e.detail == 8 { 4 } else { 5 }).into_iter().for_each(send);
            }
            // The keyboard layout changed, and D may be elsewhere.
            XEvent::MappingNotify(_) => {
                let _ = display.connection.ungrab_key(0u8, display.root, ModMask::ANY);
                shortcut = display.grab_shortcut().unwrap_or_default();
            }
            _ => {}
        }
    }
}

pub fn cursor_position(_scale: f64) -> Option<(i32, i32)> {
    static DISPLAY: LazyLock<Option<Display>> = LazyLock::new(Display::open);
    let display = DISPLAY.as_ref()?;
    let pointer = display.connection.query_pointer(display.root).ok()?.reply().ok()?;
    Some((i32::from(pointer.root_x), i32::from(pointer.root_y)))
}
