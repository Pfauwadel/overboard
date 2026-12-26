use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub const REPOSITORY: &str = "Pfauwadel/overboard";
pub const RELEASES_URL: &str = "https://github.com/Pfauwadel/overboard/releases";

/// From the release tag for published builds, otherwise the package's own.
pub const VERSION: &str = match option_env!("OVERBOARD_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

/// A folder named by an environment variable, unless it is empty.
pub fn folder(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// Where the board's autosave and the preferences live. The OVERBOARD_DATA environment variable points it
/// elsewhere, for a separate, isolated Overboard (tests, portable use).
pub fn data_directory() -> &'static Path {
    static DIRECTORY: LazyLock<PathBuf> = LazyLock::new(|| {
        if let Some(custom) = folder("OVERBOARD_DATA") {
            return std::path::absolute(&custom).unwrap_or(custom);
        }
        let local = if cfg!(windows) {
            folder("LOCALAPPDATA").unwrap_or_else(|| home().join("AppData").join("Local"))
        } else if cfg!(target_os = "macos") {
            home().join("Library").join("Application Support")
        } else {
            data_home()
        };
        local.join("Overboard")
    });
    &DIRECTORY
}

/// The user's XDG data folder.
pub fn data_home() -> PathBuf {
    folder("XDG_DATA_HOME").unwrap_or_else(|| home().join(".local").join("share"))
}

/// This executable, as other programs have to call it.
pub fn executable() -> Option<String> {
    std::env::current_exe().ok()?.into_os_string().into_string().ok()
}

/// Opens a web page in the default browser.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let (verb, url) = (super::registry::wide("open"), super::registry::wide(url));
        let none = std::ptr::null();
        unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), url.as_ptr(), none, none, SW_SHOWNORMAL) };
    }
    #[cfg(not(windows))]
    {
        use std::process::{Command, Stdio};
        let tool = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        let child = Command::new(tool).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Ok(mut child) = child {
            std::thread::spawn(move || child.wait());
        }
    }
}
