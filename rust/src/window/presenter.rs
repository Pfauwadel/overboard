//! Hands the picture of a window to the system.

use std::sync::Arc;

use tiny_skia::Pixmap;
use winit::window::Window;

use crate::geom::PixelRect;

/// Copies rows of `area` from RGBA pixels to the 0xAARRGGBB ones systems expect.
#[cfg(not(target_os = "macos"))]
fn convert(source: &Pixmap, area: PixelRect, target: &mut [u32]) {
    let stride = source.width() as usize;
    let (left, right) = (area.x as usize, area.right() as usize);
    for y in area.y as usize..area.bottom() as usize {
        let row = &source.data()[(y * stride + left) * 4..(y * stride + right) * 4];
        for (to, from) in target[y * stride + left..y * stride + right].iter_mut().zip(row.as_chunks::<4>().0) {
            *to = u32::from_be_bytes([from[3], from[0], from[1], from[2]]);
        }
    }
}

pub enum Presenter {
    #[cfg(not(target_os = "macos"))]
    Opaque(surface::Surface),
    #[cfg(windows)]
    Layered(layered::Layered),
    #[cfg(target_os = "macos")]
    Layer(layer::Layer),
}

impl Presenter {
    /// `transparent`: what is behind the window shows through.
    pub fn new(window: &Arc<Window>, transparent: bool) -> Option<Presenter> {
        #[cfg(windows)]
        if transparent {
            return layered::Layered::new(window).map(Presenter::Layered);
        }
        #[cfg(target_os = "macos")]
        return layer::Layer::new(window, transparent).map(Presenter::Layer);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = transparent;
            surface::Surface::new(window).map(Presenter::Opaque)
        }
    }

    /// Shows `pixels`, which changed in `areas` since the last time.
    pub fn present(&mut self, pixels: &Pixmap, areas: &[PixelRect]) {
        match self {
            #[cfg(not(target_os = "macos"))]
            Presenter::Opaque(surface) => drop(surface.present(pixels, areas)),
            #[cfg(windows)]
            Presenter::Layered(layered) => layered.present(pixels, areas),
            #[cfg(target_os = "macos")]
            Presenter::Layer(layer) => {
                // Core Animation takes whole pictures.
                let _ = areas;
                layer.present(pixels);
            }
        }
    }
}

/// An ordinary window, or on X11 one with an alpha channel.
#[cfg(not(target_os = "macos"))]
mod surface {
    use std::num::NonZeroU32;

    use softbuffer::{Context, Rect, SoftBufferError};

    use super::*;

    pub struct Surface {
        surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
        size: (u32, u32),
    }

    impl Surface {
        pub fn new(window: &Arc<Window>) -> Option<Surface> {
            let context = Context::new(window.clone()).ok()?;
            Some(Surface { surface: softbuffer::Surface::new(&context, window.clone()).ok()?, size: (0, 0) })
        }

        pub fn present(&mut self, pixels: &Pixmap, areas: &[PixelRect]) -> Result<(), SoftBufferError> {
            let size = (pixels.width(), pixels.height());
            let (Some(width), Some(height)) = (NonZeroU32::new(size.0), NonZeroU32::new(size.1)) else { return Ok(()) };
            let resized = size != self.size;
            if resized {
                self.surface.resize(width, height)?;
                self.size = size;
            }
            let mut buffer = self.surface.buffer_mut()?;
            // Unless the buffer still holds the previous picture, it is filled again.
            if resized || buffer.age() != 1 {
                convert(pixels, PixelRect::new(0, 0, size.0 as i32, size.1 as i32), &mut buffer);
                return buffer.present();
            }
            let mut damage = Vec::with_capacity(areas.len());
            for area in areas {
                convert(pixels, *area, &mut buffer);
                if let (Some(width), Some(height)) = (NonZeroU32::new(area.width as u32), NonZeroU32::new(area.height as u32)) {
                    damage.push(Rect { x: area.x as u32, y: area.y as u32, width, height });
                }
            }
            buffer.present_with_damage(&damage)
        }
    }
}

/// A "layered" window: Windows blends it with the screen, pixel by pixel.
#[cfg(windows)]
mod layered {
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    use super::*;
    use crate::window::foreground::handle;

    pub struct Layered {
        window: HWND,
        dc: HDC,
        bitmap: HBITMAP,
        previous: HGDIOBJ,
        bits: *mut u32,
        size: (u32, u32),
    }

    impl Layered {
        pub fn new(window: &Arc<Window>) -> Option<Layered> {
            let window = handle(window)?;
            let dc = unsafe { CreateCompatibleDC(null_mut()) };
            (!dc.is_null()).then_some(Layered {
                window,
                dc,
                bitmap: null_mut(),
                previous: null_mut(),
                bits: null_mut(),
                size: (0, 0),
            })
        }

        fn release_bitmap(&mut self) {
            if !self.bitmap.is_null() {
                unsafe {
                    SelectObject(self.dc, self.previous);
                    DeleteObject(self.bitmap);
                }
                (self.bitmap, self.bits, self.size) = (null_mut(), null_mut(), (0, 0));
            }
        }

