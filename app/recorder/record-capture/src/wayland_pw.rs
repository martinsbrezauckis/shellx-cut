//! wayland_pw.rs — unified Wayland capture via pipewire-rs: one PipeWire stream
//! delivers both the video frames AND the absolute cursor position metadata.
//!
//! WHY this exists (and isn't gst): GStreamer's `pipewiresrc` cannot expose the
//! ScreenCast cursor metadata (`SPA_META_Cursor`), so the gst path can only get the
//! cursor from evdev (relative → approximate). pipewire-rs reads the buffer's
//! `SPA_META_Cursor` directly → pixel-accurate absolute cursor on Wayland. It also
//! reads the frame pixels (mutter hands MemFd buffers — CPU-readable — because we do
//! NOT advertise DMA-BUF modifiers in the format) and pipes them to ffmpeg, so the
//! same stream produces the source video. X11 keeps the gst+rdevin path (perfect
//! cursor already); this module is the Wayland path.
//!
//! Mutter offers the cursor meta at a fixed
//! size `CURSOR_META_SIZE(384,384)` (see mutter `on_stream_param_changed`). The
//! consumer's requested `SPA_PARAM_META_size` MUST intersect that, or PipeWire
//! silently drops the cursor meta. We request a CHOICE_RANGE whose max spans 384×384,
//! which preserves pixel-accurate cursor coordinates across a 4K capture surface.
//!
//! Clean-room / MIT: the cursor struct + buffer walk use the MIT libspa-rs `MetaCursor`
//! wrapper, without incorporating GPL recorder source.

use cut_media::video_color::{SDR_BT709_ARGS, TO_SDR_BT709};
use std::cell::RefCell;
use std::os::fd::OwnedFd;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pipewire as pw;
use pw::spa::param::video::{VideoFormat, VideoInfoRaw};
use pw::spa::param::ParamType;
use pw::spa::pod::serialize::PodSerializer;
use pw::spa::pod::{ChoiceValue, Object, Pod, Property, PropertyFlags, Value};
use pw::spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Id, SpaTypes};
use pw::{properties::properties, spa};

use crate::cursor_correlation::{CaptureSegment, CursorMetadataSample, PipewireCursorCapture};
use crate::linux_region::validate_region_format;
use crate::source_preview_bitmap::SourcePreviewPixelFormat;

mod encoder;
pub(crate) use encoder::PreparedEncoder;
mod pixels;

fn preview_format(format: VideoFormat) -> SourcePreviewPixelFormat {
    match format {
        VideoFormat::BGRx => SourcePreviewPixelFormat::Bgrx,
        VideoFormat::BGRA => SourcePreviewPixelFormat::Bgra,
        VideoFormat::RGBx => SourcePreviewPixelFormat::Rgbx,
        VideoFormat::RGBA => SourcePreviewPixelFormat::Rgba,
        VideoFormat::RGB => SourcePreviewPixelFormat::Rgb,
        VideoFormat::BGR => SourcePreviewPixelFormat::Bgr,
        _ => SourcePreviewPixelFormat::Bgrx,
    }
}

/// Serialize an `SPA_PARAM_Meta` object requesting `SPA_META_Cursor` with the size as a
/// CHOICE_RANGE whose max (512×512) spans mutter's fixed `CURSOR_META_SIZE(384,384)`.
/// A fixed or too-small request never intersects mutter's offer and the cursor meta is
/// silently dropped — this range is the fix.
fn cursor_meta_param_bytes() -> Vec<u8> {
    let cur = i32::try_from(std::mem::size_of::<spa::sys::spa_meta_cursor>())
        .expect("cursor metadata size fits i32");
    let bmp = i32::try_from(std::mem::size_of::<spa::sys::spa_meta_bitmap>())
        .expect("bitmap metadata size fits i32");
    let sz = |w: i32, h: i32| {
        w.checked_mul(h)
            .and_then(|pixels| pixels.checked_mul(4))
            .and_then(|bytes| bytes.checked_add(cur))
            .and_then(|bytes| bytes.checked_add(bmp))
            .expect("fixed cursor metadata bounds fit i32")
    };
    let obj = Object {
        type_: SpaTypes::ObjectParamMeta.as_raw(),
        id: ParamType::Meta.as_raw(),
        properties: vec![
            Property {
                key: spa::sys::SPA_PARAM_META_type,
                flags: PropertyFlags::empty(),
                value: Value::Id(Id(spa::sys::SPA_META_Cursor)),
            },
            Property {
                key: spa::sys::SPA_PARAM_META_size,
                flags: PropertyFlags::empty(),
                value: Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: sz(384, 384),
                        min: sz(1, 1),
                        max: sz(512, 512),
                    },
                ))),
            },
        ],
    };
    PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &Value::Object(obj))
        .expect("serialize cursor meta param")
        .0
        .into_inner()
}

/// ffmpeg input pixel-format string for a negotiated SPA video format. We advertise
/// BGRx/RGBx/RGB/BGRA/RGBA (no DMA-BUF modifiers → MemFd buffers).
fn ff_pix_fmt(fmt: VideoFormat) -> &'static str {
    match fmt {
        VideoFormat::BGRx => "bgr0",
        VideoFormat::BGRA => "bgra",
        VideoFormat::RGBx => "rgb0",
        VideoFormat::RGBA => "rgba",
        VideoFormat::RGB => "rgb24",
        VideoFormat::BGR => "bgr24",
        _ => "bgr0",
    }
}

/// Bytes per pixel for a negotiated SPA video format — needed to de-pad scanlines
/// (the buffer stride often exceeds width times bytes-per-pixel due to alignment).
/// Mirrors `ff_pix_fmt`: alpha/padding 32-bit formats are 4 bytes; RGB/BGR are 3.
fn bytes_per_pixel(fmt: VideoFormat) -> usize {
    match fmt {
        VideoFormat::RGB | VideoFormat::BGR => 3,
        // BGRx/BGRA/RGBx/RGBA and the bgr0 fallback are all 32-bit.
        _ => 4,
    }
}

