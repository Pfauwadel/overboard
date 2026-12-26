//! Takes a picture of a screen.

use std::sync::Arc;

use crate::geom::PixelRect;
use crate::paint::Picture;

/// The picture of `area`, or None when the platform does not allow it. `scale` is that of the screen.
pub fn grab(area: PixelRect, scale: f64) -> Option<Arc<Picture>> {
    let (width, height) = (u32::try_from(area.width).ok()?, u32::try_from(area.height).ok()?);
    let picture = platform::grab(area, scale)?;
    // Blue, green, red, and an alpha channel to ignore.
    let mut pixels = match picture {
        Grabbed::Picture(picture) => return Some(picture),
        Grabbed::Bgrx(pixels) => pixels,
    };
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    Picture::from_rgba(width, height, pixels)
}

#[allow(dead_code)]
enum Grabbed {
    Picture(Arc<Picture>),
    Bgrx(Vec<u8>),
}

/// Runs a command line tool that writes a picture to the file given last.
#[cfg(unix)]
fn run(tool: &str, arguments: &[String]) -> Option<Arc<Picture>> {
    use std::process::{Command, Stdio};
    let file = std::env::temp_dir().join(format!("overboard-{}-{:?}.png", std::process::id(), std::time::Instant::now()));
    let status = Command::new(tool).args(arguments).arg(&file).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let picture = std::fs::read(&file).ok().filter(|_| status.is_ok_and(|s| s.success())).and_then(|b| Picture::decode(&b));
    let _ = std::fs::remove_file(file);
    picture
}

#[cfg(windows)]
mod platform {
    use std::ptr::null_mut;

    use windows_sys::Win32::Graphics::Gdi::*;

    use super::*;

    pub fn grab(area: PixelRect, _scale: f64) -> Option<Grabbed> {
        unsafe {
            let screen = GetDC(null_mut());
            let memory = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, area.width, area.height);
            let previous = SelectObject(memory, bitmap);
            // CAPTUREBLT includes layered (translucent) windows.
            let copied =
                BitBlt(memory, 0, 0, area.width, area.height, screen, area.x, area.y, SRCCOPY | CAPTUREBLT) != 0;
            SelectObject(memory, previous);
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = area.width;
            info.bmiHeader.biHeight = -area.height; // top-down rows
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            let mut pixels = vec![0u8; area.width as usize * area.height as usize * 4];
            let rows =
                GetDIBits(memory, bitmap, 0, area.height as u32, pixels.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
            DeleteObject(bitmap);
            DeleteDC(memory);
            ReleaseDC(null_mut(), screen);
            (copied && rows == area.height).then_some(Grabbed::Bgrx(pixels))
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, ImageFormat};
    use x11rb::rust_connection::RustConnection;

    use super::*;

    pub fn grab(area: PixelRect, _scale: f64) -> Option<Grabbed> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            // X11 would give a black picture. Not every compositor allows grim either.
            let place = format!("{},{} {}x{}", area.x, area.y, area.width, area.height);
            return run("grim", &["-g".into(), place]).map(Grabbed::Picture);
        }
        let (connection, screen) = RustConnection::connect(None).ok()?;
        let root = connection.setup().roots[screen].root;
        let (x, y, width, height) = (area.x as i16, area.y as i16, area.width as u16, area.height as u16);
        let image = connection.get_image(ImageFormat::Z_PIXMAP, root, x, y, width, height, !0).ok()?.reply().ok()?;
        (image.data.len() == area.width as usize * area.height as usize * 4).then_some(Grabbed::Bgrx(image.data))
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub fn grab(area: PixelRect, scale: f64) -> Option<Grabbed> {
        let [x, y, width, height] = [area.x, area.y, area.width, area.height].map(|v| f64::from(v) / scale);
        run("screencapture", &["-x".into(), format!("-R{x},{y},{width},{height}")]).map(Grabbed::Picture)
    }
}
