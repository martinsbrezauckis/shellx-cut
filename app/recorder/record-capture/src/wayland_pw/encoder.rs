//! Bound writes and shutdown for a pause-controlled encoder owned by this worker.

use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdin};
use std::time::{Duration, Instant};

/// The readiness probe has started this encoder but has sent it no pixels.
/// The fresh portal consumer may use it after checking the new frame format.
pub(crate) struct PreparedEncoder {
    format: (u32, u32, u32),
    crop: Option<(u32, u32, u32, u32)>,
    process: Option<(ChildStdin, Child)>,
}

impl Drop for PreparedEncoder {
    fn drop(&mut self) {
        if let Some((stdin, child)) = self.process.take() {
            drop(stdin);
            reap(child);
        }
    }
}

impl Drop for super::State {
    fn drop(&mut self) {
        // If setup or a callback exits early, reap only our own encoder.
        drop(self.ff_stdin.take());
        if let Some(child) = self.ff_child.take() {
            reap(child);
        }
    }
}

fn reap(mut child: Child) {
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub(super) fn park_preflight(state: &mut super::State) {
    let Some(gate) = state.pause.as_ref().filter(|gate| gate.probe_complete()) else {
        return;
    };
    let Some(format) = state.negotiated_format else {
        return;
    };
    if state.pixel_frames != 0 || state.spawn_failed || state.region_failure.is_some() {
        return;
    }
    let Some(stdin) = state.ff_stdin.take() else {
        return;
    };
    if let Some(child) = state.ff_child.take() {
        *gate
            .prepared_encoder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(PreparedEncoder {
            format,
            crop: state.window_crop,
            process: Some((stdin, child)),
        });
    }
}

pub(super) fn adopt_preflight(state: &mut super::State) -> bool {
    let Some(mut prepared) = state.pause.as_ref().and_then(|gate| {
        gate.prepared_encoder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }) else {
        return false;
    };
    if state.negotiated_format != Some(prepared.format) || state.window_crop != prepared.crop {
        return false;
    }
    let Some((stdin, mut child)) = prepared.process.take() else {
        return false;
    };
    if !matches!(child.try_wait(), Ok(None)) {
        drop(stdin);
        reap(child);
        return false;
    }
    state.ff_stdin = Some(stdin);
    state.ff_child = Some(child);
    true
}

pub(super) fn nonblocking(stdin: &ChildStdin) -> io::Result<()> {
    let fd = stdin.as_raw_fd();
    // SAFETY: fd is borrowed from the live child pipe; fcntl changes only its
    // descriptor status flags. The PipeWire worker is its sole writer.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Integer transform shared by the encoder and the cursor-coordinate adapter.
pub(super) fn recording_fit_geometry(
    source: (u32, u32),
    canvas: (u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let (sw, sh, cw, ch) = (
        u64::from(source.0),
        u64::from(source.1),
        u64::from(canvas.0),
        u64::from(canvas.1),
    );
    if sw == 0 || sh == 0 || cw == 0 || ch == 0 {
        return None;
    }
    let (width, height) = if sw * ch >= sh * cw {
        (canvas.0, ((cw * sh / sw) as u32 & !1).max(2))
    } else {
        (((ch * sw / sh) as u32 & !1).max(2), canvas.1)
    };
    (width <= canvas.0 && height <= canvas.1).then_some((
        (canvas.0 - width) / 2,
        (canvas.1 - height) / 2,
        width,
        height,
    ))
}

/// Keep every replacement checkpoint in the picture dimensions chosen at Start.
/// A window grant can occupy only the top-left portion of display-sized
/// PipeWire buffers. Crop to the portal's selected window before fitting it.
pub(super) fn recording_fit_filter(
    negotiated: (u32, u32),
    canvas: (u32, u32),
    window_crop: Option<(u32, u32, u32, u32)>,
) -> Option<String> {
    let (left, top, width, height) = window_crop.unwrap_or((0, 0, negotiated.0, negotiated.1));
    let source = (width, height);
    if width == 0
        || height == 0
        || left.checked_add(width)? > negotiated.0
        || top.checked_add(height)? > negotiated.1
    {
        return None;
    }
    let (_, _, width, height) = recording_fit_geometry(source, canvas)?;
    let crop = window_crop
        .map(|(left, top, width, height)| format!("crop={width}:{height}:{left}:{top},"))
        .unwrap_or_default();
    Some(format!(
        "{crop}scale={width}:{height},pad={}:{}:(ow-iw)/2:(oh-ih)/2:black,setsar=1",
        canvas.0, canvas.1,
    ))
}

/// GNOME may describe a selected window as a display-sized PipeWire buffer.
/// Its zero-alpha exterior is the producer's content boundary, independent of
/// black pixels inside the actual window. Check every mapped row before using
/// this first-frame rectangle to open the fixed-size encoder.
pub(super) fn window_alpha_crop(
    pixels: &[u8],
    frame: (u32, u32),
    bpp: usize,
    stride: usize,
    offset: usize,
) -> Option<(u32, u32, u32, u32)> {
    if bpp != 4 || frame.0 == 0 || frame.1 == 0 {
        return None;
    }
    let row_bytes = usize::try_from(frame.0).ok()?.checked_mul(bpp)?;
    let stride = if stride == 0 { row_bytes } else { stride };
    if stride < row_bytes {
        return None;
    }
    let last_row = usize::try_from(frame.1.checked_sub(1)?).ok()?;
    let end = offset
        .checked_add(last_row.checked_mul(stride)?)?
        .checked_add(row_bytes)?;
    if end > pixels.len() {
        return None;
    }
    let mut bounds: Option<(u32, u32, u32, u32)> = None;
    for y in 0..frame.1 {
        let row = offset + usize::try_from(y).ok()? * stride;
        for x in 0..frame.0 {
            let alpha = pixels[row + usize::try_from(x).ok()? * bpp + 3];
            if alpha != 0 {
                bounds = Some(match bounds {
                    None => (x, y, x, y),
                    Some((left, top, right, bottom)) => {
                        (left.min(x), top.min(y), right.max(x), bottom.max(y))
                    }
                });
            }
        }
    }
    bounds.map(|(left, top, right, bottom)| (left, top, right - left + 1, bottom - top + 1))
}

pub(super) struct Input<'a> {
    stdin: &'a mut ChildStdin,
    deadline: Instant,
}
impl<'a> Input<'a> {
    pub fn new(stdin: &'a mut ChildStdin) -> Self {
        Self {
            stdin,
            deadline: Instant::now() + Duration::from_secs(2),
        }
    }
}
impl Input<'_> {
    fn wait_writable(&self) -> io::Result<()> {
        let mut descriptor = libc::pollfd {
            fd: self.stdin.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        let timeout_ms = i32::try_from(remaining.as_millis())
            .unwrap_or(i32::MAX)
            .max(1);
        // SAFETY: descriptor points to one initialized pollfd for the live, owned pipe.
        let result = unsafe { libc::poll(&mut descriptor, 1, timeout_ms) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        Ok(())
    }
}

impl Write for Input<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            if Instant::now() >= self.deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "screen encoder stopped accepting the current frame",
                ));
            }
            match self.stdin.write(bytes) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.wait_writable()?;
                }
                result => return result,
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stdin.flush()
    }
}

