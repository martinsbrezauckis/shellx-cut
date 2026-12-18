//! A bounded picture of the application's own main view.

use std::time::Duration;
use tauri::ipc::Response;
use tauri::Manager;

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_PIXELS: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SnapshotSize {
    width: u32,
    height: u32,
    viewport_width: u32,
    viewport_height: u32,
}

impl SnapshotSize {
    fn validate(self) -> Result<Self, String> {
        if self.width == 0
            || self.height == 0
            || self.width > self.viewport_width
            || self.height > self.viewport_height
            || self.viewport_width - self.width > 64
            || self.viewport_height - self.height > 64
            || u64::from(self.viewport_width) * u64::from(self.viewport_height) > MAX_PIXELS
        {
            return Err("The app window size is unavailable or too large.".into());
        }
        Ok(self)
    }
}

#[tauri::command]
pub(crate) async fn main_view_snapshot(
    window: tauri::WebviewWindow,
    size: SnapshotSize,
    visibility_only: Option<bool>,
) -> Result<Response, String> {
    let size = size.validate()?;
    authorize(&window)?;
    if visibility_only.unwrap_or(false) {
        let visible = window
            .is_visible()
            .map_err(|_| "The app window visibility is unavailable.")?
            && !window
                .is_minimized()
                .map_err(|_| "The app window visibility is unavailable.")?;
        #[cfg(target_os = "macos")]
        {
            let covered = if visible {
                window_covered(&window).await?
            } else {
                false
            };
            return Ok(Response::new(vec![u8::from(visible), u8::from(covered)]));
        }
        #[cfg(not(target_os = "macos"))]
        return Ok(Response::new(vec![u8::from(visible)]));
    }
    bounded(CAPTURE_TIMEOUT, capture(window, size))
        .await
        .map(Response::new)
}

#[cfg(target_os = "macos")]
async fn window_covered(window: &tauri::WebviewWindow) -> Result<bool, String> {
    extern "C" {
        fn sxc_window_is_occluded(window: *mut std::ffi::c_void) -> bool;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let view = window.clone();
    window
        .run_on_main_thread(move || {
            let result = view
                .ns_window()
                .map_err(|_| "The app window visibility is unavailable.")
                .map(|ptr| {
                    // The pointer belongs to this live Tauri window and is read on the AppKit thread.
                    unsafe { sxc_window_is_occluded(ptr) }
                });
            let _ = tx.send(result);
        })
        .map_err(|_| "The app window visibility is unavailable.")?;
    rx.await
        .map_err(|_| "The app window visibility is unavailable.".to_string())?
        .map_err(str::to_string)
}

fn authorize(window: &tauri::WebviewWindow) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Only the main app window can be photographed.".into());
    }
    let selected = {
        let state = window
            .try_state::<crate::EngineStatus>()
            .ok_or("The app connection is unavailable.")?;
        let state = state
            .0
            .lock()
            .map_err(|_| "The app connection is unavailable.")?;
        match &*state {
            crate::EngineState::Wired { url, ui: true, .. } => crate::validated_engine_origin(url)
                .map_err(|_| "The app connection is unavailable.")?,
            _ => return Err("The app connection is unavailable.".into()),
        }
    };
    let current = window.url().map_err(|_| "The app view is unavailable.")?;
    if current.origin().ascii_serialization() != selected {
        return Err("Only the connected app can take this picture.".into());
    }
    Ok(())
}

async fn capture(window: tauri::WebviewWindow, size: SnapshotSize) -> Result<Vec<u8>, String> {
    #[cfg(debug_assertions)]
    if std::env::var_os("SHELLX_CUT_TEST_PAGE_SCREENSHOT").is_some() {
        return Err("The desktop picture is turned off for this test.".into());
    }
    platform::capture(window, size).await
}

