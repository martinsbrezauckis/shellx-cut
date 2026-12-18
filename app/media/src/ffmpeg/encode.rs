//! Run file-backed and streamed encodes with the same exit diagnostics.

use super::{ffmpeg_bin_for_args, graph_file, normalize_ffmpeg_args, process};
use cut_core::{error_codes, CutError};
use std::path::Path;
use std::process::Command;

pub(super) fn run_normalized_ffmpeg(normalized_args: &[String]) -> Result<(), CutError> {
    let bin = ffmpeg_bin_for_args(normalized_args)?;
    let mut command = Command::new(&bin);
    let (normalized_args, _graphs) = graph_file::long_graphs_from_files(&bin, normalized_args)?;
    let normalized_args = &normalized_args; // `_graphs` lives until ffmpeg exits
    command
        .args(["-hide_banner", "-nostdin", "-y"])
        .args(normalized_args);
    let out = process::command_output_with_current_control(&mut command, "ffmpeg")?;
    check_ffmpeg_output(out)
}

/// Stream locally generated frames to the encoder. Publication requires both
/// a complete frame stream and a successful encoder exit.
pub(crate) fn run_ffmpeg_frames_atomic_output(
    args: &[String],
    out: &Path,
    frames: impl Iterator<Item = Result<Vec<u8>, CutError>>,
) -> Result<(), CutError> {
    crate::atomic_output::run_with_atomic_output(args, out, |args| {
        let args = normalize_ffmpeg_args(args)?;
        let mut command = Command::new(ffmpeg_bin_for_args(&args)?);
        command.args(["-hide_banner", "-nostdin", "-y"]).args(args);
        check_ffmpeg_output(process::command_output_with_frames(&mut command, frames)?)
    })
}

fn check_ffmpeg_output(out: std::process::Output) -> Result<(), CutError> {
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let tail: String = stderr
            .chars()
            .skip(stderr.chars().count().saturating_sub(2000))
            .collect();
        return Err(CutError::new(
            error_codes::FFMPEG,
            "ffmpeg exited with an error",
            if tail.trim().is_empty() {
                format!("ffmpeg exited with {}: video processing stopped without an error detail", out.status)
            } else {
                format!("ffmpeg exited with {}: {tail}", out.status)
            },
        )
        .with_outside_cause()
        .with_suggested_action("Check the source file and the video tool in Settings > Video tool, then retry the export or preview that stopped."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_stream_render_error_keeps_the_previous_movie() {
        let dir = crate::atomic_output::private_test_tempdir();
        let out = dir.path().join("title.mov");
        std::fs::write(&out, b"previous title").unwrap();
        let args = [
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            "64x64",
            "-r",
            "30",
            "-i",
            "pipe:0",
            "-c:v",
            "qtrle",
            out.to_str().unwrap(),
        ]
        .map(str::to_string);
        let failure = CutError::new(error_codes::INVALID_ARGS, "frame error", "second frame");
        let frames = [Ok(vec![255; 64 * 64 * 4]), Err(failure.clone())];
        let error = run_ffmpeg_frames_atomic_output(&args, &out, frames.into_iter()).unwrap_err();
        assert_eq!(error, failure);
        assert_eq!(std::fs::read(&out).unwrap(), b"previous title");
    }
}
