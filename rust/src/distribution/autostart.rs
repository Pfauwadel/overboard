//! Starts Overboard with the user's session: the Run registry key on Windows, a LaunchAgent on macOS, an XDG
//! autostart entry on Linux. Points to the running executable.

use std::io;

use super::app_info::executable;

/// Whether this executable is set to start with the session (an entry for an older copy does not count).
pub fn is_enabled() -> bool {
    executable().is_some_and(|e| platform::is_enabled(&e))
}

/// Returns whether the change was made.
pub fn set(enabled: bool) -> bool {
    executable().is_some_and(|e| platform::set(&e, enabled).is_ok())
}

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::distribution::registry;

    const NAME: &str = "Overboard";
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    pub fn is_enabled(executable: &str) -> bool {
        registry::read(RUN_KEY, NAME).is_some_and(|command| command == format!("\"{executable}\""))
    }

    pub fn set(executable: &str, enabled: bool) -> io::Result<()> {
        if enabled {
            registry::write(RUN_KEY, NAME, &format!("\"{executable}\""))
        } else {
            registry::delete_value(RUN_KEY, NAME)
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::distribution::app_info::{folder, home};

    fn entry() -> PathBuf {
        if cfg!(target_os = "macos") {
            home().join("Library/LaunchAgents/io.github.pfauwadel.overboard.plist")
        } else {
            folder("XDG_CONFIG_HOME").unwrap_or_else(|| home().join(".config")).join("autostart/overboard.desktop")
        }
    }

    fn content(executable: &str) -> String {
        if cfg!(target_os = "macos") {
            let executable = executable.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>io.github.pfauwadel.overboard</string>
  <key>ProgramArguments</key><array><string>{executable}</string></array>
  <key>RunAtLoad</key><true/>
</dict>
</plist>
"#
            )
        } else {
            format!(
                r#"[Desktop Entry]
Type=Application
Name=Overboard
Comment=Dessiner sur l'écran et tableau blanc
Exec="{executable}"
X-GNOME-Autostart-enabled=true
"#
            )
        }
    }

    pub fn is_enabled(executable: &str) -> bool {
        fs::read_to_string(entry()).is_ok_and(|text| text.contains(executable))
    }

    pub fn set(executable: &str, enabled: bool) -> io::Result<()> {
        let entry = entry();
        if !enabled {
            return fs::remove_file(entry).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
        }
        if let Some(folder) = entry.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(entry, content(executable))
    }
}
