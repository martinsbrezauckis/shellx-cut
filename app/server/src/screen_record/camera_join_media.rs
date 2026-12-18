//! Private literal copies and bounded probes for the camera copy joiner.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use cut_core::CutError;
use record_recovery::{MAX_CAMERA_RUN_BYTES, MAX_CAMERA_TOTAL_BYTES};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::camera_join::{refused, MAX_CAMERA_TAKE_MS};

pub(super) struct Probe {
    pub(super) signature: Value,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) frames: u64,
    pub(super) duration_ms: u64,
    pub(super) outpoint_us: u64,
    pub(super) timebase: (u64, u64),
    pub(super) nominal_fps: (u32, u32),
}

/// Check every input's size and capture binding before hashing or launching a tool.
pub(super) fn admit_sources(
    capture_dir: &Path,
    runs: &[record_core::CameraArtifact],
) -> Result<Vec<PathBuf>, CutError> {
    let capture_id = capture_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| refused("The recording folder has no valid name."))?;
    let mut total = 0u64;
    let mut paths = Vec::with_capacity(runs.len());
    for run in runs {
        if run.capture_id != capture_id {
            return Err(refused(
                "A camera run belongs to a different recording folder.",
            ));
        }
        let path = super::plain_existing_file_under_dir(
            capture_dir,
            &capture_dir.join(&run.video),
            "camera run",
            "Keep the recording folder and recover the available camera recording.",
        )?;
        let file = cut_core::store::open_plain_file(&path)
            .map_err(|_| refused("The camera run is not an ordinary file."))?;
        let size = file
            .metadata()
            .map_err(|_| refused("The camera run size could not be read."))?
            .len();
        if size == 0 || size > MAX_CAMERA_RUN_BYTES {
            return Err(refused(
                "A camera run is empty or exceeds the 16 GiB size limit.",
            ));
        }
        total = total
            .checked_add(size)
            .filter(|sum| *sum <= MAX_CAMERA_TOTAL_BYTES)
            .ok_or_else(|| refused("The camera runs exceed the 64 GiB total size limit."))?;
        paths.push(path);
    }
    Ok(paths)
}

/// The concat list contains only fresh names we chose, never source names.
/// Hash the actual staged bytes, not a path that can change after validation.
pub(super) fn stage(source: &Path, dest: &Path, total: &mut u64) -> Result<String, CutError> {
    let mut input = cut_core::store::open_plain_file(source)
        .map_err(|_| refused("The camera run is not an ordinary file."))?;
    let size = input
        .metadata()
        .map_err(|_| refused("The camera run size could not be read."))?
        .len();
    if size == 0 || size > MAX_CAMERA_RUN_BYTES {
        return Err(refused(
            "A camera run is empty or exceeds the 16 GiB size limit.",
        ));
    }
    *total = total
        .checked_add(size)
        .filter(|sum| *sum <= MAX_CAMERA_TOTAL_BYTES)
        .ok_or_else(|| refused("The camera runs exceed the 64 GiB total size limit."))?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .map_err(|_| refused("The camera run could not be staged."))?;
    let mut reader = (&mut input).take(size + 1);
    let mut hasher = Sha256::new();
    let mut copied = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = reader
            .read(&mut buffer)
            .map_err(|_| refused("The camera run could not be read."))?;
        if count == 0 {
            break;
        }
        copied += count as u64;
        output
            .write_all(&buffer[..count])
            .map_err(|_| refused("The camera run could not be staged."))?;
        hasher.update(&buffer[..count]);
    }
    if copied != size
        || input
            .metadata()
            .map_err(|_| refused("The camera run size could not be read."))?
            .len()
            != size
    {
        return Err(refused(
            "A camera run changed while it was being read. Its original file was kept.",
        ));
    }
    output
        .sync_all()
        .map_err(|_| refused("The staged camera run could not be saved."))?;
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn hash(path: &Path) -> Result<String, CutError> {
    let mut file =
        File::open(path).map_err(|_| refused("The camera recording could not be read."))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|_| refused("The camera recording could not be read."))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn execute(cmd: &mut Command, context: &'static str) -> Result<Vec<u8>, CutError> {
    let control =
        record_render::ffmpeg::ProcessControl::bounded(Duration::from_secs(120), || false);
    let output = record_render::ffmpeg::command_output_with_control(cmd, &control, context)
        .map_err(|_| refused("The video tool could not finish the camera recording."))?;
    if !output.status.success() {
        return Err(refused("The video tool refused a camera run."));
    }
    if output.stdout.len() > 1024 * 1024 {
        return Err(refused("The camera information exceeds the allowed size."));
    }
    Ok(output.stdout)
}

