//! Auto-edit, polish, and export boundary for integrated screen recordings.
//!
//! Capture ownership, readiness, and device lifecycle stay in the parent module.
//! This module owns bounded recorder metadata reads and all transformations from
//! EventTrack/EditPlan data to rendered or raw-export media.

use super::{align_ffmpeg_env, record_err, screen_record_cache_dir};
use crate::dispatch::{parse_args, snapshot};
use crate::output_paths::resolve_existing_project_file;
use crate::state::AppState;
use cut_core::{error_codes, CutError, VerbResult};
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;

const MAX_EDIT_PLAN_JSON_BYTES: u64 = 32 * 1024 * 1024;
const MAX_EVENT_TRACK_JSON_BYTES: u64 = 64 * 1024 * 1024;

pub(super) fn read_bounded_json(
    path: &Path,
    label: &str,
    max_bytes: u64,
    suggested_action: &str,
) -> Result<Vec<u8>, CutError> {
    let file = std::fs::File::open(path).map_err(|_| {
        CutError::new(
            error_codes::NOT_FOUND,
            format!("could not read the {label}"),
            format!("the {label} path must point at an existing JSON file"),
        )
        .with_suggested_action(suggested_action)
    })?;
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            CutError::new(
                error_codes::IO,
                format!("could not read the {label}"),
                format!("reading the {label} JSON failed"),
            )
            .with_suggested_action(suggested_action)
        })?;
    if bytes.len() as u64 > max_bytes {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!(
                "the {label} exceeds the {} MiB limit",
                max_bytes / (1024 * 1024)
            ),
            format!("the {label} JSON is too large to process safely"),
        )
        .with_suggested_action(suggested_action));
    }
    Ok(bytes)
}

