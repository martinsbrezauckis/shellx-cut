//! Independent presentation check for a producer-bound interrupted camera run.
//! The pin records expected first MP4 presentation after the native rebase;
//! only a decoded first frame can confirm it after any edit list.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use cut_core::{error_codes, CutError};
use record_recovery::{camera_timing::CameraTimingPin, CaptureManifest};

use super::recover_camera::CameraRecoveryReport;
use super::recovery::private_output::{publish, RunDir};

const BAKED_RECOVERED: &str = "recovered-camera-baked.mp4";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MediaStart {
    pub(super) pts_ns: u64,
    pub(super) tick_ns: u64,
}

pub(super) fn first_presented(path: &Path) -> Option<MediaStart> {
    super::align_ffmpeg_env();
    let mut command = Command::new(cut_media::toolpath::ffprobe());
    command.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-read_intervals",
        "%+#1",
        "-show_entries",
        "stream=time_base:frame=best_effort_timestamp",
        "-of",
        "compact=p=1:nk=0",
    ]);
    cut_media::ffmpeg::push_ffprobe_literal_input(&mut command, path);
    let control =
        record_render::ffmpeg::ProcessControl::bounded(Duration::from_secs(120), || false);
    let output = record_render::ffmpeg::command_output_with_control(
        &mut command,
        &control,
        "check first recovered camera picture",
    )
    .ok()?;
    if !output.status.success() || !output.stderr.is_empty() || output.stdout.len() > 1024 {
        return None;
    }
    parse(&output.stdout)
}

/// A single run can be baked only when the producer's first accepted frame
/// pin, the decoded MP4 origin, and the recovered screen cut all agree. More
/// than one run needs every run's mapping and remains separately retained.
pub(super) fn try_bake(
    capture_dir: &Path,
    manifest: &CaptureManifest,
    screen_prefix: &Path,
    cut_ms: u64,
    report: &CameraRecoveryReport,
) -> Result<Option<(std::path::PathBuf, u64)>, CutError> {
    let [(name, recovered)] = report.recovered_takes.as_slice() else {
        return Ok(None);
    };
    let (parent, leaf) = if let Some(leaf) = name.strip_prefix(".camera-staging/") {
        (".camera-staging", leaf)
    } else {
        ("camera", name.as_str())
    };
    if !record_recovery::camera_run_index(leaf).is_some_and(|(_, index)| index == 0) {
        return Ok(None);
    }
    let original = capture_dir.join(parent).join(leaf);
    let Some(pin) =
        CameraTimingPin::read_trusted(capture_dir, &manifest.start.capture_id, leaf, &original)
            .ok()
            .flatten()
    else {
        return Ok(None);
    };
    let Some(first) = first_presented(recovered) else {
        return Ok(None);
    };
    if first.pts_ns.abs_diff(pin.first_media_pts_ns) > first.tick_ns / 2 + 1 {
        return Ok(None);
    }
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    let Ok(camera) = record_recovery::verify_media(
        &ffmpeg.to_string_lossy(),
        &ffprobe.to_string_lossy(),
        recovered,
    ) else {
        return Ok(None);
    };
    let Ok(screen) = record_recovery::verify_media(
        &ffmpeg.to_string_lossy(),
        &ffprobe.to_string_lossy(),
        screen_prefix,
    ) else {
        return Ok(None);
    };
    let Some((width, height)) = screen
        .width
        .zip(screen.height)
        .filter(|(width, height)| *width > 0 && *height > 0)
    else {
        return Ok(None);
    };
    if screen.duration_ms.abs_diff(cut_ms) > 100 {
        return Ok(None);
    }
    let Some(cut_ns) = cut_ms.checked_mul(1_000_000) else {
        return Ok(None);
    };
    let Some(end_ns) = camera
        .duration_ms
        .checked_mul(1_000_000)
        .and_then(|duration| pin.first_compact_ns.checked_add(duration))
    else {
        return Ok(None);
    };
    if pin.first_compact_ns > cut_ns.saturating_add(500_000) || end_ns <= cut_ns {
        return Ok(None);
    }
    let first_ms = (pin.first_compact_ns.saturating_add(500_000)) / 1_000_000;
    let end_ms = (end_ns.saturating_add(500_000)) / 1_000_000;
    let Some(rate) = manifest
        .checkpoints
        .first()
        .and_then(|checkpoint| checkpoint.media.as_ref())
        .and_then(|media| media.avg_frame_rate.or(media.r_frame_rate))
    else {
        return Ok(None);
    };
    let fps = rate.num as f32 / rate.den as f32;
    if !(1.0..=240.0).contains(&fps) {
        return Ok(None);
    }
    let run = RunDir::create(capture_dir)
        .map_err(|_| refusal("The recording folder could not be accessed."))?;
    let staged = run.file(BAKED_RECOVERED);
    super::camera_only_tail::render_recovered_baked(
        screen_prefix,
        recovered,
        &staged,
        cut_ms,
        first_ms,
        end_ms,
        width,
        height,
        fps,
    )
    .map_err(|_| refusal("The video tool could not finish the recovered camera picture."))?;
    let rendered = record_recovery::verify_media(
        &ffmpeg.to_string_lossy(),
        &ffprobe.to_string_lossy(),
        &staged,
    )
    .map_err(|_| refusal("The recovered camera picture could not be verified."))?;
    if rendered.width != Some(width)
        || rendered.height != Some(height)
        || rendered.duration_ms.abs_diff(end_ms) > 100
    {
        return Err(refusal(
            "The recovered baked camera picture has the wrong size or length.",
        ));
    }
    let dest = capture_dir.join(BAKED_RECOVERED);
    publish(&staged, &dest)
        .map_err(|_| refusal("The recovered camera picture could not be saved."))?;
    Ok(Some((dest, rendered.duration_ms)))
}

