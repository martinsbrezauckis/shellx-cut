//! ffmpeg.rs — decode / encode / probe via the `ffmpeg` + `ffprobe` binaries.
//!
//! We shell out to ffmpeg (same approach as ShellX Cut) rather than link libav:
//! simpler, fewer build deps, trivially cross-platform. Binary location honours
//! `SHELLX_RECORD_FFMPEG` / `SHELLX_RECORD_FFPROBE` overrides (needed when running
//! the Windows .exe via WSL interop, where ffmpeg lives at a Windows path), else
//! falls back to `ffmpeg` / `ffprobe` on PATH.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

pub(crate) use cut_media::ffmpeg::push_ffprobe_literal_input;
use cut_media::video_color::{ColorFacts, PROBE_FIELDS};
use record_core::{error_codes, RecordError, Result};

mod camera;
mod pipeline;
mod process;
#[cfg(test)]
mod tests;
pub use camera::{
    decode_square, decode_square_with_control, stream_square_with_control, CameraFrameStream,
};
pub use pipeline::{
    compose_workers, encode_frames, mp4_to_gif, mp4_to_gif_with_control, render_pipe,
    render_pipe_parallel_with_control, render_pipe_with_control, X264_EXPORT_PRESET,
    X264_POLISH_PRESET,
};
use process::ManagedChild;
pub use process::ProcessControl;

const DEFAULT_PROCESS_TIMEOUT: Duration = Duration::from_secs(30 * 60);

fn ffmpeg_bin() -> String {
    std::env::var("SHELLX_RECORD_FFMPEG").unwrap_or_else(|_| "ffmpeg".to_string())
}

fn ffprobe_bin() -> String {
    std::env::var("SHELLX_RECORD_FFPROBE").unwrap_or_else(|_| "ffprobe".to_string())
}

fn ff_err(ctx: &str, e: impl std::fmt::Display) -> RecordError {
    RecordError::new(error_codes::FFMPEG, ctx, e.to_string()).with_action(
        "ensure ffmpeg/ffprobe are installed and on PATH (or set SHELLX_RECORD_FFMPEG)",
    )
}

/// Install this recording operation's cancel signal and remaining deadline for
/// preparatory media work before its final child is spawned.
pub fn with_media_process_control<T>(control: &ProcessControl, run: impl FnOnce() -> T) -> T {
    let media_control = control.media_control();
    cut_media::ffmpeg::with_render_process_control(&media_control, run)
}

fn push_literal_input(command: &mut Command, path: &Path, control: &ProcessControl) -> Result<()> {
    with_media_process_control(control, || {
        cut_media::ffmpeg::push_ffmpeg_literal_input(command, path)
    })
    .map_err(|error| {
        let action = error.suggested_action.unwrap_or_else(|| {
            "use a readable copy of the media file and retry recording export".into()
        });
        RecordError::new(&error.code, error.message, error.cause).with_action(action)
    })
}

fn literal_input_args(path: &Path, control: &ProcessControl) -> Result<Vec<String>> {
    with_media_process_control(control, || {
        cut_media::ffmpeg::ffmpeg_literal_input_args(path)
    })
    .map_err(|error| {
        let action = error.suggested_action.unwrap_or_else(|| {
            "use a readable copy of the media file and retry recording export".into()
        });
        RecordError::new(&error.code, error.message, error.cause).with_action(action)
    })
}

fn default_control() -> ProcessControl {
    ProcessControl::bounded(DEFAULT_PROCESS_TIMEOUT, || false)
}

fn read_child_output(mut child: ManagedChild) -> Result<Output> {
    let stdout = child.take_stdout()?;
    let stderr = child.take_stderr()?;
    let stdout_reader = process::read_capped(stdout);
    let stderr_reader = process::read_stderr_tail(stderr);
    let status = child.wait();
    let stdout = process::finish_reader(stdout_reader, &mut child, "read ffmpeg stdout");
    let stderr = process::finish_reader(stderr_reader, &mut child, "read ffmpeg stderr");
    let status = status?;
    let stdout = stdout?;
    let stderr = stderr?;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// Run a finite ffmpeg-style command under the same cancellable child owner as
/// the compositor. Server-side raw-mux paths use this instead of `Command::output`
/// so a cancelled job does not leave a child behind.
pub fn command_output_with_control(
    command: &mut Command,
    control: &ProcessControl,
    context: &'static str,
) -> Result<Output> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    read_child_output(ManagedChild::spawn(command, control.clone(), context)?)
}

fn fps_str(fps: f64) -> String {
    format!("{}", fps)
}