        fn resize(&mut self, size: (u32, u32)) -> bool {
            self.release_bitmap();
            let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.0 as i32,
                biHeight: -(size.1 as i32), // top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..info.bmiHeader
            };
            let mut bits = null_mut();
            let bitmap = unsafe { CreateDIBSection(self.dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
            if bitmap.is_null() || bits.is_null() {
                return false;
            }
            self.previous = unsafe { SelectObject(self.dc, bitmap) };
            (self.bitmap, self.bits, self.size) = (bitmap, bits.cast(), size);
            true
        }

        pub fn present(&mut self, pixels: &Pixmap, areas: &[PixelRect]) {
            let size = (pixels.width(), pixels.height());
            let all = PixelRect::new(0, 0, size.0 as i32, size.1 as i32);
            let mut areas = areas;
            if size != self.size {
                if !self.resize(size) {
                    return;
                }
                areas = std::slice::from_ref(&all);
            }
            let Some(changed) = areas.iter().copied().reduce(PixelRect::union) else { return };
            // SAFETY: the bitmap holds this many pixels, and nothing else uses them: GDI is done with earlier calls.
            let target = unsafe {
                GdiFlush();
                std::slice::from_raw_parts_mut(self.bits, size.0 as usize * size.1 as usize)
            };
            for area in areas {
                convert(pixels, *area, target);
            }
            unsafe {
                // Changing the window's other properties may have removed the style.
                let style = GetWindowLongPtrW(self.window, GWL_EXSTYLE);
                let mut dirty: *const RECT = null();
                let rect = RECT { left: changed.x, top: changed.y, right: changed.right(), bottom: changed.bottom() };
                if style & WS_EX_LAYERED as isize == 0 {
                    SetWindowLongPtrW(self.window, GWL_EXSTYLE, style | WS_EX_LAYERED as isize);
                } else {
                    dirty = &rect;
                }
                let extent = SIZE { cx: size.0 as i32, cy: size.1 as i32 };
                let source = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let info = UPDATELAYEREDWINDOWINFO {
                    cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                    hdcDst: null_mut(),
                    pptDst: null(),
                    psize: &extent,
                    hdcSrc: self.dc,
                    pptSrc: &source,
                    crKey: 0,
                    pblend: &blend,
                    dwFlags: ULW_ALPHA,
                    prcDirty: dirty,
                };
                UpdateLayeredWindowIndirect(self.window, &info);
            }
        }
    }

    impl Drop for Layered {
        fn drop(&mut self) {
            self.release_bitmap();
            unsafe { DeleteDC(self.dc) };
        }
    }
}

/// The picture becomes the content of the window's Core Animation layer.
#[cfg(target_os = "macos")]
mod layer {
    use std::ffi::c_void;
    use std::ptr::{NonNull, null, null_mut};

    use objc2::rc::Retained;
    use objc2_app_kit::{NSColor, NSView};
    use objc2_core_foundation::CFRetained;
    use objc2_core_graphics::{
        CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
    };
    use objc2_quartz_core::{CALayer, CATransaction, kCAGravityTopLeft};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::*;

    pub struct Layer {
        layer: Retained<CALayer>,
        colors: CFRetained<CGColorSpace>,
        transparent: bool,
        window: Arc<Window>,
    }

    impl Layer {
        pub fn new(window: &Arc<Window>, transparent: bool) -> Option<Layer> {
            let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else { return None };
            // SAFETY: winit's view, alive as long as the window kept below; created and used on the main thread.
            let view: &NSView = unsafe { handle.ns_view.cast().as_ref() };
            if transparent && let Some(ns_window) = view.window() {
                ns_window.setOpaque(false);
                ns_window.setBackgroundColor(Some(&NSColor::clearColor()));
            }
            view.setWantsLayer(true);
            let layer = CALayer::new();
            view.layer()?.addSublayer(&layer);
            layer.setContentsGravity(unsafe { kCAGravityTopLeft });
            layer.setOpaque(!transparent);
            Some(Layer { layer, colors: CGColorSpace::new_device_rgb()?, transparent, window: window.clone() })
        }

        pub fn present(&mut self, pixels: &Pixmap) {
            unsafe extern "C-unwind" fn release(_info: *mut c_void, data: NonNull<c_void>, size: usize) {
                // SAFETY: the very slice given up below.
                drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(data.as_ptr().cast::<u8>(), size)) });
            }
            let (width, height) = (pixels.width() as usize, pixels.height() as usize);
            let bytes: *mut [u8] = Box::into_raw(pixels.data().to_vec().into_boxed_slice());
            // SAFETY: valid for its whole length until released.
            let provider = unsafe { CGDataProvider::with_data(null_mut(), bytes.cast(), width * height * 4, Some(release)) };
            let alpha = if self.transparent { CGImageAlphaInfo::PremultipliedLast } else { CGImageAlphaInfo::NoneSkipLast };
            // SAFETY: the sizes match the data.
            let image = unsafe {
                CGImage::new(
                    width,
                    height,
                    8,
                    32,
                    width * 4,
                    Some(&self.colors),
                    CGBitmapInfo(alpha.0),
                    provider.as_deref(),
                    null(),
                    false,
                    CGColorRenderingIntent::RenderingIntentDefault,
                )
            };
            let Some(image) = image else { return };
            CATransaction::begin();
            // Layers fade to their new content otherwise.
            CATransaction::setDisableActions(true);
            if let Some(parent) = self.layer.superlayer() {
                self.layer.setFrame(parent.bounds());
            }
            self.layer.setContentsScale(self.window.scale_factor());
            // SAFETY: a CGImage is what a layer's contents can be.
            unsafe { self.layer.setContents(Some(image.as_ref())) };
            CATransaction::commit();
        }
    }
}
