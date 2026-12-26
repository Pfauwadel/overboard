//! A key press, free of any windowing detail: what shortcuts and the text editor work with.

use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey, SmolStr};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    /// Ctrl, or Cmd on macOS.
    pub command: bool,
    pub alt: bool,
}

#[derive(Clone, Debug)]
pub struct KeyPress {
    /// What the key gives without modifiers: `d` for Ctrl+Shift+D.
    pub key: Key,
    pub physical: PhysicalKey,
    /// The text typed, dead keys included.
    pub text: Option<SmolStr>,
    pub modifiers: Modifiers,
}

impl KeyPress {
    pub fn named(&self) -> Option<NamedKey> {
        if let Key::Named(named) = self.key { Some(named) } else { None }
    }

    /// The letter or sign on the key, in lower case.
    pub fn character(&self) -> Option<char> {
        let Key::Character(text) = &self.key else { return None };
        let mut chars = text.chars();
        let first = chars.next()?.to_lowercase().next();
        if chars.next().is_none() { first } else { None }
    }

    /// The digit at this place on the keyboard: digits need Shift on AZERTY keyboards.
    pub fn digit(&self) -> Option<usize> {
        let PhysicalKey::Code(code) = self.physical else { return None };
        Some(match code {
            KeyCode::Digit0 | KeyCode::Numpad0 => 0,
            KeyCode::Digit1 | KeyCode::Numpad1 => 1,
            KeyCode::Digit2 | KeyCode::Numpad2 => 2,
            KeyCode::Digit3 | KeyCode::Numpad3 => 3,
            KeyCode::Digit4 | KeyCode::Numpad4 => 4,
            KeyCode::Digit5 | KeyCode::Numpad5 => 5,
            KeyCode::Digit6 | KeyCode::Numpad6 => 6,
            _ => return None,
        })
    }

    pub fn is_plus(&self) -> bool {
        matches!(self.character(), Some('+' | '=')) || self.physical == PhysicalKey::Code(KeyCode::NumpadAdd)
    }

    pub fn is_minus(&self) -> bool {
        matches!(self.character(), Some('-')) || self.physical == PhysicalKey::Code(KeyCode::NumpadSubtract)
    }

    #[cfg(test)]
    pub fn typed(character: char, modifiers: Modifiers) -> KeyPress {
        let text = SmolStr::new(character.to_string());
        KeyPress {
            key: Key::Character(text.clone()),
            physical: PhysicalKey::Code(KeyCode::F35),
            text: Some(text),
            modifiers,
        }
    }

    #[cfg(test)]
    pub fn pressed(named: NamedKey, modifiers: Modifiers) -> KeyPress {
        KeyPress { key: Key::Named(named), physical: PhysicalKey::Code(KeyCode::F35), text: None, modifiers }
    }
}
