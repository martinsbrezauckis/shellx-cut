//! Final camera-only source publication after the camera sidecar has sealed.
//! The screen prefix is already producer-bound to the pause manifest. Publish
//! exactly one final source only after the joined camera passes its SHA proof.

use cut_media::video_color::{NAME_SDR_BT709, SDR_BT709_ARGS};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use record_capture::CaptureOutput;
use record_core::{error_codes, CameraArtifact, RecordError};
use record_recovery::{PrivateStaging, RecordedCameraPresentation};

const PREFIX: &str = "screen-prefix.mp4";
const FINAL: &str = "source.mp4";
/// Journal edges are whole milliseconds while the shared clock keeps exact
/// instants, so a take that ends at its cut can read slightly before it.
const CUT_ROUNDING_MS: u64 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TailPlan {
    cut_ms: u64,
    take_ms: u64,
    camera_seek_ms: u64,
    tail_ms: u64,
    mode: RecordedCameraPresentation,
}

fn plan(
    cut_ms: u64,
    take_ms: u64,
    camera: &CameraArtifact,
    mode: RecordedCameraPresentation,
) -> Result<TailPlan, RecordError> {
    // A tail of zero is real: Stop can win while the camera-only "pause ended"
    // write is still on its way to the drive. The journal then ends the screen
    // and nothing was recorded after it.
    if cut_ms == 0 || cut_ms > take_ms.saturating_add(CUT_ROUNDING_MS) {
        return Err(failure("the camera-only cut has no recorded tail"));
    }
    if camera.clock.first_frame_offset_ms > cut_ms {
        return Err(failure("the camera starts after the camera-only cut"));
    }
    if camera.clock.end_frame_offset_ms.saturating_add(50) < take_ms {
        return Err(failure(
            "the camera ended before the camera-only take ended",
        ));
    }
    Ok(TailPlan {
        cut_ms,
        take_ms,
        camera_seek_ms: cut_ms - camera.clock.first_frame_offset_ms,
        tail_ms: take_ms.saturating_sub(cut_ms),
        mode,
    })
}