/// Write a frame to `out` as packed rows, de-padding
/// from a source `data` block (the full mmap'd region) whose scanlines may be padded:
/// PipeWire/mutter align rows, so stride may exceed the packed row size and offset may be nonzero.
/// ffmpeg `-f rawvideo` assumes packed rows, so copying the raw block shears the image.
///
/// Returns false (writing nothing) if the geometry doesn't fit in `data` — the caller
/// drops the frame rather than reading out of bounds. `stride == 0` means "packed".
/// Pure + bounds-checked so it can be unit-tested without a live PipeWire stream.
#[cfg(test)]
fn write_depadded<W: std::io::Write>(
    out: &mut W,
    data: &[u8],
    width: usize,
    height: usize,
    bpp: usize,
    stride: usize,
    offset: usize,
) -> bool {
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return false;
    };
    crate::linux_region::region_frame_layout(None, (width, height), bpp, stride, offset, data.len())
        .is_some_and(|layout| layout.write(out, data))
}

/// Bound a PipeWire producer's initialized chunk before either encoder or
/// memory-only preview reads it. The caller still applies `offset` when walking
/// scanlines, so no producer bytes outside this checked prefix are exposed.
pub(crate) fn valid_chunk_data(data: &[u8], offset: usize, size: usize) -> Option<&[u8]> {
    if size == 0 {
        return None;
    }
    let end = offset.checked_add(size)?;
    data.get(..end)
}

/// Preserve the first source frame's clock before a potentially blocking pipe
/// write. FFmpeg can timestamp the frame while reading its bytes, before the
/// full write returns. Publish this origin only after complete delivery succeeds.
fn deliver_pixel_frame(
    start: Instant,
    callback_ms: u64,
    capture_start_ms: &mut Option<u64>,
    deliver: impl FnOnce() -> bool,
) -> bool {
    if !deliver() {
        return false;
    }
    if capture_start_ms.is_none() {
        *capture_start_ms = Some(callback_ms);
        let delivered_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        eprintln!(
            "wayland_pw: first pixel frame source_ms={callback_ms} delivered_ms={delivered_ms} write_ms={}",
            delivered_ms.saturating_sub(callback_ms)
        );
    }
    true
}

/// Shared state across the pipewire `param_changed` (sets format, spawns ffmpeg) and
/// `process` (writes frames, collects cursor) callbacks.
struct State {
    start: Instant,
    raw_path: String,
    ff_bin: String,
    output_canvas: Option<(u32, u32)>,
    window_content_size: Option<(u32, u32)>,
    window_crop: Option<(u32, u32, u32, u32)>,
    ff_pixel_format: &'static str,
    width: u32,
    height: u32,
    /// Bytes per pixel of the negotiated format (de-pad scanlines by stride).
    bpp: usize,
    preview_format: SourcePreviewPixelFormat,
    active_preview: Option<(crate::active_capture_preview::ActiveCapturePreview, u64)>,
    ff_stdin: Option<ChildStdin>,
    ff_child: Option<Child>,
    cursor_metadata: Vec<CursorMetadataSample>,
    cursor_invalidations: Vec<u64>,
    /// Buffers dequeued (incl. cursor-only updates) — debug only.
    frames: u64,
    /// REAL pixel frames actually written to ffmpeg — the "did we capture video?"
    /// signal (a cursor-only buffer writes 0 bytes and must NOT count).
    pixel_frames: u64,
    /// Shared-capture-clock origin sampled before the first successful frame write.
    capture_start_ms: Option<u64>,
    /// Server-owned readiness proof. It is set only after a real pixel frame
    /// has been written into ffmpeg's active encoder input.
    readiness: Option<crate::CaptureReadiness>,
    pause: Option<crate::linux::pause::SegmentGate>,
    /// First picture of a Resume, held in memory until its journal edge.
    held: Option<pixels::HeldPicture>,
    spawn_failed: bool,
    region: Option<crate::CaptureRegion>,
    negotiated_format: Option<(u32, u32, u32)>,
    region_failure: Option<String>,
}

/// Spawn ffmpeg to encode raw frames piped on stdin → `raw_path` (an .mp4). We use
/// `-use_wallclock_as_timestamps` so frames are stamped by arrival time (mutter is
/// damage-driven / variable-rate); the caller's CFR-normalize pass then produces a
/// constant-fps, exact-duration source video, exactly as for the gst path.
fn spawn_ffmpeg(st: &mut State, pix_fmt: &str) {
    if encoder::adopt_preflight(st) {
        return;
    }
    let (width, height) = st
        .region
        .map(|region| {
            let (_, _, width, height, _, _) = region.native_parts();
            (width, height)
        })
        .unwrap_or((st.width, st.height));
    let size = format!("{width}x{height}");
    let fit_filter = if let Some(canvas) = st.output_canvas {
        match encoder::recording_fit_filter((width, height), canvas, st.window_crop) {
            Some(filter) => Some(filter),
            None => {
                st.region_failure = Some("The selected window size does not fit its shared picture. Choose the source again.".into());
                st.spawn_failed = true;
                return;
            }
        }
    } else {
        None
    };
    let mut command = Command::new(&st.ff_bin);
    command.args([
        "-v",
        "error",
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        pix_fmt,
        "-s",
        &size,
        "-use_wallclock_as_timestamps",
        "1",
        "-i",
        "-",
    ]);
    // Name the matrix of the RGB conversion: FFmpeg's default is BT.601.
    let color = format!("{TO_SDR_BT709},format=yuv420p");
    let filter = match fit_filter {
        Some(fit) => format!("{fit},{color}"),
        None => color,
    };
    command.args(["-vf", &filter]);
    command
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-tune",
            "zerolatency",
            "-pix_fmt",
            "yuv420p",
            // Keep sparse arrival timestamps. Automatic MP4 sync in FFmpeg 6.1
            // duplicates frames at EOF, extrapolating beyond the capture clock.
            "-fps_mode",
            "passthrough",
        ])
        .args(SDR_BT709_ARGS)
        .arg(&st.raw_path)
        .stdin(Stdio::piped())
        .stderr(Stdio::null());
    // A just-written program can be briefly busy (cut_media::process_start).
    match cut_media::process_start::retry_busy_start(|| command.spawn()) {
        Ok(mut child) => {
            st.ff_stdin = child.stdin.take();
            if st.pause.is_some()
                && st
                    .ff_stdin
                    .as_ref()
                    .is_some_and(|stdin| encoder::nonblocking(stdin).is_err())
            {
                st.ff_stdin.take();
                let _ = child.kill();
                let _ = child.wait();
                st.spawn_failed = true;
                return;
            }
            st.ff_child = Some(child);
        }
        Err(_) => {
            st.spawn_failed = true;
        }
    }
}

