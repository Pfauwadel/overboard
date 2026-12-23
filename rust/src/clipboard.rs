//! The clipboard: elements copied in Overboard, also put on the system's as a picture for other applications.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use arboard::ImageData;
use tiny_skia::Pixmap;

use crate::ink::element::ElementRef;
use crate::ink::picture;
use crate::paint::{Picture, to_rgba};

/// What there is to paste.
pub enum Pasted {
    Elements(Vec<ElementRef>),
    Pictures(Vec<Arc<Picture>>),
}

struct OwnCopy {
    elements: Vec<ElementRef>,
    /// What tells whether the system clipboard still holds it.
    mark: Option<Mark>,
}

/// Copied in Overboard, shared by every canvas: copy on the screen, paste on the board.
static OWN: Mutex<OwnCopy> = Mutex::new(OwnCopy { elements: Vec::new(), mark: None });
/// Kept open: on Linux, the clipboard's content goes away with the application that owns it.
static SYSTEM: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
/// Copies still being handed to the system.
static PENDING: AtomicUsize = AtomicUsize::new(0);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn with_system<T>(action: impl FnOnce(&mut arboard::Clipboard) -> Result<T, arboard::Error>) -> Option<T> {
    let mut system = lock(&SYSTEM);
    if system.is_none() {
        *system = arboard::Clipboard::new().ok();
    }
    action(system.as_mut()?).ok()
}

/// Copies elements, and `picture`, what they look like. The system gets it in the background: encoding takes a while.
pub fn copy(elements: Vec<ElementRef>, picture: Pixmap) {
    *lock(&OWN) = OwnCopy { elements, mark: None };
    if cfg!(test) {
        return;
    }
    PENDING.fetch_add(1, Ordering::SeqCst);
    std::thread::spawn(move || {
        let (width, height) = (picture.width() as usize, picture.height() as usize);
        let rgba = to_rgba(&picture);
        let image = ImageData { width, height, bytes: rgba.as_slice().into() };
        let done = with_system(|c| c.set_image(image));
        lock(&OWN).mark = done.map(|()| Mark::of(width, height, &rgba));
        PENDING.fetch_sub(1, Ordering::SeqCst);
    });
}

/// The elements copied in Overboard if they are still what the system clipboard holds, otherwise a picture
/// or picture files.
pub fn paste() -> Pasted {
    if !cfg!(test) && PENDING.load(Ordering::SeqCst) == 0 {
        let holds_own = |image: Option<&ImageData>| lock(&OWN).mark.as_ref().is_some_and(|m| m.is_current(image));
        if !(Mark::NEEDS_NO_IMAGE && holds_own(None)) {
            if let Some(image) = with_system(|c| c.get_image()) {
                if !holds_own(Some(&image)) {
                    let picture =
                        Picture::from_rgba(image.width as u32, image.height as u32, image.bytes.into_owned());
                    return Pasted::Pictures(picture.into_iter().collect());
                }
            } else if let Some(files) = with_system(|c| c.get().file_list()) {
                let files: Vec<PathBuf> = files;
                let pictures = picture::load(&files);
                if !pictures.is_empty() {
                    return Pasted::Pictures(pictures);
                }
            }
        }
    }
    Pasted::Elements(lock(&OWN).elements.clone())
}

pub fn text() -> Option<String> {
    with_system(|c| c.get_text())
}

pub fn set_text(text: String) {
    with_system(|c| c.set_text(text));
}

/// Windows counts the changes of the clipboard.
#[cfg(windows)]
struct Mark(u32);

#[cfg(windows)]
impl Mark {
    const NEEDS_NO_IMAGE: bool = true;

    fn of(_width: usize, _height: usize, _rgba: &[u8]) -> Mark {
        Mark(unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() })
    }

    fn is_current(&self, _image: Option<&ImageData>) -> bool {
        self.0 == Mark::of(0, 0, &[]).0
    }
}

/// Elsewhere, the picture found is compared with the one put there.
#[cfg(not(windows))]
struct Mark {
    size: (usize, usize),
    samples: Vec<[u8; 4]>,
}

#[cfg(not(windows))]
impl Mark {
    const NEEDS_NO_IMAGE: bool = false;

    fn of(width: usize, height: usize, rgba: &[u8]) -> Mark {
        const SAMPLES: usize = 8192;
        let step = (width * height / SAMPLES).max(1);
        // Transparent pixels have no reliable color.
        let sample = |p: &[u8]| if p[3] == 0 { [0; 4] } else { [p[0], p[1], p[2], p[3]] };
        Mark { size: (width, height), samples: rgba.chunks_exact(4).step_by(step).map(sample).collect() }
    }

    fn is_current(&self, image: Option<&ImageData>) -> bool {
        // Some systems convert colors on the way.
        const TOLERANCE: u8 = 6;
        let Some(image) = image else { return false };
        let other = Mark::of(image.width, image.height, &image.bytes);
        self.size == other.size
            && self.samples.iter().zip(&other.samples).all(|(a, b)| {
                a[3].abs_diff(b[3]) <= TOLERANCE && (a[3] < 250 || a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= TOLERANCE))
            })
    }
}