/// screen_record.autoedit{track, config?, webcam?, studio_events?, scene_receipt?}
/// runs the recorder's auto-edit engine, then applies any validated Studio and
/// Recording Scenes projections into its editable plan.
pub(crate) async fn screen_record_autoedit(
    state: &AppState,
    args: Value,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct Args {
        track: String,
        config: Option<Value>,
        webcam: Option<String>,
        camera_artifact: Option<record_core::CameraArtifact>,
        studio_events: Option<String>,
        scene_receipt: Option<String>,
    }
    let a: Args = parse_args(args)?;
    let (_project, _edl, dir, _at) = snapshot(state).await?;
    let camera_clock = a
        .camera_artifact
        .as_ref()
        .map(|artifact| {
            artifact
                .validate()
                .map(|_| artifact.clock)
                .map_err(crate::screen_record::record_err)
        })
        .transpose()?;
    let track_path = resolve_existing_project_file(
        &dir,
        &a.track,
        "recording events file",
        "Run screen_record.stop first and pass the returned events path as track to screen_record.autoedit. If Stop is still saving, wait for the job to finish.",
    )?;
    if let Some(capture_dir) = track_path.parent() {
        if super::paused_take_guard::verified_live_pauses(
            capture_dir,
            &capture_dir.join("source.mp4"),
            true,
        )?
        .is_some()
            && track_path.file_name() != Some(std::ffi::OsStr::new("events.json"))
        {
            return Err(CutError::new(
                error_codes::CONFLICT,
                "This events file does not match the paused recording.",
                "Autoedit needs the `events` file returned by `screen_record.stop` for this paused recording.",
            )
            .with_suggested_action(
                "Pass the `events` path returned by Stop as `track` to `screen_record.autoedit`. If Stop is still saving, wait for the job to finish.",
            ));
        }
    }
    let cache = screen_record_cache_dir(&dir)?;
    let scene_receipt = a
        .scene_receipt
        .as_deref()
        .map(|requested| {
            super::scene_projection_start::receipt_for_autoedit(&dir, &track_path, requested)
        })
        .transpose()?;
    let scene_camera = if let Some(receipt) = scene_receipt.as_ref() {
        super::camera_artifact_for_capture(&receipt.capture_dir)?
    } else {
        None
    };
    let capture_id = track_path
        .parent()
        .and_then(|capture_dir| super::plan_output::capture_id_for_plan(&cache, capture_dir));
    let stage = super::plan_output::PlanStage::new(&cache, capture_id)?;
    let out = stage.path();
    let config = parse_autoedit_config(a.config)?;
    let mut summary = autoedit(&track_path, out, &config)?;
    let webcam_path = if let Some(webcam) = a.webcam.as_deref() {
        Some(resolve_existing_project_file(
            &dir,
            webcam,
            "webcam stream",
            "pass the webcam path returned by screen_record.stop",
        )?)
    } else {
        None
    };
    let studio_events_path = if let Some(studio_events) = a.studio_events.as_deref() {
        Some(super::plain_existing_file_under_project(
            &dir,
            studio_events,
            "Studio events",
            "pass the studio_events path returned by screen_record.stop",
        )?)
    } else {
        None
    };
    if let Some(receipt) = scene_receipt.as_ref() {
        let mut plan = load_plan(out)?;
        super::scene_projection_start::apply_to_edit_plan(
            &mut plan,
            receipt,
            scene_camera.as_ref(),
        )?;
        super::cache_output::write(
            out,
            &serde_json::to_vec_pretty(&plan).map_err(|_| {
                CutError::new(
                    error_codes::IO,
                    "could not prepare the Recording Scenes edit",
                    "The recording edit could not be prepared.",
                )
                .with_suggested_action("Report this message to support, then try screen_record.autoedit again.")
            })?,
        )
        .map_err(|_| {
            CutError::new(
                error_codes::IO,
                "could not write the Recording Scenes edit",
                "writing the plan file failed after applying Recording Scenes",
            )
            .with_suggested_action("Check access and free space in the project folder, then try screen_record.autoedit again.")
        })?;
        summary = format!("{summary}; Recording Scenes replay");
    }
    let mut studio_event_count = 0usize;
    if webcam_path.is_some() || studio_events_path.is_some() || camera_clock.is_some() {
        let log = if let Some(path) = studio_events_path.as_deref() {
            crate::screen_record_studio::read_studio_events(path)?
        } else {
            crate::screen_record_studio::StudioEventLog::default()
        };
        let mut plan = load_plan(out)?;
        studio_event_count = crate::screen_record_studio::apply_studio_events_to_plan(
            &mut plan,
            webcam_path.as_ref().map(|path| path.display().to_string()),
            camera_clock,
            &log,
        )?;
        super::cache_output::write(
            out,
            &serde_json::to_vec_pretty(&plan).map_err(|_| {
                CutError::new(
                    error_codes::IO,
                    "could not prepare the Studio recording edit",
                    "The recording edit could not be prepared.",
                )
                .with_suggested_action("Report this message to support, then try screen_record.autoedit again.")
            })?,
        )
        .map_err(|_| {
            CutError::new(
                error_codes::IO,
                "could not write the Studio recording edit",
                "writing the plan file failed after applying Studio events",
            )
            .with_suggested_action("Check access and free space in the project folder, then try screen_record.autoedit again.")
        })?;
        if studio_event_count > 0 {
            summary = format!("{summary}; {studio_event_count} Studio camera event(s)");
        }
    }
    let out = stage.publish(&track_path)?;
    let effective_camera_clock = scene_camera
        .as_ref()
        .map(|camera| camera.artifact.clock)
        .or(camera_clock);
    Ok(VerbResult::ok(json!({
        "plan": out,
        "summary": summary,
        "config": config,
        "webcam": webcam_path,
        "camera_clock": effective_camera_clock,
        "studio_events": studio_events_path,
        "studio_event_count": studio_event_count,
        "scene_receipt": scene_receipt.as_ref().map(|receipt| &receipt.path),
    })))
}