pub(super) fn finish(capture_dir: &Path, out: &mut CaptureOutput) -> Result<(), RecordError> {
    if Path::new(&out.source_video)
        .file_name()
        .and_then(|name| name.to_str())
        != Some(PREFIX)
    {
        return Ok(());
    }
    let prefix = capture_dir.join(PREFIX);
    let final_path = capture_dir.join(FINAL);
    let manifest = record_recovery::read_manifest(capture_dir).map_err(|error| {
        failure(format!(
            "the camera-only pause facts could not be read: {error}"
        ))
    })?;
    let cut = manifest
        .settings_cuts()
        .iter()
        .find(|cut| cut.screen_end.is_some())
        .ok_or_else(|| failure("the screen-end cut is absent from the paused recording"))?;
    let mode = cut
        .camera_presentation
        .ok_or_else(|| failure("the camera-only cut has no recorded camera presentation"))?;
    let camera = out
        .camera_artifact
        .clone()
        .ok_or_else(|| failure("the camera-only take has no finalized camera artifact"))?;
    let camera = super::capture_artifacts::resolve_camera_artifact(capture_dir, camera).map_err(
        |error| {
            failure(format!(
                "the camera-only artifact failed verification: {error}"
            ))
        },
    )?;
    let tail = plan(
        cut.recorded_ms,
        out.events.duration_ms,
        &camera.artifact,
        mode,
    )?;
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    let expected_ms = if tail.mode == RecordedCameraPresentation::Baked {
        tail.take_ms
    } else {
        tail.cut_ms
    };
    if std::fs::symlink_metadata(&final_path).is_ok() {
        if !record_recovery::source_origin_matches(capture_dir, &manifest, &final_path).map_err(
            |error| {
                failure(format!(
                    "the final source origin could not be checked: {error}"
                ))
            },
        )? {
            return Err(failure(
                "an existing final source does not match this camera-only take",
            ));
        }
        let media = record_recovery::verify_media(
            &ffmpeg.to_string_lossy(),
            &ffprobe.to_string_lossy(),
            &final_path,
        )
        .map_err(|error| {
            failure(format!(
                "the existing final source could not be verified: {error}"
            ))
        })?;
        // The intermediate screen prefix is removed after publication. The
        // first verified checkpoint preserves its original canvas size.
        let (width, height) = manifest
            .checkpoints
            .first()
            .and_then(|checkpoint| checkpoint.media.as_ref())
            .and_then(|media| media.width.zip(media.height))
            .filter(|(width, height)| *width > 0 && *height > 0)
            .ok_or_else(|| failure("the screen checkpoint has no verified picture size"))?;
        validate_final(&media, width, height, expected_ms)?;
        out.source_video = final_path.to_string_lossy().into_owned();
        out.verified_media = Some(media);
        if mode == RecordedCameraPresentation::Baked {
            out.capture_quality = None;
        }
        remove_prefix_if_present(&prefix)?;
        return Ok(());
    }
    if !record_recovery::source_origin_matches(capture_dir, &manifest, &prefix).map_err(
        |error| {
            failure(format!(
                "the screen prefix origin could not be checked: {error}"
            ))
        },
    )? {
        return Err(failure("the screen prefix does not match the pause facts"));
    }
    let prefix_media = record_recovery::verify_media(
        &ffmpeg.to_string_lossy(),
        &ffprobe.to_string_lossy(),
        &prefix,
    )
    .map_err(|error| failure(format!("the screen prefix could not be verified: {error}")))?;
    let (width, height) = prefix_media
        .width
        .zip(prefix_media.height)
        .filter(|(width, height)| *width > 0 && *height > 0)
        .ok_or_else(|| failure("the screen prefix has no verified picture size"))?;
    if prefix_media.duration_ms.abs_diff(tail.cut_ms) > 100 {
        return Err(failure(
            "the screen prefix does not end at the camera-only cut",
        ));
    }
    let stage = PrivateStaging::create(capture_dir, "camera-only-source", FINAL)
        .map_err(|error| failure(format!("the final source could not be staged: {error}")))?;
    match tail.mode {
        RecordedCameraPresentation::Baked if tail.tail_ms > 0 => {
            render_baked(
                &ffmpeg,
                &prefix,
                &camera.video_path,
                stage.path(),
                tail,
                width,
                height,
                out.settings.fps,
            )?;
        }
        // Separate camera, or nothing recorded after the cut: the screen
        // picture up to the cut is the whole source.
        _ => {
            std::fs::copy(&prefix, stage.path()).map_err(|error| {
                failure(format!("the screen prefix could not be staged: {error}"))
            })?;
        }
    }
    let media = record_recovery::verify_media(
        &ffmpeg.to_string_lossy(),
        &ffprobe.to_string_lossy(),
        stage.path(),
    )
    .map_err(|error| {
        failure(format!(
            "the final camera-only video could not be verified: {error}"
        ))
    })?;
    validate_final(&media, width, height, expected_ms)?;
    record_recovery::publish_verified_source(stage.path(), &final_path, &manifest).map_err(
        |error| {
            failure(format!(
                "the final camera-only source could not be published: {error}"
            ))
        },
    )?;
    out.source_video = final_path.to_string_lossy().into_owned();
    out.verified_media = Some(media);
    if mode == RecordedCameraPresentation::Baked {
        out.capture_quality = None;
    }
    // Checkpoint fragments and the published final source remain sufficient for
    // recovery. The intermediate root file is no longer a stream output.
    remove_prefix_if_present(&prefix)?;
    Ok(())
}

fn remove_prefix_if_present(prefix: &Path) -> Result<(), RecordError> {
    match std::fs::remove_file(prefix) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(failure(format!(
            "the intermediate screen prefix could not be removed: {error}"
        ))),
    }
}

