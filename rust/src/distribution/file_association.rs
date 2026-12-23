//! Opens .overboard files with this executable on double-click, for the current user only (no administrator
//! rights): the user's registry classes on Windows, the user's MIME database on Linux.
//! On macOS, Overboard.app declares the file type itself (Info.plist).

use super::app_info::executable;

/// Whether .overboard files open with this executable (an association with an older copy does not count).
/// None where Overboard does not register the file type itself.
pub fn is_registered() -> Option<bool> {
    if cfg!(target_os = "macos") { None } else { Some(platform::is_registered(&executable()?)) }
}

/// Registers or removes the association. Returns whether the change was made.
pub fn set(registered: bool) -> bool {
    let done = |executable: String| {
        if registered { platform::register(&executable) } else { platform::unregister() }
    };
    executable().is_some_and(|e| done(e).is_ok())
}

#[cfg(windows)]
mod platform {
    use std::io;

    use crate::distribution::registry;

    const EXTENSION: &str = r"Software\Classes\.overboard";
    const PROG_ID: &str = "Overboard.Board";
    const TYPE: &str = r"Software\Classes\Overboard.Board";

    fn command_key() -> String {
        format!(r"{TYPE}\shell\open\command")
    }

    fn command(executable: &str) -> String {
        format!("\"{executable}\" \"%1\"")
    }

    pub fn is_registered(executable: &str) -> bool {
        registry::read(&command_key(), "").is_some_and(|c| c == command(executable))
    }

    pub fn register(executable: &str) -> io::Result<()> {
        registry::write(EXTENSION, "", PROG_ID)?;
        registry::write(EXTENSION, "Content Type", "application/json")?;
        registry::write(TYPE, "", "Tableau Overboard")?;
        registry::write(&format!(r"{TYPE}\DefaultIcon"), "", &format!("\"{executable}\",0"))?;
        registry::write(&command_key(), "", &command(executable))?;
        registry::associations_changed();
        Ok(())
    }

    pub fn unregister() -> io::Result<()> {
        registry::delete_key(TYPE)?;
        // Only forget the extension if it still points to Overboard.
        if registry::read(EXTENSION, "").is_some_and(|id| id == PROG_ID) {
            registry::delete_key(EXTENSION)?;
        }
        registry::associations_changed();
        Ok(())
    }
}

#[cfg(not(windows))]
mod platform {
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::{fs, io};

    use crate::distribution::app_info::data_home;

    const MIME_TYPE: &str = "application/x-overboard";

    fn mime_package() -> PathBuf {
        data_home().join("mime/packages/overboard.xml")
    }

    fn desktop_entry() -> PathBuf {
        data_home().join("applications/overboard.desktop")
    }

    pub fn is_registered(executable: &str) -> bool {
        mime_package().exists() && fs::read_to_string(desktop_entry()).is_ok_and(|text| text.contains(executable))
    }

    fn write(path: PathBuf, content: String) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(path, content)
    }

    pub fn register(executable: &str) -> io::Result<()> {
        let package = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
  <mime-type type="{MIME_TYPE}">
    <comment>Tableau Overboard</comment>
    <glob pattern="*.overboard"/>
  </mime-type>
</mime-info>
"#
        );
        let entry = format!(
            r#"[Desktop Entry]
Type=Application
Name=Overboard
Comment=Dessiner sur l'écran et tableau blanc
Exec="{executable}" %f
MimeType={MIME_TYPE};
Terminal=false
"#
        );
        write(mime_package(), package)?;
        write(desktop_entry(), entry)?;
        refresh();
        run("xdg-mime", &["default", "overboard.desktop", MIME_TYPE]);
        Ok(())
    }

    pub fn unregister() -> io::Result<()> {
        for file in [mime_package(), desktop_entry()] {
            fs::remove_file(file).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })?;
        }
        refresh();
        Ok(())
    }

    fn refresh() {
        run("update-mime-database", &[&data_home().join("mime").to_string_lossy()]);
        run("update-desktop-database", &[&data_home().join("applications").to_string_lossy()]);
    }

    /// Runs a desktop integration tool if it is installed; desktops without it simply skip the step.
    fn run(tool: &str, arguments: &[&str]) {
        let _ = Command::new(tool).args(arguments).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}