fn refusal(cause: &str) -> CutError {
    CutError::new(
        error_codes::IO,
        "The recovered camera picture could not be completed.",
        cause,
    )
    .with_suggested_action(
        "Keep the recording folder and retry recovery after checking video tools and free space.",
    )
}

fn parse(bytes: &[u8]) -> Option<MediaStart> {
    let rows = std::str::from_utf8(bytes).ok()?;
    let mut frame = None;
    let mut scale = None;
    for row in rows.lines() {
        let row = row.strip_suffix('\r').unwrap_or(row);
        if row.len() > 96 {
            return None;
        }
        if let Some(value) = row.strip_prefix("frame|best_effort_timestamp=") {
            let value = value.strip_suffix('|').unwrap_or(value);
            let ticks = value.parse::<u64>().ok()?;
            if frame.replace(ticks).is_some() {
                return None;
            }
        } else {
            let value = row.strip_prefix("stream|time_base=")?;
            let (num, den) = value.split_once('/')?;
            let num = num.parse::<u64>().ok()?;
            let den = den.parse::<u64>().ok()?;
            if num == 0 || den == 0 || num > den || scale.replace((num, den)).is_some() {
                return None;
            }
        }
    }
    let (ticks, (num, den)) = (frame?, scale?);
    let period = u128::from(num).checked_mul(1_000_000_000)?;
    let pts = u128::from(ticks).checked_mul(period)?;
    Some(MediaStart {
        pts_ns: u64::try_from((pts + u128::from(den) / 2) / u128::from(den)).ok()?,
        tick_ns: u64::try_from(period.div_ceil(u128::from(den))).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_frame_uses_the_container_time_base() {
        let value =
            parse(b"frame|best_effort_timestamp=30\r\nstream|time_base=1/1000\r\n").unwrap();
        assert_eq!(value.pts_ns, 30_000_000);
        assert_eq!(value.tick_ns, 1_000_000);
    }

    #[test]
    fn unknown_duplicate_or_negative_frame_times_are_not_evidence() {
        for rows in [
            b"frame|best_effort_timestamp=N/A\nstream|time_base=1/1000\n".as_slice(),
            b"frame|best_effort_timestamp=-1\nstream|time_base=1/1000\n",
            b"frame|best_effort_timestamp=0\nframe|best_effort_timestamp=1\nstream|time_base=1/1000\n",
            b"frame|best_effort_timestamp=0\nstream|time_base=0/1000\n",
        ] {
            assert!(parse(rows).is_none());
        }
    }
}
