//! Reduce readback for large AV1 editing proxies only. The existing software
//! scaler still does the final 2:1 reduction, and the encoder stays libx264.
use crate::toolpath::SelectionReason;
use crate::{ffmpeg, toolpath};
use cut_core::{error_codes, CutError};
use serde_json::Value;
use std::cell::Cell;
use std::path::Path;

fn automatic(reason: SelectionReason, enabled: bool, no_hw: bool) -> bool {
    enabled && !no_hw && reason == SelectionReason::AutomaticHardware
}

fn video(raw: &Value) -> Option<&Value> {
    let [v] = raw.get("streams")?.as_array()?.as_slice() else {
        return None;
    };
    (v["codec_type"] == "video"
        && v["color_range"] == "tv"
        && v["color_space"] == "bt709"
        && v["color_transfer"] == "bt709"
        && v["color_primaries"] == "bt709"
        && v["sample_aspect_ratio"] == "1:1"
        && v["avg_frame_rate"] == "60/1"
        && v["r_frame_rate"] == "60/1"
        && v["field_order"] == "progressive"
        && v["start_time"] == "0.000000")
        .then_some(v)
}

fn eligible(raw: &Value) -> bool {
    let Some(v) = video(raw) else { return false };
    raw["format"]["format_name"] == "matroska,webm"
        && v["codec_name"] == "av1"
        && v["profile"] == "Main"
        && v["width"] == 7680
        && v["height"] == 4320
        && v["pix_fmt"] == "yuv420p10le"
        && v["disposition"]["attached_pic"] == 0
        && v.get("side_data_list").is_none()
        && !v["tags"]
            .as_object()
            .is_some_and(|tags| tags.keys().any(|key| key.eq_ignore_ascii_case("rotate")))
}

fn complete(raw: &Value, total_ms: u64) -> bool {
    let Some(v) = video(raw) else { return false };
    let expected = (u128::from(total_ms) * 60 + 500) / 1000;
    v["codec_name"] == "h264"
        && v["pix_fmt"] == "yuv420p"
        && expected > 0
        && v["nb_frames"].as_str().and_then(|n| n.parse::<u128>().ok()) == Some(expected)
}

const INPUT: [&str; 5] = ["-xerror", "-c:v", "av1_cuvid", "-resize", "1920x1080"];

fn accelerated_args(args: &[String]) -> Vec<String> {
    INPUT
        .map(String::from)
        .into_iter()
        .chain(args.iter().cloned())
        .collect()
}

fn retryable(error: &CutError) -> bool {
    error.code == error_codes::FFMPEG && !ffmpeg::is_owner_interruption(error)
}

fn try_hardware(
    src: &Path,
    args: &[String],
    out: &Path,
    total_ms: u64,
    progress: &dyn Fn(f32),
) -> Result<bool, CutError> {
    if !src
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("webm"))
    {
        return Ok(false);
    }
    let choice = toolpath::ffmpeg_selection();
    if !automatic(
        choice.reason,
        choice.automatic.is_on(),
        std::env::var_os("SHELLX_CUT_NO_HWENC").is_some(),
    ) {
        return Ok(false);
    }
    // Read the actual file after cache admission, never an untrusted project
    // declaration. A missing HDR conversion filter alone is not proof of SDR.
    let probe = crate::probe(src)?;
    if probe.duration_ms != Some(total_ms) || !eligible(&probe.raw) {
        return Ok(false);
    }
    // Capability depends on the selected binary, device, codec and geometry.
    // Require a real decode before starting the background encode.
    let check = [
        "-i",
        &src.to_string_lossy(),
        "-map",
        "0:v:0",
        "-frames:v",
        "1",
        "-f",
        "null",
        "-",
    ]
    .map(String::from);
    ffmpeg::run_ffmpeg(&accelerated_args(&check))?;
    ffmpeg::run_ffmpeg_with_progress_validated_atomic_output(
        &accelerated_args(args),
        out,
        total_ms,
        progress,
        |path| {
            let proxy = super::probe_proxy_output(path)?;
            if !complete(&proxy.raw, total_ms) {
                return Err(CutError::new(
                    error_codes::FFMPEG,
                    "The editing proxy is incomplete",
                    "unexpected frame count, timing or color after hardware decoding",
                )
                .with_suggested_action("Rebuild the missing proxy in Health & recovery."));
            }
            Ok(())
        },
    )?;
    Ok(true)
}

pub(super) fn encode(
    src: &Path,
    args: &[String],
    out: &Path,
    total_ms: u64,
    on_progress: &dyn Fn(f32),
    software: impl FnOnce(&dyn Fn(f32)) -> Result<(), CutError>,
) -> Result<(), CutError> {
    with_fallback(
        on_progress,
        |progress| try_hardware(src, args, out, total_ms, progress),
        software,
    )
}

fn with_fallback(
    on_progress: &dyn Fn(f32),
    hardware: impl FnOnce(&dyn Fn(f32)) -> Result<bool, CutError>,
    software: impl FnOnce(&dyn Fn(f32)) -> Result<(), CutError>,
) -> Result<(), CutError> {
    let last = Cell::new(0.0_f32);
    let progress = |value: f32| {
        last.set(value.max(last.get()));
        on_progress(last.get())
    };
    match hardware(&progress) {
        Ok(true) => Ok(()),
        Ok(false) => software(on_progress),
        Err(error) if retryable(&error) => software(&progress),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "cuvid_tests.rs"]
mod tests;