async fn bounded<T>(
    duration: Duration,
    work: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout(duration, work)
        .await
        .map_err(|_| "The picture took too long. Try again with the window open.".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_limit_and_failure_are_reported() {
        tauri::async_runtime::block_on(async {
            let timed = bounded::<()>(Duration::from_millis(1), std::future::pending()).await;
            assert!(timed.unwrap_err().contains("took too long"));
            let failed = bounded(Duration::from_secs(1), async {
                Err::<(), _>("The view is hidden.".to_string())
            })
            .await;
            assert_eq!(failed.unwrap_err(), "The view is hidden.");
        });
    }

    #[test]
    fn size_is_bounded_and_must_fit_the_view() {
        let size = SnapshotSize {
            width: 1270,
            height: 650,
            viewport_width: 1280,
            viewport_height: 650,
        };
        assert!(size.validate().is_ok());
        assert!(SnapshotSize { width: 0, ..size }.validate().is_err());
        assert!(SnapshotSize {
            width: 1281,
            ..size
        }
        .validate()
        .is_err());
        assert!(SnapshotSize {
            width: 1000,
            ..size
        }
        .validate()
        .is_err());
        assert!(SnapshotSize {
            viewport_width: 100_000,
            viewport_height: 100_000,
            ..size
        }
        .validate()
        .is_err());
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    pub(super) async fn capture(
        _window: tauri::WebviewWindow,
        _size: super::SnapshotSize,
    ) -> Result<Vec<u8>, String> {
        Err("The desktop picture is not available on this system.".into())
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{SnapshotSize, MAX_PIXELS};
    use cairo::{Format, ImageSurface};
    use tokio::sync::oneshot;
    use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};

    const MAX_BYTES: usize = 32 * 1024 * 1024;

    pub(super) async fn capture(
        window: tauri::WebviewWindow,
        requested: SnapshotSize,
    ) -> Result<Vec<u8>, String> {
        if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
            return Err("Open the app window to take a desktop picture.".into());
        }
        let scale = window
            .scale_factor()
            .map_err(|_| "The display scale is unavailable.")?;
        let (tx, rx) = oneshot::channel();
        window
            .with_webview(move |view| {
                view.inner().snapshot(
                    SnapshotRegion::Visible,
                    SnapshotOptions::empty(),
                    None::<&gio::Cancellable>,
                    move |result| {
                        let pixels = result
                            .map_err(|_| "The app view could not be photographed.".to_string())
                            .and_then(copy_surface);
                        let _ = tx.send(pixels);
                    },
                );
            })
            .map_err(|_| "The app view is unavailable.")?;
        let pixels = rx
            .await
            .map_err(|_| "The app view could not be photographed.")??;
        tauri::async_runtime::spawn_blocking(move || encode(pixels, requested, scale))
            .await
            .map_err(|_| "The picture could not be prepared.")?
    }

    struct Pixels {
        width: usize,
        height: usize,
        stride: usize,
        alpha: bool,
        bytes: Vec<u8>,
    }

    fn copy_surface(surface: cairo::Surface) -> Result<Pixels, String> {
        let image =
            ImageSurface::try_from(surface).map_err(|_| "The picture could not be read.")?;
        let width = usize::try_from(image.width()).map_err(|_| "The picture could not be read.")?;
        let height =
            usize::try_from(image.height()).map_err(|_| "The picture could not be read.")?;
        let stride =
            usize::try_from(image.stride()).map_err(|_| "The picture could not be read.")?;
        let alpha = match image.format() {
            Format::ARgb32 => true,
            Format::Rgb24 => false,
            _ => return Err("The picture could not be read.".into()),
        };
        if width == 0
            || height == 0
            || (width as u64) * (height as u64) > MAX_PIXELS
            || stride < width * 4
            || stride
                .checked_mul(height)
                .filter(|n| *n <= MAX_BYTES * 2)
                .is_none()
        {
            return Err("The picture is empty or too large.".into());
        }
        let mut bytes = Vec::new();
        image
            .with_data(|data| bytes.extend_from_slice(data))
            .map_err(|_| "The picture could not be read.")?;
        Ok(Pixels {
            width,
            height,
            stride,
            alpha,
            bytes,
        })
    }

    fn encode(source: Pixels, size: SnapshotSize, scale: f64) -> Result<Vec<u8>, String> {
        let size = size.validate()?;
        // GTK configure events on Wayland include client-side decorations in
        // Tao's inner_size. Compare the viewport to the visible WebKit surface
        // itself so only a real size mismatch forces the slower page capture.
        if !scale.is_finite() || scale <= 0.0 {
            return Err("The display scale is unavailable.".into());
        }
        let width = (source.width as f64 / scale).round() as u32;
        let height = (source.height as f64 / scale).round() as u32;
        if width.abs_diff(size.viewport_width) > 3 || height.abs_diff(size.viewport_height) > 3 {
            return Err("The app window changed size. Try the picture again.".into());
        }
        let mut output = vec![0; size.width as usize * size.height as usize * 4];
        for y in 0..size.height as usize {
            for x in 0..size.width as usize {
                let src = (y * source.height / size.viewport_height as usize) * source.stride
                    + (x * source.width / size.viewport_width as usize) * 4;
                let word = u32::from_ne_bytes(
                    source
                        .bytes
                        .get(src..src + 4)
                        .ok_or("The picture could not be read.")?
                        .try_into()
                        .map_err(|_| "The picture could not be read.")?,
                );
                let a = if source.alpha {
                    (word >> 24) as u8
                } else {
                    255
                };
                let unpremultiply = |v: u8| -> u8 {
                    if a == 0 {
                        0
                    } else {
                        ((u32::from(v) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
                    }
                };
                let dst = (y * size.width as usize + x) * 4;
                output
                    .get_mut(dst..dst + 4)
                    .ok_or("The picture could not be prepared.")?
                    .copy_from_slice(&[
                        unpremultiply((word >> 16) as u8),
                        unpremultiply((word >> 8) as u8),
                        unpremultiply(word as u8),
                        a,
                    ]);
            }
        }
        let mut result = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut result, size.width, size.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .map_err(|_| "The picture could not be prepared.")?
                .write_image_data(&output)
                .map_err(|_| "The picture could not be prepared.")?;
        }
        if result.len() > MAX_BYTES {
            return Err("The picture is too large.".into());
        }
        Ok(result)
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::Cursor;

        #[test]
        fn compare_webkit_pixels_with_viewport_without_window_decorations() {
            let size = SnapshotSize {
                width: 1440,
                height: 900,
                viewport_width: 1440,
                viewport_height: 900,
            };
            let capture = |w, h, scale| {
                let surface = ImageSurface::create(Format::Rgb24, w, h).unwrap();
                encode(copy_surface(surface.as_ref().clone()).unwrap(), size, scale)
            };
            assert!(capture(1440, 900, 1.0).is_ok());
            assert!(capture(2880, 1800, 2.0).is_ok());
            assert!(capture(1492, 989, 1.0).is_err());
            assert!(capture(1440, 900, f64::NAN).is_err());
        }

        #[test]
        fn pixels_are_scaled_cropped_and_unpremultiplied() {
            let word = 0x80402010u32.to_ne_bytes();
            let source = Pixels {
                width: 4,
                height: 4,
                stride: 16,
                alpha: true,
                bytes: word.repeat(16),
            };
            let size = SnapshotSize {
                width: 1,
                height: 2,
                viewport_width: 2,
                viewport_height: 2,
            };
            let bytes = encode(source, size, 2.0).unwrap();
            let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
            let mut output = vec![0; reader.output_buffer_size()];
            let info = reader.next_frame(&mut output).unwrap();
            assert_eq!((info.width, info.height), (1, 2));
            assert_eq!(&output[..4], &[128, 64, 32, 128]);
        }

        #[test]
        fn surface_format_and_dimensions_are_checked() {
            let surface = ImageSurface::create(Format::ARgb32, 3, 2).unwrap();
            let pixels = copy_surface(surface.as_ref().clone()).unwrap();
            assert_eq!((pixels.width, pixels.height), (3, 2));
            let surface = ImageSurface::create(Format::A8, 3, 2).unwrap();
            assert!(copy_surface(surface.as_ref().clone()).is_err());
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::io::Cursor;
    use tokio::sync::oneshot;
    use webview2_com::{
        CapturePreviewCompletedHandler,
        Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
    };
    use windows::Win32::{
        Foundation::HGLOBAL,
        System::Com::{
            StructuredStorage::CreateStreamOnHGlobal, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
        },
    };

    const MAX_BYTES: usize = 32 * 1024 * 1024;
    use super::{SnapshotSize, MAX_PIXELS};

    pub(super) async fn capture(
        window: tauri::WebviewWindow,
        requested: SnapshotSize,
    ) -> Result<Vec<u8>, String> {
        if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(true) {
            return Err("Open the app window to take a desktop picture.".into());
        }
        let size = window
            .inner_size()
            .map_err(|_| "The app window size is unavailable.")?;
        let scale = window
            .scale_factor()
            .map_err(|_| "The display scale is unavailable.")?;
        let (width, height) = logical_size(size.width, size.height, scale)?;
        if width.abs_diff(requested.viewport_width) > 3
            || height.abs_diff(requested.viewport_height) > 3
        {
            return Err("The app window changed size. Try the picture again.".into());
        }
        let (tx, rx) = oneshot::channel();
        window
            .with_webview(move |view| {
                // The WebView2 controller is used on its owning UI thread; the COM
                // stream and callback retain their references until completion.
                let result = (|| unsafe {
                    let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)
                        .map_err(|_| "The picture could not be started.")?;
                    let result_stream = stream.clone();
                    let handler = CapturePreviewCompletedHandler::create(Box::new(move |status| {
                        let answer = status
                            .map_err(|_| "The app view could not be photographed.".to_string())
                            .and_then(|_| read_stream(&result_stream));
                        let _ = tx.send(answer);
                        Ok(())
                    }));
                    view.controller()
                        .CoreWebView2()
                        .map_err(|_| "The app view is unavailable.")?
                        .CapturePreview(
                            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                            &stream,
                            &handler,
                        )
                        .map_err(|_| "The app view could not be photographed.")?;
                    Ok::<(), &str>(())
                })();
                // If setup fails, dropping the sender causes an ordinary error below.
                let _ = result;
            })
            .map_err(|_| "The app view is unavailable.")?;
        let png = rx
            .await
            .map_err(|_| "The app view could not be photographed.")??;
        tauri::async_runtime::spawn_blocking(move || resize_png(&png, requested))
            .await
            .map_err(|_| "The picture could not be prepared.")?
    }

    fn logical_size(width: u32, height: u32, scale: f64) -> Result<(u32, u32), String> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err("The display scale is unavailable.".into());
        }
        let w = (f64::from(width) / scale).round() as u32;
        let h = (f64::from(height) / scale).round() as u32;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
            return Err("The app window is too large or has no visible size.".into());
        }
        Ok((w, h))
    }

    // The stream is a live COM object owned by the callback. Its length is
    // bounded before allocating and the read buffer stays valid for the call.
    unsafe fn read_stream(
        stream: &windows::Win32::System::Com::IStream,
    ) -> Result<Vec<u8>, String> {
        let mut stat = STATSTG::default();
        stream
            .Stat(&mut stat, STATFLAG_NONAME)
            .map_err(|_| "The picture could not be read.")?;
        let len = usize::try_from(stat.cbSize).map_err(|_| "The picture is too large.")?;
        if len == 0 || len > MAX_BYTES {
            return Err("The picture is empty or too large.".into());
        }
        stream
            .Seek(0, STREAM_SEEK_SET, None)
            .map_err(|_| "The picture could not be read.")?;
        let mut bytes = vec![0; len];
        let mut read = 0;
        stream
            .Read(bytes.as_mut_ptr().cast(), len as u32, Some(&mut read))
            .ok()
            .map_err(|_| "The picture could not be read.")?;
        if read as usize != len {
            return Err("The picture was incomplete.".into());
        }
        Ok(bytes)
    }

    fn resize_png(bytes: &[u8], size: SnapshotSize) -> Result<Vec<u8>, String> {
        let SnapshotSize {
            width,
            height,
            viewport_width,
            viewport_height,
        } = size.validate()?;
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder
            .read_info()
            .map_err(|_| "The picture could not be read.")?;
        if u64::from(reader.info().width) * u64::from(reader.info().height) > MAX_PIXELS {
            return Err("The picture is too large.".into());
        }
        let mut source = vec![0; reader.output_buffer_size()];
        let info = reader
            .next_frame(&mut source)
            .map_err(|_| "The picture could not be read.")?;
        if info.width == width
            && info.height == height
            && width == viewport_width
            && height == viewport_height
        {
            return Ok(bytes.to_vec());
        }
        let channels = info.color_type.samples();
        let mut output = vec![0; width as usize * height as usize * channels];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let src = ((y * info.height as usize / viewport_height as usize)
                    * info.width as usize
                    + x * info.width as usize / viewport_width as usize)
                    * channels;
                let dst = (y * width as usize + x) * channels;
                output[dst..dst + channels].copy_from_slice(&source[src..src + channels]);
            }
        }
        let mut result = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut result, width, height);
            encoder.set_color(info.color_type);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|_| "The picture could not be prepared.")?;
            writer
                .write_image_data(&output)
                .map_err(|_| "The picture could not be prepared.")?;
        }
        if result.len() > MAX_BYTES {
            return Err("The picture is too large.".into());
        }
        Ok(result)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn display_size_uses_logical_pixels() {
            assert_eq!(logical_size(1200, 900, 1.0).unwrap(), (1200, 900));
            assert_eq!(logical_size(1800, 1350, 1.5).unwrap(), (1200, 900));
            assert!(logical_size(1, 1, 0.0).is_err());
            assert!(logical_size(0, 10, 1.0).is_err());
            assert!(logical_size(100_000, 100_000, 1.0).is_err());
        }

        #[test]
        fn png_resize_retains_pixel_size_and_rejects_invalid_data() {
            let mut png = Vec::new();
            {
                let mut encoder = png::Encoder::new(&mut png, 3, 3);
                encoder.set_color(png::ColorType::Rgb);
                encoder.set_depth(png::BitDepth::Eight);
                encoder
                    .write_header()
                    .unwrap()
                    .write_image_data(&[42; 27])
                    .unwrap();
            }
            let size = SnapshotSize {
                width: 2,
                height: 2,
                viewport_width: 2,
                viewport_height: 2,
            };
            let resized = resize_png(&png, size).unwrap();
            let reader = png::Decoder::new(Cursor::new(resized)).read_info().unwrap();
            assert_eq!((reader.info().width, reader.info().height), (2, 2));
            assert!(resize_png(b"not a picture", size).is_err());
        }
    }
}
