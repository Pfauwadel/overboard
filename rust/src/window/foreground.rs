//! Brings a window in front of the active application when asked from a global shortcut or mouse button.

use winit::window::Window;

/// The window's handle.
#[cfg(windows)]
pub fn handle(window: &Window) -> Option<windows_sys::Win32::Foundation::HWND> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as _),
        _ => None,
    }
}

/// Whether the window is the one the user works in.
pub fn contains(window: &Window) -> bool {
    #[cfg(windows)]
    if let Some(handle) = handle(window) {
        return unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() } == handle;
    }
    window.has_focus()
}

pub fn bring(window: &Window) {
    // Windows only lets the process that received the last input take the foreground, and the hook does not
    // count: an empty input event makes Overboard that process (as PowerToys does).
    #[cfg(windows)]
    if let Some(handle) = handle(window) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
        use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
        unsafe {
            let input = INPUT { r#type: INPUT_MOUSE, ..std::mem::zeroed() };
            SendInput(1, &input, size_of::<INPUT>() as i32);
            SetForegroundWindow(handle);
        }
        return;
    }
    window.focus_window();
}
