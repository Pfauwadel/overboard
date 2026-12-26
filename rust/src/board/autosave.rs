//! Saves the board in the background: encoding large screen captures must not interrupt drawing.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::file::{self, BoardContent, BoardSession};

struct Shared {
    path: PathBuf,
    /// The last save asked for: earlier ones still waiting are skipped.
    latest: AtomicU64,
    writing: Mutex<()>,
}

pub struct Autosave(Arc<Shared>);

impl Shared {
    fn write(&self, number: u64, content: &BoardContent, session: BoardSession) -> bool {
        let _writing = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        self.latest.load(Ordering::SeqCst) != number || file::write(&self.path, content, Some(session)).is_ok()
    }
}

impl Autosave {
    pub fn new(path: PathBuf) -> Autosave {
        Autosave(Arc::new(Shared { path, latest: AtomicU64::new(0), writing: Mutex::new(()) }))
    }

    pub fn path(&self) -> &Path {
        &self.0.path
    }

    fn next(&self) -> u64 {
        self.0.latest.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Saves in the background; `failed` is called, from there, if it could not.
    pub fn save(&self, content: BoardContent, session: BoardSession, failed: impl FnOnce() + Send + 'static) {
        let (number, shared) = (self.next(), self.0.clone());
        std::thread::spawn(move || {
            if !shared.write(number, &content, session) {
                failed();
            }
        });
    }

    /// Saves before returning: Overboard or the board is about to close.
    pub fn save_now(&self, content: BoardContent, session: BoardSession) -> bool {
        self.0.write(self.next(), &content, session)
    }
}
