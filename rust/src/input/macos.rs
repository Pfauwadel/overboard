//! An event tap. macOS asks the user to allow it (Accessibility) the first time.

use std::sync::Arc;
use std::time::Duration;

use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::runloop::{CFRunLoop, kCFRunLoopDefaultMode};
use core_foundation::string::CFString;
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType,
    CallbackResult, EventField,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

use super::{Event, Sender, Shared};

/// The place of the keys on the keyboard: D is at the same one on AZERTY and QWERTY.
const KEY_D: i64 = 2;
const KEY_ESCAPE: i64 = 53;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
}

fn is_allowed(ask: bool) -> bool {
    let key = CFString::from_static_string("AXTrustedCheckOptionPrompt");
    let options = CFDictionary::from_CFType_pairs(&[(key.as_CFType(), CFBoolean::from(ask).as_CFType())]);
    unsafe { AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) }
}

pub struct Listener;

impl Listener {
    pub fn start(shared: Arc<Shared>, send: Sender) -> Listener {
        std::thread::spawn(move || {
            if !is_allowed(true) {
                send(Event::Failed);
                // Once allowed, the shortcut works without starting Overboard again.
                while !is_allowed(false) {
                    std::thread::sleep(Duration::from_secs(2));
                }
            }
            let events = vec![CGEventType::KeyDown, CGEventType::OtherMouseDown, CGEventType::OtherMouseUp];
            let send = Arc::new(send);
            let (sender, on_event) = (send.clone(), shared);
            let tap = CGEventTap::new(
                CGEventTapLocation::Session,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                events,
                move |_, kind, event| {
                    if handle(&on_event, &sender, kind, event) { CallbackResult::Drop } else { CallbackResult::Keep }
                },
            );
            let Some((tap, source)) = tap.ok().and_then(|t| t.mach_port().create_runloop_source(0).ok().map(|s| (t, s))) else {
                return send(Event::Failed);
            };
            let mode = unsafe { kCFRunLoopDefaultMode };
            CFRunLoop::get_current().add_source(&source, mode);
            loop {
                // macOS disables taps it finds slow, for good unless asked again.
                tap.enable();
                CFRunLoop::run_in_mode(mode, Duration::from_secs(5), false);
            }
        });
        Listener
    }

    pub fn changed(&self, _: &Shared) {}
}

/// Returns whether the event is for Overboard only.
fn handle(shared: &Shared, send: &Sender, kind: CGEventType, event: &CGEvent) -> bool {
    match kind {
        CGEventType::KeyDown => {
            let key = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
            let repeated = event.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT) != 0;
            let shortcut = CGEventFlags::CGEventFlagControl | CGEventFlags::CGEventFlagShift;
            if key == KEY_D && event.get_flags().contains(shortcut) {
                if !repeated {
                    send(Event::Toggle);
                }
                return true;
            }
            if key == KEY_ESCAPE && shared.is_drawing() {
                send(Event::Escape);
                return true;
            }
            false
        }
        CGEventType::OtherMouseDown | CGEventType::OtherMouseUp => {
            // 3 goes back and 4 forward.
            let number = event.get_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER);
            if !(3..=4).contains(&number) {
                return false;
            }
            let action = shared.button(number as u8 + 1);
            if let (Some(action), CGEventType::OtherMouseDown) = (action, kind) {
                send(action);
            }
            action.is_some()
        }
        _ => false,
    }
}

pub fn cursor_position(scale: f64) -> Option<(i32, i32)> {
    let source = CGEventSource::new(CGEventSourceStateID::CombinedSessionState).ok()?;
    let position = CGEvent::new(source).ok()?.location();
    Some(((position.x * scale) as i32, (position.y * scale) as i32))
}
