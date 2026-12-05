//! Standalone raw-capture muxing, including the recorded system-audio offset.

use super::align_ffmpeg_env;
use cut_core::{error_codes, CutError};
use std::path::Path;

/// Seconds of the copied video, formatted for an FFmpeg filter argument.
/// Audio is padded and cut to this length instead of relying on `-shortest`:
/// with an endless pad FFmpeg could keep encoding silence forever when the
/// video stream had already ended.
pub(super) fn video_duration_arg(source: &Path) -> Result<String, CutError> {
    let video_duration_ms = cut_media::probe(source)?
        .duration_ms
        .filter(|duration_ms| *duration_ms > 0)
        .ok_or_else(|| {
            CutError::new(
                error_codes::FFMPEG,
                "raw source video has no measurable duration",
                "the recorded video has no readable positive duration",
            )
            .with_suggested_action("Keep the original recording and check that its video file can be played before retrying.")
        })?;
    Ok(format!(
        "{}.{:03}",
        video_duration_ms / 1_000,
        video_duration_ms % 1_000
    ))
}

pub(crate) fn mux_raw_sources(
    source: &Path,
    mic: Option<&Path>,
    system: Option<&Path>,
    system_offset_ms: Option<u64>,
    out: &Path,
) -> Result<(), CutError> {
    align_ffmpeg_env();
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let mut cmd = std::process::Command::new(&ffmpeg);
    cmd.arg("-y");
    cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, source)?;
    match (mic, system) {
        (None, None) => {
            cmd.args(["-map", "0:v:0", "-c", "copy"]);
        }
        (Some(audio), None) => {
            let video_duration = video_duration_arg(source)?;
            cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, audio)?;
            cmd.args([
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                // Keep copied video through its final packet when audio ends
                // first, and stop the audio where the video stops.
                "-af",
                &format!("apad=whole_dur={video_duration},atrim=duration={video_duration}"),
            ]);
        }
        (None, Some(system)) => {
            let video_duration = video_duration_arg(source)?;
            let offset = system_offset_ms.unwrap_or(0);
            if offset != 0 {
                cmd.arg("-itsoffset")
                    .arg(format!("{:.3}", offset as f64 / 1_000.0));
            }
            cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, system)?;
            cmd.args([
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-af",
                &format!("apad=whole_dur={video_duration},atrim=duration={video_duration}"),
            ]);
        }
        (Some(mic), Some(system)) => {
            let video_duration = video_duration_arg(source)?;
            cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, mic)?;
            cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, system)?;
            // Pad each source to the video length before mixing instead of
            // padding the mixed result: FFmpeg can end a mix early when the
            // padding comes after the mixer, which cut the audio track short
            // of the video on a busy machine.
            let filter = format!(
                "[1:a]aresample=48000,apad=whole_dur={video_duration}[m];\
                 [2:a]aresample=48000,adelay={}:all=1,apad=whole_dur={video_duration}[s];\
                 [m][s]amix=inputs=2:duration=longest:normalize=0,\
                 atrim=duration={video_duration}[a]",
                system_offset_ms.unwrap_or(0)
            );
            cmd.args([
                "-filter_complex",
                &filter,
                "-map",
                "0:v:0",
                "-map",
                "[a]",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-ar",
                "48000",
            ]);
        }
    }
    cut_media::stage_and_publish(out, false, |staged_out| {
        cmd.arg(staged_out);
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        let control = record_render::ffmpeg::ProcessControl::bounded(
            std::time::Duration::from_secs(30 * 60),
            || false,
        );
        let output = record_render::ffmpeg::command_output_with_control(
            &mut cmd,
            &control,
            "raw mux ffmpeg spawn",
        )
        .map_err(super::record_err)?;
        if !output.status.success() {
            return Err(CutError::new(
                error_codes::FFMPEG,
                "The recording could not be combined with its sound.",
                "the raw recording's sound sources could not be combined",
            )
            .with_suggested_action("call screen_record.pending for the original take; recover it or retry screen_record.polish after checking its audio files"));
        }
        Ok(())
    })?;
    Ok(())
}

pub(super) fn recovery_mux_error(capture_id: &str, error: CutError) -> CutError {
    if error.code != error_codes::IO {
        return error;
    }
    if let Some(io) = error.io_diagnostic {
        tracing::warn!(capture_id, kind = ?io.kind, native_code = ?io.native_code, "Could not save recovered recording");
    } else {
        tracing::warn!(
            capture_id,
            kind = error_codes::IO,
            "Could not save recovered recording"
        );
    }
    CutError::new(
        error_codes::IO,
        "The recovered recording could not be saved.",
        "Cut could not write the recovered recording.",
    )
    .with_suggested_action(
        "Keep the original recording files. Check that the project folder and Cut data folder are writable, then try Recover again.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_mux_io_refusal_uses_fixed_copy() {
        let io = std::io::Error::from_raw_os_error(if cfg!(windows) { 5 } else { 13 });
        let error = CutError::from(io);
        let wire = serde_json::to_value(recovery_mux_error("cap_1_2_3", error)).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "code": "io",
                "message": "The recovered recording could not be saved.",
                "cause": "Cut could not write the recovered recording.",
                "suggested_action": "Keep the original recording files. Check that the project folder and Cut data folder are writable, then try Recover again."
            })
        );
    }

    #[test]
    fn recovery_mux_keeps_cut_authored_refusals() {
        let error = CutError::new(
            error_codes::FFMPEG,
            "The recording could not be combined with its sound.",
            "the raw recording's sound sources could not be combined",
        );
        assert_eq!(recovery_mux_error("cap_1_2_3", error.clone()), error);
    }
}