/// Capture request for the granted PipeWire node and its output staging path.
pub struct PipewireCaptureRequest {
    pub pw_fd: Option<OwnedFd>,
    pub node: u32,
    /// Stable serial discovered on the granted portal remote during Region review.
    pub source_serial: Option<u64>,
    pub dur_ms: u64,
    pub start: Instant,
    pub stop: Arc<AtomicBool>,
    /// Seals the take's shared pause gate before any native terminal Stop.
    pub clock: crate::CaptureClock,
    pub raw_path: String,
    pub ff_bin: String,
    pub output_canvas: Option<(u32, u32)>,
    /// Portal Window size; negotiated PipeWire caps may still be display-sized.
    pub window_content_size: Option<(u32, u32)>,
    pub readiness: Option<crate::CaptureReadiness>,
    pub active_preview: Option<(crate::active_capture_preview::ActiveCapturePreview, u64)>,
    pub region: Option<crate::CaptureRegion>,
    pub region_validity: Option<crate::LinuxRegionValidity>,
    pub(crate) pause: Option<crate::linux::pause::SegmentGate>,
}

/// Capture `dur_ms` of the granted PipeWire `node` over the portal remote `pw_fd`:
/// encode frames to `raw_path` (.mp4, variable PTS) and return absolute compositor-space
/// cursor metadata plus the negotiated physical frame size. Both metadata callbacks and
/// evdev clicks stamp the shared `start` clock. Stops early if `stop` is set.
///
pub struct PipewireCaptureOutput {
    pub captured: PipewireCursorCapture,
    pub stopped_reason: Option<String>,
}

/// A pending Pause or a Resume without a new retained picture belongs to the
/// shared pause worker. It must report the source failure without ending the
/// take. Once running with a real picture, source loss ends the ordinary take.
fn region_failure_ends_take(pause: Option<&crate::linux::pause::SegmentGate>) -> bool {
    pause.is_none_or(|gate| {
        !gate.control.gate.is_paused()
            && !gate
                .control
                .command()
                .is_some_and(|command| command.kind == crate::StreamBoundaryKind::Pause)
            && (gate.resume_generation.is_none() || gate.accepted_frames() > 0)
    })
}

