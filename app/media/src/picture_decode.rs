//! Decode a still once, without the looping input used by the renderer.
use cut_core::{error_codes, CutError};
use std::{path::Path, process::Command, time::Duration};

const DECODE_BUDGET: Duration = Duration::from_secs(10);
// The decoder checks pixel count before allocating the full frame. Also cap
// individual allocations and avoid concurrent frame decoding for this check.
const MAX_PIXELS: &str = "67108864";
const MAX_ALLOCATION: &str = "268435456";

/// Admission check without changing the existing asynchronous admission of
/// video/audio. Probe by content, not just the suffix (a PNG may be renamed).
pub fn check_if_picture(path: &Path) -> Result<(), CutError> {
    let image_suffix = path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
        matches!(
            s.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "bmp" | "webp" | "tif" | "tiff"
        )
    });
    if image_suffix {
        return check(path);
    }
    let control = crate::ffmpeg::bounded_current_control(DECODE_BUDGET);
    // These are the single-picture demuxers recognized by the media probe.
    // Identify them without decoding frames to fill in stream information.
    if probe_format(path, &control).is_ok_and(|format| {
        matches!(
            format.as_str(),
            "png_pipe" | "jpeg_pipe" | "image2" | "bmp_pipe" | "webp_pipe" | "tiff_pipe"
        )
    }) {
        decode(path, &control)?;
    }
    Ok(())
}

/// No `-loop`: some malformed PNGs spin in the looping demuxer even after TERM.
/// The owned process budget also covers files whose decoder itself stalls.
pub fn check(path: &Path) -> Result<(), CutError> {
    check_with_budget(path, DECODE_BUDGET)
}

/// A media-check pass gives each child only its remaining shared deadline.
/// Admission still uses `check` and its original per-picture 10 s budget.
pub fn check_with_budget(path: &Path, budget: Duration) -> Result<(), CutError> {
    let control = crate::ffmpeg::bounded_current_control(budget.min(DECODE_BUDGET));
    decode(path, &control)
}

fn probe_format(
    path: &Path,
    control: &crate::ffmpeg::OwnedProcessControl,
) -> Result<String, CutError> {
    crate::ffmpeg::probe_literal_format(
        path,
        &["-max_alloc", MAX_ALLOCATION, "-nofind_stream_info"],
        control,
    )
}

fn decode(path: &Path, control: &crate::ffmpeg::OwnedProcessControl) -> Result<(), CutError> {
    let mut command = Command::new(crate::ffmpeg::ffmpeg_bin());
    command.args([
        "-nostdin",
        "-v",
        "error",
        "-max_alloc",
        MAX_ALLOCATION,
        "-filter_threads",
        "1",
        "-threads",
        "1",
        "-max_pixels",
        MAX_PIXELS,
        "-nofind_stream_info",
    ]);
    crate::ffmpeg::push_ffmpeg_literal_input_with_probe(&mut command, path, |literal| {
        probe_format(literal, control).map(|format| format.split(',').any(|name| name == "image2"))
    })
    .map_err(|error| picture_process_error(path, error))?;
    command.args([
        "-map",
        "0:v:0",
        "-frames:v",
        "1",
        "-vf",
        "scale=1:1",
        "-pix_fmt",
        "rgb24",
        "-threads",
        "1",
        "-f",
        "rawvideo",
        "pipe:1",
    ]);
    let output = crate::ffmpeg::run_owned_command(&mut command, control, "check picture decode")
        .map_err(|error| picture_process_error(path, error))?;
    if output.status.success() && output.stdout.len() == 3 {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    tracing::debug!(source = ?path, code = output.status.code(), diagnostic = ?detail, "Picture decode failed");
    if [
        "exceeds specified max pixel count",
        "Cannot allocate memory",
        "Not enough space",
    ]
    .iter()
    .any(|reason| detail.contains(reason))
    {
        return Err(CutError::new(
            error_codes::UNREADABLE_MEDIA,
            "This picture is too large to use in Cut.",
            "The picture exceeded the size or memory limit for decoding.",
        )
        .with_suggested_action("Export a smaller copy of the picture, then try again."));
    }
    let message = path
        .file_name()
        .map(|name| {
            format!(
                "This picture file is damaged and cannot be used: {}",
                name.to_string_lossy()
            )
        })
        .unwrap_or_else(|| "This picture file is damaged and cannot be used".into());
    Err(CutError::new(
        error_codes::UNREADABLE_MEDIA,
        message,
        "Cut could not decode a complete picture frame.",
    )
    .with_suggested_action(
        "Copy or export the picture again from its original source, then import the new copy.",
    ))
}

fn picture_process_error(path: &Path, mut error: CutError) -> CutError {
    tracing::debug!(source = ?path, code = %error.code, diagnostic = ?error.cause, "Picture check stopped");
    error.cause = match error.code.as_str() {
        error_codes::UNREADABLE_MEDIA => "Cut could not safely identify the picture format.",
        error_codes::TOOL_MISSING => "The video tool needed to check the picture is unavailable.",
        error_codes::RENDER_CANCELLED => "The picture check was canceled.",
        _ if error.message == "operation timed out" => "The picture check ran out of time.",
        _ => "The video tool could not complete the picture check.",
    }
    .into();
    error
}