fn rgba_frame_bytes(width: u32, height: u32, context: &str) -> Result<usize> {
    if width == 0 || height == 0 {
        return Err(RecordError::new(
            error_codes::INVALID_ARGS,
            context,
            "RGBA frame dimensions must be non-zero",
        ));
    }
    let width = usize::try_from(width).map_err(|_| {
        RecordError::new(
            error_codes::INVALID_ARGS,
            context,
            "RGBA frame width does not fit this platform",
        )
    })?;
    let height = usize::try_from(height).map_err(|_| {
        RecordError::new(
            error_codes::INVALID_ARGS,
            context,
            "RGBA frame height does not fit this platform",
        )
    })?;
    width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| {
            RecordError::new(
                error_codes::INVALID_ARGS,
                context,
                "RGBA frame byte size overflows this platform",
            )
        })
}

/// Probed source stream facts.
pub struct Probe {
    pub w: u32,
    pub h: u32,
    pub fps: f64,
    /// What the stream names about its colours.
    pub color: ColorFacts,
}

/// FFmpeg filter that reads this source into RGBA with its matrix and range
/// stated. A capture file that names no matrix is read as the capture wrote it.
pub fn rgba_conversion(probe: &Probe) -> String {
    let unnamed = probe.color.capture_matrix();
    match probe.color.rgb_input_options(unnamed).as_str() {
        "" => "format=rgba".to_string(),
        options => format!("scale={options},format=rgba"),
    }
}

/// Probe a media file's first video stream for width/height/fps.
pub fn probe(path: &str) -> Result<Probe> {
    probe_with_control(path, &default_control())
}

pub fn probe_with_control(path: &str, control: &ProcessControl) -> Result<Probe> {
    let mut command = Command::new(ffprobe_bin());
    command
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .arg(format!("stream=r_frame_rate,{PROBE_FIELDS}"))
        .args(["-of", "json"]);
    push_ffprobe_literal_input(&mut command, std::path::Path::new(path));
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = read_child_output(ManagedChild::spawn(
        &mut command,
        control.clone(),
        "ffprobe spawn",
    )?)?;
    if !out.status.success() {
        return Err(ff_err(
            "ffprobe failed",
            String::from_utf8_lossy(&out.stderr),
        ));
    }
    let stream = serde_json::from_slice::<serde_json::Value>(&out.stdout)
        .map(|probe| probe["streams"][0].clone())
        .unwrap_or_default();
    let side = |key: &str| {
        stream[key]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0)
    };
    let (w, h) = (side("width"), side("height"));
    let fps = stream["r_frame_rate"]
        .as_str()
        .map(|r| {
            let mut it = r.trim().split('/');
            let n: f64 = it.next().unwrap_or("30").parse().unwrap_or(30.0);
            let d: f64 = it.next().unwrap_or("1").parse().unwrap_or(1.0);
            if d != 0.0 {
                n / d
            } else {
                30.0
            }
        })
        .unwrap_or(30.0);
    if w == 0 || h == 0 {
        return Err(ff_err(
            "bad probe dims",
            format!("ffprobe returned {w}x{h}"),
        ));
    }
    Ok(Probe {
        w,
        h,
        fps,
        color: ColorFacts::from_stream(&stream),
    })
}

/// Grab a single RGBA frame near `t_ms` (for fast PNG previews / golden checks).
pub fn grab_frame(src: &str, t_ms: u64) -> Result<(u32, u32, Vec<u8>)> {
    grab_frame_with_control(src, t_ms, &default_control())
}

pub fn grab_frame_with_control(
    src: &str,
    t_ms: u64,
    control: &ProcessControl,
) -> Result<(u32, u32, Vec<u8>)> {
    let p = probe_with_control(src, control)?;
    let t = format!("{:.3}", t_ms as f64 / 1000.0);
    let mut command = Command::new(ffmpeg_bin());
    command.args(["-v", "error", "-ss", &t]);
    push_literal_input(&mut command, Path::new(src), control)?;
    command
        .args(["-vf", &rgba_conversion(&p), "-frames:v", "1"])
        .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stderr(Stdio::piped())
        .stdout(Stdio::piped());
    let want = rgba_frame_bytes(p.w, p.h, "grab frame")?;
    let mut child = ManagedChild::spawn(&mut command, control.clone(), "ffmpeg grab spawn")?;
    let mut stdout = child.take_stdout()?;
    let stderr_reader = process::read_stderr_tail(child.take_stderr()?);
    let frame = camera::read_raw_frame(&mut stdout, want)?;
    // `-frames:v 1` bounds the producer, so no diagnostic-sized stdout cap is
    // needed for this binary frame.
    drop(stdout);
    let status = child.wait()?;
    let stderr = process::finish_reader(stderr_reader, &mut child, "read grab stderr")?;
    if !status.success() {
        return Err(ff_err(
            "ffmpeg grab failed",
            String::from_utf8_lossy(&stderr),
        ));
    }
    let frame = frame.ok_or_else(|| ff_err("grab size mismatch", "frame is missing"))?;
    Ok((p.w, p.h, frame))
}