pub fn capture(request: PipewireCaptureRequest) -> Result<PipewireCaptureOutput, String> {
    let PipewireCaptureRequest {
        pw_fd,
        node,
        source_serial,
        dur_ms,
        start,
        stop,
        clock,
        raw_path,
        ff_bin,
        output_canvas,
        window_content_size,
        readiness,
        active_preview,
        region,
        region_validity,
        pause,
    } = request;
    if output_canvas.is_some_and(|(width, height)| {
        [width, height]
            .into_iter()
            .any(|side| !(2..=16_384).contains(&side) || side % 2 != 0)
    }) {
        return Err("The original recording canvas is not a supported picture size.".into());
    }
    if let Some(region) = region {
        crate::linux_region::validate_region(region).map_err(|error| error.to_string())?;
    }
    let region_requested = region.is_some();
    if region_requested && (pw_fd.is_none() || source_serial.is_none()) {
        return Err("Region capture requires its consented portal remote and source serial".into());
    }
    if region_requested
        && !region_validity
            .as_ref()
            .is_some_and(crate::LinuxRegionValidity::is_live)
    {
        return Err("The shared display closed. Choose another source before resuming.".into());
    }
    // NOTE: PipeWire callbacks are extern "C", so a panic inside one aborts the process
    // (non-unwinding) rather than propagating — the default panic hook still prints the
    // message+location to stderr before the abort, which is enough to diagnose. (An
    // earlier debug build also wrote the panic to a fixed /tmp path; removed — that's a
    // symlink-attack vector, and a library shouldn't replace the global panic hook.)
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|e| format!("pw mainloop: {e}"))?;
    let context =
        pw::context::ContextRc::new(&mainloop, None).map_err(|e| format!("pw context: {e}"))?;
    // Portal path: connect over the restricted remote fd. A direct-session caller
    // (pw_fd = None): connect to the default user PipeWire and use the node id.
    let core = match pw_fd {
        Some(fd) => context
            .connect_fd_rc(fd, None)
            .map_err(|e| format!("pw connect_fd: {e}"))?,
        None => context
            .connect_rc(None)
            .map_err(|e| format!("pw connect: {e}"))?,
    };

    let state = Rc::new(RefCell::new(State {
        start,
        raw_path,
        ff_bin,
        output_canvas,
        window_content_size,
        window_crop: None,
        ff_pixel_format: "bgr0",
        width: 0,
        height: 0,
        bpp: 4,
        preview_format: SourcePreviewPixelFormat::Bgrx,
        active_preview,
        ff_stdin: None,
        ff_child: None,
        cursor_metadata: Vec::new(),
        cursor_invalidations: Vec::new(),
        frames: 0,
        pixel_frames: 0,
        capture_start_ms: None,
        readiness,
        pause: pause.clone(),
        held: None,
        spawn_failed: false,
        region,
        negotiated_format: None,
        region_failure: None,
    }));

    let mut stream_props = properties! {
        *pw::keys::MEDIA_TYPE => "Video",
        *pw::keys::MEDIA_CATEGORY => "Capture",
        *pw::keys::MEDIA_ROLE => "Screen",
    };
    if let Some(serial) = source_serial {
        if serial == 0 || !region_requested || region_validity.is_none() {
            return Err("Region source serial requires a live cropped portal grant".into());
        }
        stream_props.insert("target.object", serial.to_string());
        stream_props.insert("node.dont-fallback", "true");
        stream_props.insert("node.dont-reconnect", "true");
        stream_props.insert("node.dont-move", "true");
    } else if region_requested {
        return Err("Region capture requires a stable PipeWire source serial".into());
    }
    let stream = pw::stream::StreamBox::new(&core, "shellx-record", stream_props)
        .map_err(|e| format!("pw stream: {e}"))?;

    let s_param = state.clone();
    let s_proc = state.clone();
    let s_event = state.clone();
    let stop_event = stop.clone();
    let stop_param = stop.clone();
    let clock_event = clock.clone();
    let clock_param = clock.clone();
    let quit_event = mainloop.downgrade();
    let quit_param = mainloop.downgrade();
    let quit_process = mainloop.downgrade();
    let stop_process = stop.clone();
    let clock_process = clock.clone();
    let pause_process = pause.clone();
    let region_validity_process = region_validity.clone();
    let _listener = stream
        .add_local_listener_with_user_data(())
        .state_changed(move |_, _, _, current| {
            let Ok(mut st) = s_event.try_borrow_mut() else { return };
            if st.region.is_some() && (matches!(current, pw::stream::StreamState::Error(_))
                || (st.negotiated_format.is_some() && matches!(current, pw::stream::StreamState::Unconnected))) {
                st.region_failure.get_or_insert_with(|| "The shared display disconnected. Keep the saved part and choose the area again.".into());
                if region_failure_ends_take(st.pause.as_ref()) {
                    clock_event.stop_capture_at(&stop_event, Instant::now());
                }
                if let Some(mainloop) = quit_event.upgrade() { mainloop.quit(); }
            }
        })
        .param_changed(move |stream, _, id, param| {
            let Some(param) = param else { return };
            if id != ParamType::Format.as_raw() {
                return;
            }
            let mut info = VideoInfoRaw::default();
            if info.parse(param).is_err() {
                return;
            }
            // Set format + spawn ffmpeg, then RELEASE the borrow BEFORE update_params:
            // update_params can synchronously re-enter the callbacks, and a second
            // borrow_mut while this one is held would panic (→ abort in the C trampoline).
            {
                let mut st = s_param.borrow_mut();
                if st.region.is_some() && !matches!(info.format(), VideoFormat::BGRx | VideoFormat::BGRA | VideoFormat::RGBx | VideoFormat::RGBA | VideoFormat::RGB | VideoFormat::BGR) {
                    st.region_failure.get_or_insert_with(|| "The shared display uses an unsupported pixel format. Choose the area again.".into());
                    if region_failure_ends_take(st.pause.as_ref()) {
                        clock_param.stop_capture_at(&stop_param, Instant::now());
                    }
                    if let Some(mainloop) = quit_param.upgrade() { mainloop.quit(); }
                    return;
                }
                let format = (info.size().width, info.size().height, info.format().as_raw());
                if validate_region_format(st.region, st.negotiated_format, format).is_err() {
                    st.region_failure.get_or_insert_with(|| "The shared display closed or changed. The cropped part was saved. Choose the area again.".into());
                    if region_failure_ends_take(st.pause.as_ref()) {
                        clock_param.stop_capture_at(&stop_param, Instant::now());
                    }
                    if let Some(mainloop) = quit_param.upgrade() { mainloop.quit(); }
                    return;
                }
                if st.region_failure.is_some() || st.ff_stdin.is_some() || st.spawn_failed {
                    return; // already negotiated, or permanently invalidated
                }
                st.negotiated_format = Some(format);
                st.width = info.size().width;
                st.height = info.size().height;
                st.bpp = bytes_per_pixel(info.format());
                st.preview_format = preview_format(info.format());
                let pf = ff_pix_fmt(info.format());
                st.ff_pixel_format = pf;
                if st.window_content_size.is_none() {
                    spawn_ffmpeg(&mut st, pf);
                }
            }
            // Declare the cursor meta so mutter attaches SPA_META_Cursor to buffers.
            let bytes = cursor_meta_param_bytes();
            if let Some(meta_pod) = Pod::from_bytes(&bytes) {
                let _ = stream.update_params(&mut [meta_pod]);
            }
        })
        .process(move |stream, _| {
            if region_validity_process.as_ref().is_some_and(|grant| !grant.is_live()) {
                if let Ok(mut state) = s_proc.try_borrow_mut() {
                    state.region_failure.get_or_insert_with(||
                        "The shared display closed. Keep the saved part and choose the area again.".into());
                }
                if region_failure_ends_take(pause_process.as_ref()) {
                    clock_process.stop_capture_at(&stop_process, Instant::now());
                }
                if let Some(mainloop) = quit_process.upgrade() { mainloop.quit(); }
                return;
            }
            // The safe Buffer guard ties the dequeued buffer to this stream and
            // automatically requeues it on every return path.
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            // PipeWire can drive process() re-entrantly (e.g. from inside the
            // update_params() call in param_changed). Skip rather than panicking if
            // that callback still owns the shared RefCell borrow.
            let Ok(mut st) = s_proc.try_borrow_mut() else {
                return;
            };
            if st.region_failure.is_some() { return; }
            // This is the SPA callback time. Encoding can block for tens of
            // milliseconds and must not make cursor metadata appear later.
            let callback_at = Instant::now();
            let callback_ms =
                u64::try_from(callback_at.saturating_duration_since(st.start).as_millis())
                    .unwrap_or(u64::MAX);
            st.frames = st.frames.saturating_add(1);

            // A zero-size chunk is cursor-only; validate the initialized map
            // before the shared pixel writer applies the pause gate.
            if let Some(data) = buffer.datas_mut().first_mut() {
                if !data.as_raw().chunk.is_null() {
                    let chunk = data.chunk();
                    let layout = (
                        usize::try_from(chunk.size()),
                        usize::try_from(chunk.offset()),
                        usize::try_from(chunk.stride()),
                    );
                    if let (Ok(size), Ok(offset), Ok(stride), Some(mapped)) =
                        (layout.0, layout.1, layout.2, data.data())
                    {
                        if let Some(valid) = valid_chunk_data(mapped, offset, size) {
                            if st.window_content_size.is_some()
                                && st.ff_stdin.is_none()
                                && !st.spawn_failed
                            {
                                // A short producer chunk is not a first window
                                // picture. Wait for one complete mapped frame
                                // before deciding that its alpha has no bounds.
                                if crate::linux_region::region_frame_layout(
                                    None,
                                    (st.width, st.height),
                                    st.bpp,
                                    stride,
                                    offset,
                                    valid.len(),
                                )
                                .is_none()
                                {
                                    return;
                                }
                                let crop = encoder::window_alpha_crop(
                                    valid,
                                    (st.width, st.height),
                                    st.bpp,
                                    stride,
                                    offset,
                                ).or_else(|| {
                                    st.window_content_size.and_then(|(width, height)| {
                                        (width < st.width || height < st.height)
                                            .then_some((0, 0, width, height))
                                    })
                                });
                                let Some(crop) = crop else {
                                    st.region_failure = Some("The selected window supplied no usable picture bounds. Choose another source before resuming.".into());
                                    st.spawn_failed = true;
                                    if let Some(mainloop) = quit_process.upgrade() {
                                        mainloop.quit();
                                    }
                                    return;
                                };
                                st.window_crop = Some(crop);
                                let pf = st.ff_pixel_format;
                                spawn_ffmpeg(&mut st, pf);
                            }
                            pixels::write_captured_frame(
                                &mut st,
                                callback_at,
                                valid,
                                stride,
                                offset,
                            );
                        }
                    }
                }
            }

            // Typed metadata lookup validates the SPA meta type and minimum struct
            // size before exposing the cursor wrapper.
            if st
                .pause
                .as_ref()
                .is_some_and(|gate| gate.frame_time(callback_at).is_none() || callback_ms >= gate.deadline_ms())
            {
                return;
            }
            if let Some(cursor) = buffer.find_meta::<spa::buffer::meta::MetaCursor>() {
                if cursor.id() != 0 {
                    let position = cursor.position();
                    let (x, y) = (f64::from(position.x), f64::from(position.y));
                    if x >= 0.0 && y >= 0.0 && x < f64::from(st.width) && y < f64::from(st.height) {
                        st.cursor_metadata.push(CursorMetadataSample {
                            t_ms: callback_ms,
                            x,
                            y,
                        });
                    } else {
                        st.cursor_invalidations.push(callback_ms);
                    }
                } else {
                    st.cursor_invalidations.push(callback_ms);
                }
            }
        })
        .register()
        .map_err(|e| format!("pw register: {e}"))?;

    // video/raw format — NO DMA-BUF modifiers, so mutter hands MemFd (CPU-readable).
    let obj = pw::spa::pod::object!(
        pw::spa::utils::SpaTypes::ObjectParamFormat,
        pw::spa::param::ParamType::EnumFormat,
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::MediaType,
            Id,
            pw::spa::param::format::MediaType::Video
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::MediaSubtype,
            Id,
            pw::spa::param::format::MediaSubtype::Raw
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            pw::spa::param::video::VideoFormat::BGRx,
            pw::spa::param::video::VideoFormat::RGBx,
            pw::spa::param::video::VideoFormat::BGRA,
            pw::spa::param::video::VideoFormat::RGBA,
            pw::spa::param::video::VideoFormat::RGB,
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            pw::spa::utils::Rectangle {
                width: 1920,
                height: 1080
            },
            pw::spa::utils::Rectangle {
                width: 1,
                height: 1
            },
            pw::spa::utils::Rectangle {
                width: 8192,
                height: 8192
            }
        ),
        pw::spa::pod::property!(
            pw::spa::param::format::FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            pw::spa::utils::Fraction { num: 30, denom: 1 },
            pw::spa::utils::Fraction { num: 0, denom: 1 },
            pw::spa::utils::Fraction { num: 120, denom: 1 }
        ),
    );
    let values: Vec<u8> = PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &pw::spa::pod::Value::Object(obj),
    )
    .map_err(|e| format!("serialize format: {e}"))?
    .0
    .into_inner();
    let mut params = [Pod::from_bytes(&values).ok_or_else(|| "build format pod".to_string())?];

    stream
        .connect(
            spa::utils::Direction::Input,
            if source_serial.is_some() {
                None
            } else {
                Some(node)
            },
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(|e| format!("pw connect: {e}"))?;

    // Quit when the duration elapses OR the caller signals stop. Poll on a timer.
    let deadline = start.checked_add(Duration::from_millis(dur_ms));
    let timer_pause = pause.clone();
    let timer_stop = stop.clone();
    let preparing_since = Instant::now();
    let timer_state = state.clone();
    let weak = mainloop.downgrade();
    let _timer = mainloop.loop_().add_timer(move |_| {
        let region_invalid = region_validity
            .as_ref()
            .is_some_and(|validity| !validity.is_live());
        if region_invalid {
            if let Ok(mut state) = timer_state.try_borrow_mut() {
                state.region_failure.get_or_insert_with(|| {
                    "The shared display closed. Keep the saved part and choose the area again."
                        .into()
                });
            }
            if region_failure_ends_take(timer_pause.as_ref()) {
                clock.stop_capture_at(&timer_stop, Instant::now());
            }
        }
        if let Ok(mut state) = timer_state.try_borrow_mut() {
            // The owner's verdict on the held first picture may arrive while
            // the screen is static and no further callback follows.
            pixels::settle_held_picture(&mut state);
        }
        let now = Instant::now();
        let paused = timer_pause.as_ref().is_some_and(|gate| {
            gate.cancelled()
                || gate.probe_complete()
                || gate.recording_closed()
                || gate
                    .control
                    .command()
                    .is_some_and(|command| command.kind == crate::StreamBoundaryKind::Pause)
        });
        let expired = timer_pause.as_ref().map_or_else(
            || deadline.is_some_and(|deadline| now >= deadline),
            |gate| {
                u64::try_from(now.saturating_duration_since(start).as_millis()).unwrap_or(u64::MAX)
                    >= gate.deadline_ms()
            },
        );
        let failed_start = timer_pause.is_some()
            && preparing_since.elapsed() >= Duration::from_secs(5)
            && timer_state
                .try_borrow()
                .is_ok_and(|state| state.pixel_frames == 0 && state.held.is_none())
            && timer_pause
                .as_ref()
                .is_some_and(|gate| gate.waiting_for_picture());
        let encoder_failed = timer_pause.is_some()
            && timer_state.try_borrow_mut().is_ok_and(|mut state| {
                let failed = state
                    .ff_child
                    .as_mut()
                    .is_some_and(|child| !matches!(child.try_wait(), Ok(None)));
                state.spawn_failed |= failed;
                state.spawn_failed
            });
        if region_invalid
            || timer_stop.load(Ordering::Relaxed)
            || paused
            || expired
            || failed_start
            || encoder_failed
            || timer_pause.is_some()
                && timer_state
                    .try_borrow()
                    .is_ok_and(|state| state.spawn_failed)
        {
            if let Some(ml) = weak.upgrade() {
                ml.quit();
            }
        }
    });
    let _ = _timer.update_timer(
        Some(Duration::from_millis(if pause.is_some() {
            10
        } else {
            100
        })),
        Some(Duration::from_millis(if pause.is_some() {
            10
        } else {
            100
        })),
    );

    mainloop.run();
    let capture_end_ms = pause.as_ref().map_or_else(
        || u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
        |gate| gate.end_ms(start, Instant::now()),
    );

    // Finalize: close ffmpeg's stdin (EOF) and wait so the mp4 is flushed/moov-written.
    let (
        stdin,
        child,
        mut cursor_metadata,
        cursor_invalidations,
        pixel_frames,
        frame_width,
        frame_height,
        window_crop,
        capture_start_ms,
        encoder_failed,
    ) = {
        let mut st = state.borrow_mut();
        // An admitted Resume whose first picture was not written yet.
        pixels::settle_held_picture(&mut st);
        st.held = None;
        encoder::park_preflight(&mut st);
        (
            st.ff_stdin.take(),
            st.ff_child.take(),
            std::mem::take(&mut st.cursor_metadata),
            std::mem::take(&mut st.cursor_invalidations),
            st.pixel_frames,
            st.width,
            st.height,
            st.window_crop,
            st.capture_start_ms,
            st.spawn_failed,
        )
    };
    drop(stdin); // EOF to ffmpeg
    if let Some(child) = child {
        let finished = encoder::finish(child, pause.is_some());
        if pixel_frames > 0 {
            finished?;
        }
    }
    if pause.is_some() && encoder_failed && pixel_frames > 0 {
        return Err(
            "The screen encoder stopped accepting pictures. Earlier parts were kept.".into(),
        );
    }
    // Gate on REAL pixel frames written, not dequeued buffers: a stream that only
    // delivered cursor-only buffers would pass a `frames`-based guard with an empty
    // mp4 (the oversized-buffer regression).
    let region_failure = state.borrow().region_failure.clone();
    if pixel_frames == 0 && pause.is_none() {
        return Err(region_failure
            .unwrap_or_else(|| "no video frames captured from PipeWire node".to_string()));
    }
    if pixel_frames == 0
        && pause
            .as_ref()
            .is_some_and(|gate| gate.resume_generation.is_some())
        && !stop.load(Ordering::Acquire)
    {
        if let Some(reason) = region_failure {
            return Err(reason);
        }
    }
    if pixel_frames == 0
        && !stop.load(Ordering::Acquire)
        && pause.as_ref().is_some_and(|gate| {
            !gate.probe_complete()
                && !gate.cancelled()
                && !gate.recording_closed()
                && !gate
                    .control
                    .command()
                    .is_some_and(|command| command.kind == crate::StreamBoundaryKind::Pause)
        })
    {
        return Err(
            region_failure.unwrap_or_else(|| "The shared screen supplied no picture.".to_string())
        );
    }
    let (frame_width, frame_height) = if let Some(canvas) = output_canvas {
        let (crop_left, crop_top, source_width, source_height) =
            region.map_or((0, 0, frame_width, frame_height), |crop| {
                let (left, top, width, height, _, _) = crop.native_parts();
                (left, top, width, height)
            });
        let (crop_left, crop_top, source_width, source_height) =
            window_crop.unwrap_or((crop_left, crop_top, source_width, source_height));
        let (fit_left, fit_top, fit_width, fit_height) =
            encoder::recording_fit_geometry((source_width, source_height), canvas)
                .ok_or("The selected screen cannot fit the recording picture.")?;
        cursor_metadata.retain_mut(|sample| {
            let x = sample.x - f64::from(crop_left);
            let y = sample.y - f64::from(crop_top);
            if !(0.0..f64::from(source_width)).contains(&x)
                || !(0.0..f64::from(source_height)).contains(&y)
            {
                return false;
            }
            sample.x = f64::from(fit_left) + x * f64::from(fit_width) / f64::from(source_width);
            sample.y = f64::from(fit_top) + y * f64::from(fit_height) / f64::from(source_height);
            true
        });
        canvas
    } else {
        (frame_width, frame_height)
    };
    let capture_start_ms = capture_start_ms.unwrap_or(capture_end_ms);
    Ok(PipewireCaptureOutput {
        stopped_reason: region_failure,
        captured: PipewireCursorCapture {
            metadata: cursor_metadata,
            invalidations: cursor_invalidations,
            segments: if pixel_frames == 0 {
                Vec::new()
            } else {
                vec![CaptureSegment {
                    start_ms: capture_start_ms,
                    end_ms: capture_end_ms,
                }]
            },
            frame_width,
            frame_height,
            capture_start_ms,
            capture_end_ms,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::{deliver_pixel_frame, preview_format, valid_chunk_data, write_depadded};
    use crate::source_preview_bitmap::SourcePreviewPixelFormat;

    use pipewire::spa::param::video::VideoFormat;

    #[test]
    fn negotiated_native_layout_is_preserved_for_the_encoder_frame_tap() {
        assert_eq!(
            preview_format(VideoFormat::BGRx),
            SourcePreviewPixelFormat::Bgrx
        );
        assert_eq!(
            preview_format(VideoFormat::BGRA),
            SourcePreviewPixelFormat::Bgra
        );
        assert_eq!(
            preview_format(VideoFormat::RGBx),
            SourcePreviewPixelFormat::Rgbx
        );
        assert_eq!(
            preview_format(VideoFormat::RGBA),
            SourcePreviewPixelFormat::Rgba
        );
        assert_eq!(
            preview_format(VideoFormat::RGB),
            SourcePreviewPixelFormat::Rgb
        );
        assert_eq!(
            preview_format(VideoFormat::BGR),
            SourcePreviewPixelFormat::Bgr
        );
    }

    // 2x2 BGRx packed frame: pass-through unchanged.
    #[test]
    fn packed_passthrough() {
        let (w, h, bpp) = (2usize, 2usize, 4usize);
        let row = w.checked_mul(bpp).unwrap();
        let len = row.checked_mul(h).unwrap();
        let data: Vec<u8> = (1..=u8::try_from(len).unwrap()).collect();
        let mut out = Vec::new();
        assert!(write_depadded(&mut out, &data, w, h, bpp, row, 0));
        assert_eq!(out, data);
    }

    // stride == 0 is treated as packed (some producers leave it unset).
    #[test]
    fn zero_stride_is_packed() {
        let (w, h, bpp) = (2usize, 2usize, 4usize);
        let len = w
            .checked_mul(bpp)
            .and_then(|value| value.checked_mul(h))
            .unwrap();
        let data: Vec<u8> = (1..=u8::try_from(len).unwrap()).collect();
        let mut out = Vec::new();
        assert!(write_depadded(&mut out, &data, w, h, bpp, 0, 0));
        assert_eq!(out, data);
    }

    // Padded: stride 12 > row_bytes 8 (4 bytes of pad per row) → rows de-padded.
    #[test]
    fn padded_depad() {
        let (w, h, bpp) = (2usize, 2usize, 4usize);
        let row = w.checked_mul(bpp).unwrap();
        let stride = 12usize;
        let mut data = vec![0u8; stride.checked_mul(h).unwrap()];
        for r in 0..h {
            for b in 0..row {
                let dst = r
                    .checked_mul(stride)
                    .and_then(|v| v.checked_add(b))
                    .unwrap();
                let value = r
                    .checked_mul(row)
                    .and_then(|v| v.checked_add(b))
                    .and_then(|v| v.checked_add(1))
                    .and_then(|v| u8::try_from(v).ok())
                    .unwrap();
                data[dst] = value;
            }
        }
        let mut out = Vec::new();
        assert!(write_depadded(&mut out, &data, w, h, bpp, stride, 0));
        // pad bytes (indices 8..12 of each row) must be dropped.
        assert_eq!(out, (1..=16).collect::<Vec<u8>>());
    }

    // Non-zero offset (data starts partway into the block).
    #[test]
    fn offset_depad() {
        let (w, h, bpp) = (2usize, 1usize, 4usize);
        let row = w.checked_mul(bpp).unwrap();
        let stride = 8usize;
        let offset = 4usize;
        let len = stride
            .checked_mul(h)
            .and_then(|value| value.checked_add(offset))
            .unwrap();
        let mut data = vec![0u8; len];
        for b in 0..row {
            data[offset + b] = (b + 1) as u8;
        }
        let mut out = Vec::new();
        assert!(write_depadded(&mut out, &data, w, h, bpp, stride, offset));
        assert_eq!(out, (1..=8).collect::<Vec<u8>>());
    }

    // Geometry doesn't fit in `data` → drop the frame (no panic, no OOB, no output).
    #[test]
    fn out_of_bounds_drops() {
        let (w, h, bpp) = (4usize, 4usize, 4usize); // needs 64 packed bytes
        let data = vec![0u8; 10]; // far too small
        let mut out = Vec::new();
        assert!(!write_depadded(&mut out, &data, w, h, bpp, 0, 0));
        assert!(out.is_empty());
    }

    // stride < row_bytes is invalid → reject (don't shear/overread).
    #[test]
    fn stride_too_small_drops() {
        let (w, h, bpp) = (4usize, 2usize, 4usize); // row_bytes 16
        let data = vec![0u8; 64];
        let mut out = Vec::new();
        assert!(!write_depadded(&mut out, &data, w, h, bpp, 8, 0));
        assert!(out.is_empty());
    }

    #[test]
    fn chunk_bounds_reject_empty_overflowing_or_truncated_ranges() {
        let data = [0u8; 16];
        assert!(valid_chunk_data(&data, 0, 0).is_none());
        assert!(valid_chunk_data(&data, usize::MAX, 2).is_none());
        assert!(valid_chunk_data(&data, 12, 8).is_none());
        assert_eq!(valid_chunk_data(&data, 4, 8).unwrap().len(), 12);
    }

    struct FailingWriter;

    impl std::io::Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("closed"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn failed_encoder_write_does_not_count_as_a_frame() {
        let mut writer = FailingWriter;
        assert!(!write_depadded(&mut writer, &[0u8; 16], 2, 2, 4, 0, 0));
    }

    struct SlowWriter {
        bytes: Vec<u8>,
        entered_ms: Option<u64>,
        start: std::time::Instant,
    }

    impl std::io::Write for SlowWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.entered_ms = Some(self.start.elapsed().as_millis() as u64);
            std::thread::sleep(std::time::Duration::from_millis(40));
            self.bytes.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn first_frame_origin_is_the_same_callback_tick_as_its_cursor_metadata() {
        let start = std::time::Instant::now();
        let mut origin = None;
        assert!(deliver_pixel_frame(start, 418, &mut origin, || true));
        assert_eq!(origin, Some(418));
    }

    #[test]
    fn slow_first_write_preserves_source_clock_and_later_frames_keep_it() {
        let start = std::time::Instant::now();
        let mut origin = None;
        let mut writer = SlowWriter {
            bytes: Vec::new(),
            entered_ms: None,
            start,
        };
        let frame = [7u8; 16];
        assert!(deliver_pixel_frame(start, 0, &mut origin, || {
            write_depadded(&mut writer, &frame, 2, 2, 4, 0, 0)
        }));
        let first_origin = origin.unwrap();
        assert!(first_origin <= writer.entered_ms.unwrap());
        assert!(start.elapsed().as_millis() >= u128::from(first_origin) + 40);
        assert_eq!(writer.bytes, frame);

        assert!(deliver_pixel_frame(start, 0, &mut origin, || {
            write_depadded(&mut writer, &frame, 2, 2, 4, 0, 0)
        }));
        assert_eq!(origin, Some(first_origin));
        assert_eq!(writer.bytes.len(), 32);
    }

    #[test]
    fn failed_or_invalid_first_frame_does_not_publish_origin() {
        let start = std::time::Instant::now();
        let mut origin = None;
        assert!(!deliver_pixel_frame(start, 0, &mut origin, || {
            write_depadded(&mut FailingWriter, &[0u8; 16], 2, 2, 4, 0, 0)
        }));
        assert_eq!(origin, None);
        let mut out = Vec::new();
        assert!(!deliver_pixel_frame(start, 0, &mut origin, || {
            write_depadded(&mut out, &[0u8; 1], 2, 2, 4, 0, 0)
        }));
        assert_eq!(origin, None);
        assert!(out.is_empty());
        assert!(deliver_pixel_frame(start, 0, &mut origin, || {
            write_depadded(&mut out, &[0u8; 16], 2, 2, 4, 0, 0)
        }));
        let first_origin = origin;
        assert!(first_origin.is_some());
        assert!(!deliver_pixel_frame(start, 0, &mut origin, || {
            write_depadded(&mut FailingWriter, &[0u8; 16], 2, 2, 4, 0, 0)
        }));
        assert_eq!(origin, first_origin);
    }

    #[test]
    fn partial_frame_write_does_not_publish_origin() {
        struct FailAfterFirstRow(Vec<u8>);
        impl std::io::Write for FailAfterFirstRow {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if !self.0.is_empty() {
                    return Err(std::io::Error::other("pipe closed after first row"));
                }
                self.0.extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut writer = FailAfterFirstRow(Vec::new());
        let mut origin = None;
        assert!(!deliver_pixel_frame(
            std::time::Instant::now(),
            0,
            &mut origin,
            || write_depadded(&mut writer, &[0u8; 24], 2, 2, 4, 12, 0)
        ));
        assert_eq!(writer.0.len(), 8);
        assert_eq!(origin, None);
    }

    #[test]
    fn sparse_ffmpeg_checkpoint_preserves_frames_without_extrapolating_stop() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sparse.mp4");
        let start = std::time::Instant::now();
        let mut state = super::State {
            start,
            raw_path: path.to_str().unwrap().to_owned(),
            ff_bin: "ffmpeg".to_owned(),
            output_canvas: None,
            window_content_size: None,
            window_crop: None,
            ff_pixel_format: "bgr0",
            width: 128,
            height: 128,
            bpp: 4,
            preview_format: SourcePreviewPixelFormat::Bgrx,
            active_preview: None,
            ff_stdin: None,
            ff_child: None,
            cursor_metadata: Vec::new(),
            cursor_invalidations: Vec::new(),
            frames: 0,
            pixel_frames: 0,
            capture_start_ms: None,
            readiness: None,
            pause: None,
            held: None,
            spawn_failed: false,
            region: None,
            negotiated_format: None,
            region_failure: None,
        };
        super::spawn_ffmpeg(&mut state, "bgr0");
        let mut stdin = state.ff_stdin.take().expect("installed ffmpeg input");
        let schedule = [0, 120, 240, 360, 860, 1360, 1860];
        let mut delivered = 0;
        for (index, at_ms) in schedule.into_iter().enumerate() {
            let at = start + std::time::Duration::from_millis(at_ms);
            std::thread::sleep(at.saturating_duration_since(std::time::Instant::now()));
            let frame = [u8::try_from(index * 25).unwrap(), 100, 150, 0].repeat(128 * 128);
            assert!(deliver_pixel_frame(
                start,
                at_ms,
                &mut state.capture_start_ms,
                || { write_depadded(&mut stdin, &frame, 128, 128, 4, 0, 0) }
            ));
            delivered += 1;
        }
        let observed_ms =
            u64::try_from(start.elapsed().as_millis()).unwrap() - state.capture_start_ms.unwrap();
        drop(stdin);
        let mut child = state.ff_child.take().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("sparse encoder did not close after EOF");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let probe = std::process::Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-count_frames",
                "-show_entries",
                "stream=nb_read_frames:format=duration",
                "-of",
                "json",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let facts: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
        let decoded: u64 = facts["streams"][0]["nb_read_frames"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let media_ms = facts["format"]["duration"]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap()
            * 1000.0;
        assert_eq!(
            decoded, delivered,
            "encoder must preserve actual sparse frames"
        );
        assert!(
            media_ms <= observed_ms as f64 + 200.0,
            "checkpoint duration {media_ms} exceeds observed span {observed_ms}"
        );
    }
}
