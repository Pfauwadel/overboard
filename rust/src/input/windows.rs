use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_D, VK_ESCAPE, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use super::{Event, Sender, Shared};

struct Context {
    shared: Arc<Shared>,
    send: Sender,
    /// The shortcut is held: Windows repeats keys.
    held: AtomicBool,
}

/// Windows gives hooks nothing of ours.
static CONTEXT: OnceLock<Context> = OnceLock::new();

pub struct Listener;

impl Listener {
    pub fn start(shared: Arc<Shared>, send: Sender) -> Listener {
        if CONTEXT.set(Context { shared, send, held: AtomicBool::new(false) }).is_ok() {
            // Hooks run on the thread that set them, which has to handle messages: not that of the windows, or a
            // long drawing would delay every key and mouse movement of the system.
            std::thread::spawn(|| unsafe {
                let module = GetModuleHandleW(std::ptr::null());
                let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module, 0);
                let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), module, 0);
                if (keyboard.is_null() || mouse.is_null())
                    && let Some(context) = CONTEXT.get()
                {
                    (context.send)(Event::Failed);
                }
                let mut message = std::mem::zeroed();
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {}
            });
        }
        Listener
    }

    pub fn changed(&self, _: &Shared) {}
}

fn is_down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

/// Returns whether the event is for Overboard only.
fn key(context: &Context, code: u16, pressed: bool) -> bool {
    if code == VK_D {
        if !pressed {
            context.held.store(false, Ordering::Relaxed);
        } else if is_down(VK_CONTROL) && is_down(VK_SHIFT) {
            if !context.held.swap(true, Ordering::Relaxed) {
                (context.send)(Event::Toggle);
            }
            return true;
        }
    } else if code == VK_ESCAPE && pressed && context.shared.is_drawing() {
        (context.send)(Event::Escape);
        return true;
    }
    false
}

unsafe extern "system" fn on_key(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(context) = CONTEXT.get()
    {
        // SAFETY: what Windows gives keyboard hooks for this code.
        let event = unsafe { &*(data as *const KBDLLHOOKSTRUCT) };
        if key(context, event.vkCode as u16, matches!(message as u32, WM_KEYDOWN | WM_SYSKEYDOWN)) {
            return 1;
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, message, data) }
}

unsafe extern "system" fn on_mouse(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && matches!(message as u32, WM_XBUTTONDOWN | WM_XBUTTONUP)
        && let Some(context) = CONTEXT.get()
    {
        // SAFETY: what Windows gives mouse hooks for this code.
        let event = unsafe { &*(data as *const MSLLHOOKSTRUCT) };
        let button = match (event.mouseData >> 16) as u16 {
            XBUTTON1 => 4,
            XBUTTON2 => 5,
            _ => 0,
        };
        // Neither press nor release reaches the application under the cursor (a browser would go forward).
        if button != 0
            && let Some(event) = context.shared.button(button)
        {
            if message as u32 == WM_XBUTTONDOWN {
                (context.send)(event);
            }
            return 1;
        }
    }
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, message, data) }
}

pub fn cursor_position(_scale: f64) -> Option<(i32, i32)> {
    let mut point = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut point) } != 0).then_some((point.x, point.y))
}