pub(super) fn parse_autoedit_config(
    config: Option<Value>,
) -> Result<record_engine::EngineConfig, CutError> {
    let Some(config) = config else {
        return Ok(record_engine::EngineConfig::default());
    };
    let obj = config.as_object().ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "screen_record.autoedit config must be an object",
            "config is not an object",
        )
        .with_suggested_action(
            "Pass config as an object of settings, or omit it to use the defaults.",
        )
    })?;
    let allowed = [
        "max_zoom",
        "zoom_in_ms",
        "zoom_hold_min_ms",
        "zoom_out_ms",
        "dwell_merge_ms",
        "stay_zoomed_gap_ms",
        "cursor_window",
        "keycast_gap_ms",
        "keycast_hold_ms",
        "out_fps",
        "idle_threshold_ms",
        "enable_idle",
    ];
    if let Some(key) = obj.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("unknown screen_record.autoedit config key '{key}'"),
            format!("the config contains the unrecognized key '{key}'"),
        )
        .with_suggested_action(format!(
            "Remove '{key}' or use one of these settings: {}.",
            allowed.join(", ")
        )));
    }
    let mut merged =
        serde_json::to_value(record_engine::EngineConfig::default()).map_err(|_| {
            CutError::new(
                error_codes::IO,
                "could not prepare the default recording settings",
                "The recording edit could not be prepared.",
            )
            .with_suggested_action(
                "Report this message to support, then try screen_record.autoedit again.",
            )
        })?;
    if let Value::Object(base) = &mut merged {
        for (key, value) in obj {
            base.insert(key.clone(), value.clone());
        }
    }
    let cfg: record_engine::EngineConfig = serde_json::from_value(merged).map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "screen_record.autoedit config has an invalid value",
            "The recording edit could not be prepared.",
        )
        .with_suggested_action("Correct the named config value or omit it to use the default, then call screen_record.autoedit again.")
    })?;
    validate_autoedit_config(&cfg)?;
    Ok(cfg)
}

pub(super) fn validate_autoedit_config(cfg: &record_engine::EngineConfig) -> Result<(), CutError> {
    let invalid = |field: &str, action: String| {
        CutError::new(
            error_codes::INVALID_ARGS,
            format!("screen_record.autoedit config.{field} is invalid"),
            format!("the supplied {field} value is outside its allowed range"),
        )
        .with_suggested_action(action)
    };
    if !cfg.max_zoom.is_finite() || !(1.0..=8.0).contains(&cfg.max_zoom) {
        return Err(invalid(
            "max_zoom",
            "Pass max_zoom between 1.0 and 8.0.".into(),
        ));
    }
    if cfg.cursor_window == 0 || cfg.cursor_window > 121 {
        return Err(invalid(
            "cursor_window",
            "Pass cursor_window between 1 and 121 samples.".into(),
        ));
    }
    if !cfg.out_fps.is_finite() || !(1.0..=240.0).contains(&cfg.out_fps) {
        return Err(invalid("out_fps", "Pass out_fps between 1 and 240.".into()));
    }
    for (field, value) in [
        ("zoom_in_ms", cfg.zoom_in_ms),
        ("zoom_hold_min_ms", cfg.zoom_hold_min_ms),
        ("zoom_out_ms", cfg.zoom_out_ms),
        ("dwell_merge_ms", cfg.dwell_merge_ms),
        ("stay_zoomed_gap_ms", cfg.stay_zoomed_gap_ms),
        ("keycast_gap_ms", cfg.keycast_gap_ms),
        ("keycast_hold_ms", cfg.keycast_hold_ms),
        ("idle_threshold_ms", cfg.idle_threshold_ms),
    ] {
        if value > 60 * 60 * 1000 {
            return Err(invalid(
                field,
                format!("Pass {field} at most 3600000 milliseconds."),
            ));
        }
    }
    Ok(())
}

/// 16-hex digest of a plan file's bytes for the polish cache key.
pub(crate) fn plan_cache_tag(plan_path: &Path) -> Result<String, CutError> {
    use sha2::{Digest, Sha256};
    let bytes = read_bounded_json(
        plan_path,
        "recording edit plan",
        MAX_EDIT_PLAN_JSON_BYTES,
        "run screen_record.autoedit first to produce the plan",
    )?;
    let hex = format!("{:x}", Sha256::digest(&bytes));
    Ok(hex[..16].to_string())
}