pub(super) fn probe(path: &Path) -> Result<Probe, CutError> {
    let mut cmd = Command::new(cut_media::toolpath::ffprobe());
    cmd.args(["-v", "error", "-count_frames", "-show_streams", "-show_data_hash", "sha256",
        "-show_entries", "stream=codec_type,codec_name,codec_tag_string,profile,level,width,height,pix_fmt,sample_aspect_ratio,field_order,color_range,color_space,color_transfer,color_primaries,chroma_location,time_base,r_frame_rate,extradata_size,extradata_hash,start_time,duration,nb_read_frames:stream_side_data", "-of", "json"]);
    cut_media::ffmpeg::push_ffprobe_literal_input(&mut cmd, path);
    let value: Value = serde_json::from_slice(&execute(&mut cmd, "probe camera run")?)
        .map_err(|_| refused("The camera information could not be read."))?;
    let streams = value["streams"]
        .as_array()
        .filter(|streams| streams.len() == 1)
        .ok_or_else(|| {
            refused("Each camera run must contain exactly one video stream and no sound.")
        })?;
    let stream = &streams[0];
    let width = positive(stream, "width", 16_384)? as u32;
    let height = positive(stream, "height", 16_384)? as u32;
    // Native edit lists may deliberately discard a tail packet. The artifact
    // counts presented pictures, not every encoded packet in the container.
    let frames = stream["nb_read_frames"]
        .as_str()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|count| *count > 0 && *count <= 1_000_000_000)
        .ok_or_else(|| refused("The camera run has no bounded video frame count."))?;
    let duration_us = stream["duration"]
        .as_str()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0 && *v <= MAX_CAMERA_TAKE_MS as f64 / 1000.0)
        .map(|v| (v * 1_000_000.0).round() as u64)
        .filter(|v| *v > 0)
        .ok_or_else(|| refused("The camera run has no bounded video duration."))?;
    let duration_ms = (duration_us + 500) / 1000;
    let start_us = stream["start_time"]
        .as_str()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0 && *v <= MAX_CAMERA_TAKE_MS as f64 / 1000.0)
        .map(|v| (v * 1_000_000.0).round() as u64)
        .ok_or_else(|| refused("The camera run has no bounded video clock origin."))?;
    // Concat normalizes each file's origin, but its outpoint is in the source
    // clock. Windows finalization permits a nonzero first media timestamp.
    let outpoint_us = start_us + duration_us;
    if stream["codec_type"] != "video" || stream["codec_name"] != "h264" {
        return Err(refused(
            "The camera runs must use the same H.264 video format.",
        ));
    }
    positive(stream, "extradata_size", 65_536)?;
    let parameter_hash = stream["extradata_hash"]
        .as_str()
        .and_then(|v| v.strip_prefix("SHA256:"))
        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| refused("The camera run has no verifiable encoder settings."))?;
    let timebase = stream["time_base"]
        .as_str()
        .and_then(|v| v.split_once('/'))
        .and_then(|(n, d)| Some((n.parse::<u64>().ok()?, d.parse::<u64>().ok()?)))
        .filter(|(n, d)| *n > 0 && *n <= *d && *d <= 1_000_000_000)
        .ok_or_else(|| refused("The camera run has no valid video clock."))?;
    let nominal_fps = stream["r_frame_rate"]
        .as_str()
        .and_then(|v| v.split_once('/'))
        .and_then(|(n, d)| Some((n.parse::<u32>().ok()?, d.parse::<u32>().ok()?)))
        .filter(|(n, d)| *n > 0 && *d > 0 && u64::from(*n) <= 240 * u64::from(*d))
        .ok_or_else(|| refused("The camera run has no bounded nominal frame rate."))?;
    let mut signature = json!({"parameter_hash": parameter_hash, "timebase": timebase});
    for key in [
        "codec_name",
        "codec_tag_string",
        // Native seals use avg_frame_rate, which varies with edit-list length.
        // Compare the nominal stream cadence along with the exact codec setup.
        "r_frame_rate",
        "profile",
        "level",
        "width",
        "height",
        "pix_fmt",
        "sample_aspect_ratio",
        "field_order",
        "color_range",
        "color_space",
        "color_transfer",
        "color_primaries",
        "chroma_location",
        "side_data_list",
    ] {
        signature[key] = stream[key].clone();
    }
    Ok(Probe {
        signature,
        width,
        height,
        frames,
        duration_ms,
        outpoint_us,
        timebase,
        nominal_fps,
    })
}

