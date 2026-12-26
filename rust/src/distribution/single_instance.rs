//! One Overboard per user and data directory. A later launch hands its file (or nothing, meaning "show the board")
//! to the running instance through a channel only the same user can open, then exits.
//!
//! On Windows, the names are those of the .NET version: the two do not run on the same data together.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

/// Held as long as Overboard runs.
pub struct SingleInstance(platform::Instance);

impl SingleInstance {
    /// None if Overboard already runs.
    pub fn acquire() -> Option<SingleInstance> {
        platform::Instance::acquire().map(SingleInstance)
    }

    /// Sends the file given on the command line, if any, to the running instance. Returns whether it got it.
    pub fn forward(file: Option<PathBuf>) -> bool {
        let line = file.and_then(|f| f.into_os_string().into_string().ok()).unwrap_or_default() + "\n";
        // The running instance may still be starting: retry for a few seconds.
        for _ in 0..20 {
            if platform::connect().is_ok_and(|mut channel| channel.write_all(line.as_bytes()).is_ok()) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        false
    }

    /// Receives later launches, on another thread: their file, or None to just show Overboard.
    pub fn listen(&self, launched: impl Fn(Option<PathBuf>) + Send + 'static) {
        self.0.listen(move |channel| {
            let mut line = String::new();
            // More than any path: whoever sends more is not Overboard.
            if BufReader::new(channel.take(1 << 17)).read_line(&mut line).is_ok() {
                launched(parse(&line));
            }
        });
    }
}

fn parse(line: &str) -> Option<PathBuf> {
    // The .NET version starts with a byte order mark.
    let line = line.trim_start_matches('\u{feff}').trim_end_matches(['\r', '\n']);
    (!line.trim().is_empty()).then(|| PathBuf::from(line))
}

#[cfg(windows)]
mod platform {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::io::FromRawHandle;
    use std::ptr::null;

    use sha2::{Digest, Sha256};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_INBOUND;
    use windows_sys::Win32::System::Pipes::*;
    use windows_sys::Win32::System::Threading::CreateMutexW;

    use crate::distribution::app_info::data_directory;
    use crate::distribution::registry::wide;

    fn name() -> String {
        let user = std::env::var("USERNAME").unwrap_or_default();
        let hash = Sha256::digest(data_directory().to_string_lossy().to_uppercase());
        let hash: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
        format!("overboard-{user}-{hash}")
    }

    pub struct Instance {
        mutex: HANDLE,
    }

    impl Instance {
        pub fn acquire() -> Option<Instance> {
            unsafe {
                let mutex = CreateMutexW(null(), 1, wide(&name()).as_ptr());
                if mutex.is_null() || GetLastError() == ERROR_ALREADY_EXISTS {
                    if !mutex.is_null() {
                        CloseHandle(mutex);
                    }
                    return None;
                }
                Some(Instance { mutex })
            }
        }

        pub fn listen(&self, received: impl Fn(File) + Send + 'static) {
            let path = wide(&pipe());
            std::thread::spawn(move || {
                loop {
                    // Without other security, only this user and administrators can write to it.
                    let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
                    let pipe = unsafe { CreateNamedPipeW(path.as_ptr(), PIPE_ACCESS_INBOUND, mode, 1, 0, 4096, 0, null()) };
                    if pipe == INVALID_HANDLE_VALUE {
                        return;
                    }
                    let connected = unsafe {
                        ConnectNamedPipe(pipe, std::ptr::null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED
                    };
                    // SAFETY: a handle of our own, closed with the file.
                    let file = unsafe { File::from_raw_handle(pipe) };
                    if connected {
                        received(file);
                    }
                }
            });
        }
    }

    impl Drop for Instance {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.mutex) };
        }
    }

    fn pipe() -> String {
        format!(r"\\.\pipe\{}", name())
    }

    pub fn connect() -> io::Result<File> {
        OpenOptions::new().write(true).open(pipe())
    }
}

#[cfg(not(windows))]
mod platform {
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::time::Duration;

    use crate::distribution::app_info::data_directory;

    pub struct Instance {
        /// Locked: the system unlocks it when Overboard ends, however it does.
        _lock: Option<File>,
    }

    fn socket() -> PathBuf {
        data_directory().join("overboard.socket")
    }

    impl Instance {
        pub fn acquire() -> Option<Instance> {
            let _ = fs::create_dir_all(data_directory());
            let open = OpenOptions::new().create(true).truncate(false).write(true).open(data_directory().join("overboard.lock"));
            // Where files cannot be locked, starting twice is better than never.
            match open {
                Ok(file) => match file.try_lock() {
                    Err(fs::TryLockError::WouldBlock) => None,
                    _ => Some(Instance { _lock: Some(file) }),
                },
                Err(_) => Some(Instance { _lock: None }),
            }
        }

        pub fn listen(&self, received: impl Fn(UnixStream) + Send + 'static) {
            let path = socket();
            // Left by an instance that ended: this one holds the lock.
            let _ = fs::remove_file(&path);
            let Ok(listener) = UnixListener::bind(&path) else { return };
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    // One that says nothing must not block the next ones.
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    received(stream);
                }
            });
        }
    }

    pub fn connect() -> io::Result<UnixStream> {
        UnixStream::connect(socket())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn understands_both_versions() {
        assert_eq!(parse("\u{feff}C:\\été.overboard\r\n"), Some(PathBuf::from("C:\\été.overboard")));
        assert_eq!(parse("/tmp/a b.overboard\n"), Some(PathBuf::from("/tmp/a b.overboard")));
        assert_eq!(parse("\u{feff}\r\n"), None);
        assert_eq!(parse(""), None);
    }
}