pub(super) fn finish(mut child: Child, gated: bool) -> Result<(), String> {
    if !gated {
        let _ = child.wait();
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(
                        "The screen encoder could not finish this part. Earlier parts were kept."
                            .into(),
                    )
                }
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(
                    "The screen encoder did not finish in time. Earlier parts were kept.".into(),
                );
            }
        }
    }
}

#[cfg(test)]
mod source_fit_tests {
    use super::{recording_fit_filter, window_alpha_crop};

    #[test]
    fn portal_window_alpha_marks_the_content_inside_a_full_size_buffer() {
        let mut pixels = vec![0u8; 8 * 5 * 4];
        for y in 1..4 {
            for x in 2..6 {
                pixels[(y * 8 + x) * 4 + 3] = 255;
            }
        }
        assert_eq!(
            window_alpha_crop(&pixels, (8, 5), 4, 8 * 4, 0),
            Some((2, 1, 4, 3))
        );
        assert_eq!(window_alpha_crop(&pixels, (8, 5), 3, 8 * 4, 0), None);
    }

    #[test]
    fn portal_window_inside_display_sized_buffer_crops_then_fits_one_canvas() {
        // GNOME delivered a 640x414 selected window in a 1920x1080 PipeWire
        // buffer. Scaling the negotiated buffer leaves the window top-left.
        let filter =
            recording_fit_filter((1920, 1080), (1920, 1080), Some((0, 0, 640, 414))).unwrap();
        assert_eq!(
            filter,
            "crop=640:414:0:0,scale=1668:1080,pad=1920:1080:(ow-iw)/2:(oh-ih)/2:black,setsar=1"
        );
    }

    #[test]
    fn unchanged_display_path_keeps_existing_fit_without_window_crop() {
        assert_eq!(
            recording_fit_filter((1920, 1080), (1920, 1080), None).unwrap(),
            "scale=1920:1080,pad=1920:1080:(ow-iw)/2:(oh-ih)/2:black,setsar=1"
        );
        assert!(recording_fit_filter((640, 360), (1920, 1080), Some((0, 0, 1920, 1080))).is_none());
    }
}