/// Concat places each run in the input time base, before the output MP4 clock
/// applies. On a 600 Hz clock a requested 1838 ms cut becomes 1838.333 ms.
/// If any cut falls between ticks, remux all staged runs on the same finer
/// clock. Keep source origins for the original edit-list outpoints.
pub(super) fn align_cut_clock(
    private: &super::recovery::private_output::RunDir,
    (num, den): (u64, u64),
    durations: &[u64],
) -> Result<(), CutError> {
    // All runs share a checked time base. The last duration sets no next cut.
    if durations
        .windows(2)
        .all(|pair| (pair[0] * den).is_multiple_of(1000 * num))
    {
        return Ok(());
    }
    for index in 0..durations.len() {
        let output = private.file(&format!("run-{index:06}.mp4"));
        let source = private.file("native-clock.mp4");
        std::fs::rename(&output, &source)
            .map_err(|_| refused("The camera run could not be staged for clock alignment."))?;
        let mut cmd = Command::new(cut_media::toolpath::ffmpeg());
        cmd.args(["-v", "error", "-nostdin", "-n", "-copyts"]);
        cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, &source)
            .map_err(|_| refused("The camera input could not be prepared."))?;
        cmd.args([
            "-map",
            "0:v:0",
            "-c:v",
            "copy",
            "-map_metadata",
            "-1",
            "-video_track_timescale",
            "1000000",
            "-movie_timescale",
            "1000000",
            "-avoid_negative_ts",
            "disabled",
        ])
        .arg(super::strip_verbatim_prefix(&output));
        execute(&mut cmd, "align camera run clock")?;
        std::fs::remove_file(source)
            .map_err(|_| refused("The temporary camera copy could not be removed."))?;
    }
    Ok(())
}

/// A replacement device may report a different native picture size or rate.
/// Re-encode only this changed-device family into the first run's picture size;
/// every input remains a verified immutable source outside the private run dir.
pub(super) fn normalize_shape(
    private: &super::recovery::private_output::RunDir,
    probes: &[Probe],
) -> Result<Vec<Probe>, CutError> {
    let target = &probes[0];
    if !target.width.is_multiple_of(2) || !target.height.is_multiple_of(2) {
        return Err(refused(
            "The first camera picture has unsupported odd dimensions.",
        ));
    }
    let mut normalized = Vec::with_capacity(probes.len());
    for (index, _) in probes.iter().enumerate() {
        let input = private.file(&format!("run-{index:06}.mp4"));
        let source = private.file(&format!("original-{index:06}.mp4"));
        std::fs::rename(&input, &source)
            .map_err(|_| refused("Camera normalization could not stage its verified run."))?;
        let filter = format!(
            "scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p,fps={}/{}",
            target.width, target.height, target.width, target.height,
            target.nominal_fps.0, target.nominal_fps.1
        );
        let mut cmd = Command::new(cut_media::toolpath::ffmpeg());
        cmd.args(["-v", "error", "-nostdin", "-n"]);
        cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, &source)
            .map_err(|_| refused("The camera input could not be prepared."))?;
        cmd.args([
            "-map",
            "0:v:0",
            "-vf",
            &filter,
            "-an",
            "-sn",
            "-dn",
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-crf",
            "18",
            "-bf",
            "0",
            "-threads",
            "1",
            "-map_metadata",
            "-1",
            "-video_track_timescale",
            "1000000",
        ])
        .arg(super::strip_verbatim_prefix(&input));
        execute(&mut cmd, "fit replacement camera run")?;
        let output = probe(&input)?;
        if output.width != target.width || output.height != target.height {
            return Err(refused(
                "The replacement camera did not fit the recording's picture size.",
            ));
        }
        normalized.push(output);
    }
    Ok(normalized)
}

fn positive(value: &Value, key: &str, max: u64) -> Result<u64, CutError> {
    value[key]
        .as_u64()
        .filter(|v| *v > 0 && *v <= max)
        .ok_or_else(|| refused("The camera run has an invalid video property."))
}
