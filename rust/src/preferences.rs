//! Preferences kept between runs, in settings.json next to the board's autosave: the .NET version's own file.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::distribution::app_info;

/// A side button of the mouse, by the number the file gives it: 4 goes back, 5 forward, 0 is none.
pub const NONE: u8 = 0;
pub const BACK: u8 = 4;
pub const FORWARD: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub struct Preferences {
    /// Switches drawing mode on and off, from anywhere.
    pub toggle_mouse_button: u8,
    /// Shows the board or puts it away, from anywhere.
    pub board_mouse_button: u8,
    /// Whether to ask GitHub daily for a newer release: Overboard's only network access.
    pub check_for_updates: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Preferences { toggle_mouse_button: FORWARD, board_mouse_button: BACK, check_for_updates: true }
    }
}

fn path() -> PathBuf {
    app_info::data_directory().join("settings.json")
}

impl Preferences {
    fn parse(json: &[u8]) -> Preferences {
        let mut preferences: Preferences = serde_json::from_slice(json).unwrap_or_default();
        // Drawing keeps its button when settings from before the board button chose the same one.
        if preferences.board_mouse_button == preferences.toggle_mouse_button {
            preferences.board_mouse_button = NONE;
        }
        preferences
    }

    pub fn load() -> Preferences {
        fs::read(path()).map_or_else(|_| Preferences::default(), |json| Preferences::parse(&json))
    }

    /// Preferences are a convenience: if they cannot be written, Overboard keeps running with the current ones.
    pub fn save(&self) {
        let _ = fs::create_dir_all(app_info::data_directory());
        if let Ok(json) = serde_json::to_vec(self) {
            let _ = fs::write(path(), json);
        }
    }

    /// A button does one thing: choosing it for one frees it from the other.
    pub fn choose(&mut self, for_board: bool, button: u8) {
        let (chosen, other) = if for_board {
            (&mut self.board_mouse_button, &mut self.toggle_mouse_button)
        } else {
            (&mut self.toggle_mouse_button, &mut self.board_mouse_button)
        };
        *chosen = button;
        if *other == button {
            *other = NONE;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_the_one_of_the_dotnet_version() {
        let json = r#"{"ToggleMouseButton":5,"BoardMouseButton":4,"CheckForUpdates":true}"#;
        assert_eq!(serde_json::to_string(&Preferences::default()).unwrap(), json);
        assert_eq!(Preferences::parse(json.as_bytes()), Preferences::default());
        assert_eq!(Preferences::parse(b"damaged"), Preferences::default());
        let same = Preferences::parse(br#"{"ToggleMouseButton":4}"#);
        assert_eq!((same.toggle_mouse_button, same.board_mouse_button), (BACK, NONE));
    }

    #[test]
    fn a_button_does_one_thing() {
        let mut p = Preferences::default();
        p.choose(true, FORWARD);
        assert_eq!((p.toggle_mouse_button, p.board_mouse_button), (NONE, FORWARD));
        p.choose(true, NONE);
        assert_eq!((p.toggle_mouse_button, p.board_mouse_button), (NONE, NONE));
    }
}