fn validate_final(
    media: &record_recovery::MediaFacts,
    width: u32,
    height: u32,
    expected_ms: u64,
) -> Result<(), RecordError> {
    if media.width != Some(width)
        || media.height != Some(height)
        || media.duration_ms.abs_diff(expected_ms) > 100
    {
        return Err(failure(
            "the final camera-only video has the wrong size or length",
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_baked(
    ffmpeg: &std::ffi::OsStr,
    prefix: &Path,
    camera: &Path,
    output: &Path,
    tail: TailPlan,
    width: u32,
    height: u32,
    fps: f32,
) -> Result<(), RecordError> {
    let fps = fps.round() as u32;
    if !(1..=240).contains(&fps) {
        return Err(failure("the camera-only frame rate is invalid"));
    }
    let prefix_secs = format!("{:.6}", tail.cut_ms as f64 / 1000.0);
    let seek_secs = format!("{:.6}", tail.camera_seek_ms as f64 / 1000.0);
    let tail_secs = format!("{:.6}", tail.tail_ms as f64 / 1000.0);
    // The screen prefix is BT.709 limited range. The camera is converted to the
    // same from what it names (FFmpeg's default when it names nothing).
    let filter = format!(
        "[0:v]trim=duration={prefix_secs},setpts=PTS-STARTPTS,fps={fps},format=yuv420p,{NAME_SDR_BT709}[p];[1:v]trim=start={seek_secs}:duration={tail_secs},setpts=PTS-STARTPTS,scale={width}:{height}:force_original_aspect_ratio=decrease:out_color_matrix=bt709:out_range=tv:flags=bicubic+accurate_rnd+full_chroma_int,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2:black,fps={fps},format=yuv420p,{NAME_SDR_BT709}[c];[p][c]concat=n=2:v=1:a=0[v]"
    );
    let mut command = Command::new(ffmpeg);
    command.args(["-v", "error", "-nostdin", "-n"]);
    cut_media::ffmpeg::push_ffmpeg_literal_input(&mut command, prefix)
        .map_err(|error| failure(format!("the screen prefix path is unsafe: {error}")))?;
    cut_media::ffmpeg::push_ffmpeg_literal_input(&mut command, camera)
        .map_err(|error| failure(format!("the camera path is unsafe: {error}")))?;
    command.args([
        "-filter_complex",
        &filter,
        "-map",
        "[v]",
        "-an",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
    ]);
    command.args(SDR_BT709_ARGS);
    command.arg(output);
    let budget = Duration::from_secs((tail.take_ms / 500).saturating_add(60).clamp(60, 900));
    let control = cut_media::ffmpeg::OwnedProcessControl::bounded(budget, || false);
    let result =
        cut_media::ffmpeg::run_owned_command(&mut command, &control, "render camera-only tail")
            .map_err(|error| {
                failure(format!(
                    "the camera-only picture could not be rendered: {error}"
                ))
            })?;
    if !result.status.success() {
        return Err(failure("the camera-only picture renderer failed"));
    }
    Ok(())
}

/// Recovery uses the same aspect-preserving canvas renderer only when the
/// producer's camera timing pin and recovered media independently agree.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_recovered_baked(
    prefix: &Path,
    camera: &Path,
    output: &Path,
    cut_ms: u64,
    camera_first_ms: u64,
    camera_end_ms: u64,
    width: u32,
    height: u32,
    fps: f32,
) -> Result<(), RecordError> {
    if cut_ms == 0 || camera_first_ms > cut_ms || camera_end_ms <= cut_ms {
        return Err(failure(
            "the recovered camera run does not cover the screen cut",
        ));
    }
    render_baked(
        &cut_media::toolpath::ffmpeg(),
        prefix,
        camera,
        output,
        TailPlan {
            cut_ms,
            take_ms: camera_end_ms,
            camera_seek_ms: cut_ms - camera_first_ms,
            tail_ms: camera_end_ms - cut_ms,
            mode: RecordedCameraPresentation::Baked,
        },
        width,
        height,
        fps,
    )
}

fn failure(cause: impl Into<String>) -> RecordError {
    RecordError::new(
        error_codes::CAPTURE,
        "The camera-only recording could not be saved yet.",
        cause.into(),
    )
    .with_action("Keep the recording folder and retry recovery after checking the camera source.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use record_core::{CameraClockRange, CameraMediaFacts, CameraTerminalState};

    fn camera() -> CameraArtifact {
        CameraArtifact::new(
            "capture_1",
            "camera_1",
            "camera.mp4",
            CameraClockRange {
                first_frame_offset_ms: 0,
                end_frame_offset_ms: 3000,
            },
            CameraMediaFacts {
                width: 640,
                height: 480,
                fps_num: 30,
                fps_den: 1,
                frame_count: 90,
                duration_ms: 3000,
                sha256: "a".repeat(64),
            },
            CameraTerminalState::Complete,
        )
        .unwrap()
    }

    #[test]
    fn camera_only_tail_starts_at_the_confirmed_cut() {
        let plan = plan(1000, 3000, &camera(), RecordedCameraPresentation::Baked).unwrap();
        assert_eq!(plan.camera_seek_ms, 1000);
        assert_eq!(plan.tail_ms, 2000);
    }

    #[test]
    fn a_camera_only_cut_with_no_time_after_it_is_not_refused() {
        // Stop won while the camera-only "pause ended" write was stalled: the
        // journal ends the screen, and the take ends at that same instant.
        for take_ms in [1000, 999] {
            let plan = plan(1000, take_ms, &camera(), RecordedCameraPresentation::Baked)
                .expect("the screen picture up to the cut is the whole take");
            assert_eq!(plan.tail_ms, 0);
        }
        assert!(plan(1000, 500, &camera(), RecordedCameraPresentation::Baked).is_err());
    }

    #[test]
    fn camera_only_tail_refuses_a_short_camera() {
        let mut camera = camera();
        camera.clock.end_frame_offset_ms = 1500;
        assert!(plan(1000, 3000, &camera, RecordedCameraPresentation::Baked).is_err());
    }
}