/// Read + deserialize an `EditPlan` JSON (shared by render/export).
pub(super) fn load_plan(plan_path: &Path) -> Result<record_core::EditPlan, CutError> {
    let bytes = read_bounded_json(
        plan_path,
        "recording edit plan",
        MAX_EDIT_PLAN_JSON_BYTES,
        "run screen_record.autoedit first to produce the plan",
    )?;
    serde_json::from_slice(&bytes).map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "the recording edit plan is not valid JSON",
            "the plan file is not a valid recording edit plan",
        )
        .with_suggested_action("Run screen_record.autoedit again to make a new plan, then retry.")
    })
}

pub(super) fn load_events(track_path: &Path) -> Result<record_core::EventTrack, CutError> {
    let bytes = read_bounded_json(
        track_path,
        "recording events file",
        MAX_EVENT_TRACK_JSON_BYTES,
        "run screen_record.stop to write events.json first",
    )?;
    serde_json::from_slice(&bytes).map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "the recording events file is not valid JSON",
            "the events file is not valid recording data",
        )
        .with_suggested_action(
            "Restore the recording events file from a matching backup, or make a new recording.",
        )
    })
}

/// `screen_record.autoedit`: read the EventTrack JSON at `track_path`, run the
/// auto-edit engine (EventTrack → EditPlan), write the plan JSON to `out_plan`.
/// Returns a one-line human summary. Pure compute — no desktop, no ffmpeg.
pub fn autoedit(
    track_path: &Path,
    out_plan: &Path,
    cfg: &record_engine::EngineConfig,
) -> Result<String, CutError> {
    let events = load_events(track_path)?;
    let plan = record_engine::autoedit(&events, cfg);
    let json = serde_json::to_vec_pretty(&plan).map_err(|_| {
        CutError::new(
            error_codes::IO,
            "could not prepare the recording edit plan",
            "The recording edit could not be prepared.",
        )
        .with_suggested_action(
            "Report this message to support, then try screen_record.autoedit again.",
        )
    })?;
    super::cache_output::write(out_plan, &json).map_err(|_| {
        CutError::new(
            error_codes::IO,
            "could not write the recording edit plan",
            "writing the plan file failed",
        )
        .with_suggested_action("Check access and free space in the project folder, then try screen_record.autoedit again.")
    })?;
    let summary = format!(
        "autoedit: {} zoom keyframe(s), {} click effect(s), {} key-cast chip(s)",
        plan.zoom.keys.len(),
        plan.clicks.len(),
        plan.keycast.len(),
    );
    if events
        .cursor_correlation
        .detail
        .as_deref()
        .is_some_and(|detail| detail.starts_with("Input events unavailable:"))
    {
        return Ok(format!(
            "{summary}; Input events unavailable: click effects, automatic zoom, scroll data and keystrokes were not recorded"
        ));
    }
    Ok(summary)
}

/// Controlled counterpart for a tracked export job. The process control owns
/// the job's deadline/cancellation probe all the way down to ffmpeg children.
#[cfg(test)]
pub fn render_with_control(
    source: &Path,
    plan: &record_core::EditPlan,
    out: &Path,
    audio: Option<&Path>,
    control: &record_render::ffmpeg::ProcessControl,
) -> Result<u64, CutError> {
    render_with_control_progress(source, plan, out, audio, control, |_, _| {})
}

/// Like `render_with_control`, while reporting confirmed compositor frame flow
/// to a tracked caller. The recorder export job turns that into durable
/// `jobs.status` phase/progress evidence; foreground polish callers keep the
/// no-op observer above.
pub fn render_with_control_progress(
    source: &Path,
    plan: &record_core::EditPlan,
    out: &Path,
    audio: Option<&Path>,
    control: &record_render::ffmpeg::ProcessControl,
    on_frame: impl FnMut(u64, u64),
) -> Result<u64, CutError> {
    align_ffmpeg_env();
    let audio_s = audio.map(|p| p.to_string_lossy().into_owned());
    record_render::render_video_audio_with_control_progress(
        &source.to_string_lossy(),
        plan,
        &out.to_string_lossy(),
        audio_s.as_deref(),
        control,
        on_frame,
    )
    .map_err(record_err)
}

/// The polished editable clip: the same picture as
/// [`render_with_control_progress`], encoded at the faster polish preset.
pub fn render_polish_with_control_progress(
    source: &Path,
    plan: &record_core::EditPlan,
    out: &Path,
    audio: Option<&Path>,
    control: &record_render::ffmpeg::ProcessControl,
    on_frame: impl FnMut(u64, u64),
) -> Result<u64, CutError> {
    align_ffmpeg_env();
    let audio_s = audio.map(|p| p.to_string_lossy().into_owned());
    record_render::render_polish_with_control_progress(
        &source.to_string_lossy(),
        plan,
        &out.to_string_lossy(),
        audio_s.as_deref(),
        control,
        on_frame,
    )
    .map_err(record_err)
}

pub fn gif_with_control(
    source: &Path,
    out: &Path,
    fps: u32,
    width: u32,
    control: &record_render::ffmpeg::ProcessControl,
) -> Result<(), CutError> {
    align_ffmpeg_env();
    record_render::ffmpeg::mp4_to_gif_with_control(
        &source.to_string_lossy(),
        &out.to_string_lossy(),
        fps,
        width,
        control,
    )
    .map_err(record_err)
}

/// Keep the process owner's explicit cancellation and deadline result at the
/// raw-mux boundary. Other recorder failures still use the public mapping.
fn raw_mux_control_error(error: record_core::RecordError) -> CutError {
    match (error.code.as_str(), error.message.as_str()) {
        (error_codes::RENDER_CANCELLED, "screen-record render canceled") => CutError::new(
            error_codes::RENDER_CANCELLED,
            "screen-record render canceled",
            "The recording edit was canceled.",
        )
        .with_suggested_action("Start the recording edit again when you are ready."),
        (error_codes::FFMPEG, "screen-record render timed out") => CutError::new(
            error_codes::FFMPEG,
            "screen-record render timed out",
            "The recording edit reached its deadline.",
        )
        .with_suggested_action("Reduce the recording length or retry the edit."),
        _ => record_err(error),
    }
}

/// The FAST path for `screen_record.polish{raw:true}` produces an editable clip
/// WITHOUT the (slow) zoom/cursor/frame re-encode. Stream-COPIES the captured video
/// and, when a mic WAV is present, muxes it as the audio track (AAC). ffmpeg `-c:v
/// copy` is near-instant even for long recordings, vs a full re-render — so "stop →
/// editable clip" is fast. The EditPlan is ignored on this path (raw = no polish); the
/// user can run a normal polish afterwards if they want the auto-zoom/cursor pass.
pub fn mux_raw_with_control(
    source: &Path,
    audio: Option<&Path>,
    out: &Path,
    control: &record_render::ffmpeg::ProcessControl,
) -> Result<(), CutError> {
    align_ffmpeg_env();
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let mut cmd = std::process::Command::new(&ffmpeg);
    cmd.arg("-y");
    record_render::ffmpeg::with_media_process_control(control, || {
        cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, source)?;
        if let Some(a) = audio {
            let video_duration = super::raw_mux::video_duration_arg(source).or_else(|error| {
                control
                    .check("probe raw mux video duration")
                    .map_err(raw_mux_control_error)?;
                Err(error)
            })?;
            cut_media::ffmpeg::push_ffmpeg_literal_input(&mut cmd, a)?;
            cmd.args([
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                // Pad and cut the audio to the video length; `-shortest` with an
                // endless pad could keep FFmpeg encoding silence forever.
                "-af",
                &format!("apad=whole_dur={video_duration},atrim=duration={video_duration}"),
            ]);
        } else {
            cmd.args(["-map", "0:v:0", "-c", "copy"]);
        }
        Ok::<(), CutError>(())
    })?;
    cmd.arg(out);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let output = record_render::ffmpeg::command_output_with_control(
        &mut cmd,
        control,
        "raw mux ffmpeg spawn",
    )
    .map_err(raw_mux_control_error)?;
    if !output.status.success() {
        #[cfg(windows)]
        super::log_recording_tool_failure(None, error_codes::FFMPEG);
        return Err(CutError::new(
            error_codes::FFMPEG,
            "could not prepare the original recording",
            "The recording video and audio could not be combined.",
        )
        .with_suggested_action(
            "Keep the original recording, check its video and audio files, then try again.",
        ));
    }
    Ok(())
}
