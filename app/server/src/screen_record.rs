//! screen_record.rs — IN-PROCESS bridge to the integrated Cut recorder crates
//! and replaces the former spawned-CLI sidecar.
//!
//! Role: cutd LINKS the `record-*` crates (record-core / -engine / -render /
//! -capture, same Cargo workspace) and calls their public APIs DIRECTLY — there is
//! no child process, no recorder binary to resolve or stage, no stdout parsing.
//! This follows the matte pattern: the polish
//! pass bakes a content-addressed clip (dispatch.rs orchestrates bake → media.import
//! → edit.insert); every actual record-crate call lives here so the rest of cutd
//! stays recorder-agnostic.
//!
//! What this module exposes (all in-process, no spawn):
//!   - `doctor()`                      → `record_capture::doctor()` capability cards
//!   - `autoedit(track, out)`          → `record_engine::autoedit` (EventTrack→EditPlan)
//!   - `render(source, plan, out, audio?)` → `record_render::render_video_audio`
//!   - `gif(source, out, fps, width)`  → `record_render::ffmpeg::mp4_to_gif`
//!   - shared Start capture owner     → `record_capture::live_capture()` on a
//!                                       background thread, bounded or explicit-stop
//!
//! LIVE CAPTURE NOTE: the live backend (`capture-{linux,windows,macos}`, enabled
//! per-target in Cargo.toml) needs a real desktop session at RUNTIME (Linux XDG
//! ScreenCast portal / Windows WGC / macOS ScreenCaptureKit) — it can't capture on
//! a headless server. `start_capture` runs the blocking capture on a background
//! thread and finalizes `project.json` at the duration bound or explicit stop.
//! Unlike the old detached sidecar PROCESS, an in-process capture THREAD does NOT
//! survive a cutd restart — acceptable for the bounded model (a 15s capture rarely
//! outlives a restart) and the explicit cost of dropping the separate process.
//!
//! Dependencies: record-core/-engine/-render/-capture, cut_core (CutError). Primary
//! callers: dispatch.rs (`screen_record_doctor`/`_start`/`_autoedit`/`_polish`/`_export`).
#[path = "dispatch/screen_record_handlers/camera_look.rs"]
pub(crate) mod camera_look;
use cut_core::{error_codes, CutError, VerbResult};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
pub(crate) mod active_capture;
mod audio_meters;
#[cfg(test)]
mod audio_meters_tests;
mod audio_test_gate;
mod autoedit_args;
mod cadence;
mod camera_capture_outcome;
mod camera_capture_sidecar;
mod camera_join;
mod camera_join_media;
mod camera_only_tail;
mod camera_pause;
mod camera_pause_worker;
mod camera_public;
mod capture_artifacts;
mod capture_files;
mod capture_registry;
mod capture_session_control;
mod capture_terminal;
pub(crate) mod clip_markers;
mod containment;
pub(crate) mod created_project_rollback;
mod doctor_projection;
mod export_audio;
mod export_job;
mod export_progress;
pub(crate) mod finalization_budget;
#[cfg(any(windows, target_os = "macos", test))]
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
mod foreground_region_selection;
pub(crate) mod make_editable;
pub(crate) mod microphone;
mod monitor_start_admission;
mod paused_settings;
mod paused_settings_admission;
pub(crate) mod paused_take_guard;
pub(crate) mod pending_recordings;
mod plan_output;
pub(crate) mod polish_job;
mod raw_copy_job;
mod record_tool_alignment;
mod recording_failure;
#[cfg(any(windows, test))]
use recording_failure::log_recording_tool_failure;
mod recover_camera;
mod recover_camera_timing;
pub(crate) mod recover_take;
pub(crate) mod recovered_extent;
pub(crate) mod render_cleanup;
mod render_files;
pub(crate) mod take_edit;
pub(crate) mod take_refresh_job;
// The macOS-only Region start path receives a ticket only from the private
// foreground desktop bridge. It still enters the ordinary capture reservation
// below and has no schema/verb/UI representation.
#[allow(
    dead_code,
    reason = "parked private recorder; public controls use the ordinary take coordinator"
)]
#[cfg(target_os = "macos")]
mod macos_pause_capture;
#[allow(
    dead_code,
    reason = "parked private recorder; public controls use the ordinary take coordinator"
)]
#[cfg(target_os = "macos")]
mod macos_pause_session_start;
#[allow(
    dead_code,
    reason = "parked private recorder; public controls use the ordinary take coordinator"
)]
#[cfg(target_os = "macos")]
mod macos_pause_transition;
#[cfg(target_os = "macos")]
pub(crate) mod macos_region_bridge;
// The Windows-only Region handoff proves foreground ownership and one-use
// DisplayConfig admission before it enters the ordinary recorder reservation.
// The live WGC backend crops Direct3D frames on-GPU and maps input against the
// same physical subsurface. Public geometry admission does not call the picker.
#[cfg(windows)]
pub(crate) mod windows_region_bridge;
#[cfg(windows)]
mod windows_region_parent;

/// Synchronously retain and scrub the foreground-desktop handoff before the
/// async runtime exists. Only the host-native private bridge is eligible.
pub(crate) fn initialize_private_foreground_region_bridge(allow_foreground_bridge: bool) {
    #[cfg(target_os = "macos")]
    macos_region_bridge::initialize_from_child_environment(allow_foreground_bridge);
    #[cfg(windows)]
    windows_region_bridge::initialize_from_child_environment(allow_foreground_bridge);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = allow_foreground_bridge;
}
// Linux has a real portal/PipeWire capture backend, but it does not yet expose
// a pause-safe owner for the portal-selected screen or per-run audio sidecars.
// Keep its private admission fail-closed until those native boundaries can be
// sealed and projected without re-entering portal consent.
pub(crate) mod cache_output;
#[allow(dead_code)]
mod linux_pause_private_admission;
pub(crate) mod live_controls;
#[cfg(test)]
#[path = "screen_record/media_boundary_tests.rs"]
mod media_boundary_tests;
pub(crate) mod plan_inputs;
mod polish;
// REC-PAUSE-01 is a pure internal projection contract. It intentionally has no
// verb, filesystem writer, or live-worker caller until the pause-aware capture
// coordinator can produce the journal and sealed run inputs it requires.
#[allow(dead_code)]
mod pause_projection;
// REC-PAUSE-01 strict CFR qualification remains a private pure plan. It has
// no writer, verb, live capture, or public product surface.
#[allow(dead_code)]
mod pause_projection_frame_grid;
// REC-PAUSE-01 execution remains internal. The bounded macOS pause bridge
// reaches it only after the native owner seals the durable journal; Windows
// and Linux have no public pause/resume routing.
#[allow(dead_code)] // Linux builds retain the private Windows-only owner seam.
mod pause_projection_executor;
// REC-PAUSE-01 private session ownership. Windows WGC and macOS
// ScreenCaptureKit share this durable owner; only the bounded macOS bridge
// exposes public controls after its durable transitions.
#[allow(dead_code)] // Linux builds retain the private Windows-only owner seam.
mod pause_session_owner;
#[cfg(test)]
mod pause_session_owner_tests;
// REC-PAUSE-02 is a pure private command/fact protocol. It has no native
// worker registry, journal, public verb, or lifecycle caller in this slice.
#[allow(dead_code)]
mod pause_worker_protocol;
#[cfg(test)]
mod pause_worker_protocol_tests;
// The raw-capture stop path calls this muxer when `mux_raw:true`; it combines
// the sealed video and optional mic/system tracks without inventing an edit.
#[allow(
    dead_code,
    reason = "parked private recorder; public controls use the ordinary take coordinator"
)]
#[cfg(any(target_os = "macos", test))]
mod macos_pause_control;
mod pause_control;
mod paused_audio;
mod raw_mux;
mod recording_controls;
mod recording_scenes;
pub(crate) mod recovery;
mod region_geometry_source;
pub(crate) mod rehearsal;
mod switchable_microphone;
pub(crate) mod system_availability;
// Region tickets retain native/private values; public Start accepts only the
// reviewed exact-geometry or one-use selector and returns no native topology.
#[allow(dead_code)]
mod region_selection;
#[cfg(test)]
mod region_selection_tests;
#[allow(dead_code)]
mod region_selection_value;
mod run_seal_coordinator;
#[cfg(test)]
mod run_seal_coordinator_tests;
// Historical private Screen-only receipt seam. Public Recording Scenes uses
// recording_scenes + scene_projection_start instead; retain this module for
// its focused legacy tests without letting it surface a second receipt.
mod active_capture_preview_handler;
pub(crate) mod input_hook_startup;
#[cfg(any(windows, target_os = "macos"))]
mod private_pause_capture_projection;
#[allow(dead_code)] // Selection-only producer is connected by R1.
mod region_start_admission;
#[cfg(test)]
mod region_start_admission_tests;
mod region_target;
#[allow(dead_code)]
mod scene_live_start;
mod scene_projection_receipt_support;
mod scene_projection_start;
#[cfg(test)]
mod scene_projection_start_tests;
mod screenshot;
mod source_preview;
mod source_preview_handlers;
mod start_args;
pub(crate) use region_target::invalid_region as invalid_public_region_args;
mod start_handler;
mod start_project_identity;
mod start_readiness;
#[cfg(test)]
mod start_test_owner;
pub(crate) mod system_audio;
pub(crate) mod system_audio_capture;
mod system_audio_pause;
mod video_encoder_readiness;
mod windows_path;
// REC-PAUSE-01 server-only translation. It has no public caller: a later
// native lifecycle hook must supply a verified screen fragment/event factory.
#[allow(dead_code)]
mod windows_pause_adapter;
#[allow(dead_code)]
mod windows_pause_adapter_events;
// REC-PAUSE-01 private owner composition. It is Windows-only in production and
// has injected Linux ordering tests; it remains absent from every public path.
#[allow(dead_code)]
mod windows_pause_evidence;
// Private immutable per-run input evidence shared by native pause owners and
// recovery/projection seams; no verb or project schema names these sidecars.
#[allow(dead_code)]
mod windows_pause_evidence_artifacts;
#[allow(dead_code)]
mod windows_pause_evidence_contract;
#[allow(dead_code)]
mod windows_pause_input_sidecar;
#[allow(dead_code)] // Linux builds retain the private Windows-only owner seam.
mod windows_pause_session;
mod windows_pause_session_types;
// The private Windows admission accepts only exact screen plus owned
// microphone/system-audio streams; every other selected stream is refused.
#[allow(dead_code)] // It is called only by the Windows-private owner.
mod windows_pause_private_admission;
// Windows-only internal capture owner. It uses the ordinary reservation, Stop,
// project, and recovery path, but remains absent from public start routing.
#[cfg(windows)]
mod windows_pause_capture;
#[cfg(windows)]
mod windows_pause_session_start;
pub(crate) use autoedit_args::for_capture as autoedit_args_for_capture;
pub(crate) use capture_artifacts::{
    camera_artifact_for_capture, resolve_stop_artifacts, verified_camera_end,
};
pub(crate) use capture_files::{
    optional_plain_file_in_dir, plain_existing_file_under_dir, plain_existing_file_under_project,
};
#[cfg(test)]
pub(crate) use capture_registry::capture_test_lock;
pub(crate) use capture_registry::is_capture_active;
pub(crate) use capture_registry::refuse_project_transition_if_active;
#[cfg(test)]
pub(crate) use capture_registry::reserve_project_transition_test_capture;
pub use capture_registry::stop_capture;
use capture_registry::{capture_sessions, reserve_capture};
use capture_session_control::CaptureSessionControl;
pub(crate) use capture_session_control::{append_studio_marker, drain_studio_changes};
pub(crate) use capture_terminal::read_failure as capture_terminal_failure;
pub(crate) use containment::{
    capture_file, create_capture_dir, existing_capture_dir, publish_marker,
};
use doctor_projection::required_capture_card;
pub(crate) use doctor_projection::RecordStartAdmission;
#[cfg(test)]
use doctor_projection::{apply_capture_access_failure, ready_rollup, record_card};
pub use doctor_projection::{MonitorInfo, RecordCard, RecordDoctor};
// Preserves the module-level public WindowInfo path from doctor_projection.
pub(crate) use active_capture_preview_handler::live_frame_handler;
#[allow(unused_imports)]
pub use doctor_projection::WindowInfo;
#[cfg(test)]
pub(crate) use export_audio::for_source as export_audio_for_source;
pub(crate) use export_audio::CaptureExportAudio;
pub(crate) use export_job::{retry_screen_record_export, screen_record_export};
#[cfg(test)]
pub(crate) use polish::render_with_control;
#[cfg(test)]
use polish::{autoedit, parse_autoedit_config, read_bounded_json};
pub(crate) use polish::{
    gif_with_control, mux_raw_with_control, plan_cache_tag, render_polish_with_control_progress,
    render_with_control_progress, screen_record_autoedit,
};
pub(crate) use raw_copy_job::{record_saved_raw, screen_record_copy_raw};
pub(crate) use raw_mux::mux_raw_sources;
pub(crate) use recovery::recovery_status_handler;
pub(crate) use scene_projection_start::completed_receipt_for_stop;
pub use screenshot::capture_screenshot_png;
pub(crate) use source_preview_handlers::{
    capability_handler as source_preview_capability_handler,
    frame_handler as source_preview_frame_handler, hide_handler as source_preview_hide_handler,
    pause_handler as source_preview_pause_handler, resume_handler as source_preview_resume_handler,
    start_handler as source_preview_start_handler, status_handler as source_preview_status_handler,
    stop_handler as source_preview_stop_handler,
};
pub(crate) use start_handler::{readiness_status_handler, screen_record_start_with_actor};
#[cfg(test)]
pub(crate) use start_test_owner::{
    screen_record_start, screen_record_start_for_rollback_test, TestFallbackStartBehavior,
};

const CAPTURE_FPS_RANGE: std::ops::RangeInclusive<f64> = 1.0..=240.0;

/// Whether this server build configures the live recorder with a passive
/// cursor/click/scroll source. The target-specific dependency declarations
/// enable exactly one such backend on desktop targets; unsupported targets must
/// not advertise `InputEvents` merely because key capture was requested.
const fn configured_passive_input_capture() -> bool {
    cfg!(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))
}

fn validate_capture_settings(duration_ms: Option<u64>, fps: f64) -> Result<(), CutError> {
    if duration_ms == Some(0) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "duration_ms must be at least 1 when provided",
            "duration_ms is zero, so the recording has no time to run",
        ).with_suggested_action("Omit duration_ms for an open-ended screen_record.start, or pass a positive duration_ms."));
    }
    if !fps.is_finite() || !CAPTURE_FPS_RANGE.contains(&fps) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "fps must be finite and between 1 and 240",
            format!("received fps {fps}"),
        )
        .with_suggested_action("Pass fps between 1 and 240 to screen_record.start."));
    }
    Ok(())
}

/// Monotonic per-process counter that disambiguates two `screen_record.start`
/// calls landing in the same nanosecond (combined with pid + nanos → a unique,
/// filesystem-safe `capture_id`).
static CAPTURE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Mint a fresh, filesystem-safe, unique capture id: `cap_<pid>_<nanos>_<seq>`.
pub fn new_capture_id() -> String {
    let seq = CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("cap_{}_{nanos}_{seq}", std::process::id())
}

/// A native RecordError may contain an OS path or framework message. Keep its
/// stable code for clients, but give public replies only Cut-owned sentences.
pub fn record_err(e: record_core::RecordError) -> CutError {
    #[cfg(windows)]
    if e.code == record_core::error_codes::FFMPEG {
        log_recording_tool_failure(&e.message, &e.cause);
    }
    let public_code = match e.code.as_str() {
        "screen_share_cancelled" | "screen_share_denied" | "permission_denied" => e.code.as_str(),
        record_capture::VIDEO_ENCODER_UNAVAILABLE => record_capture::VIDEO_ENCODER_UNAVAILABLE,
        record_core::error_codes::NOT_FOUND => record_core::error_codes::NOT_FOUND,
        record_core::error_codes::INVALID_ARGS => record_core::error_codes::INVALID_ARGS,
        record_core::error_codes::IO => record_core::error_codes::IO,
        record_core::error_codes::FFMPEG => record_core::error_codes::FFMPEG,
        record_core::error_codes::CAPTURE => record_core::error_codes::CAPTURE,
        record_core::error_codes::UNIMPLEMENTED => record_core::error_codes::UNIMPLEMENTED,
        record_core::error_codes::GUARDRAIL => record_core::error_codes::GUARDRAIL,
        _ => record_core::error_codes::CAPTURE,
    };
    let (message, action) = match e.code.as_str() {
        record_core::error_codes::CAPTURE if recording_failure::nothing_recorded(&e) => (
            recording_failure::NOTHING_RECORDED,
            "Start the recording again and wait for the timer before you stop.",
        ),
        record_core::error_codes::CAPTURE if e.message == recording_failure::FINISH_FAILED => (
            recording_failure::FINISH_FAILED,
            recording_failure::CHECK_SAVED_PARTS,
        ),
        _ if e.message == recording_failure::KEPT_TAKE => (
            recording_failure::KEPT_TAKE,
            recording_failure::RECOVER_KEPT_TAKE,
        ),
        "screen_share_cancelled" => (
            "The screen sharing question was closed without a choice.",
            "Start again, choose a screen or window, and press Share.",
        ),
        "screen_share_denied" | "permission_denied" => (
            "Screen recording permission was not granted.",
            "Allow screen recording for Cut, then start again.",
        ),
        record_capture::VIDEO_ENCODER_UNAVAILABLE => (
            "The video encoder is unavailable.",
            "Choose an available video encoder and start again.",
        ),
        record_core::error_codes::FFMPEG => (
            "The video tool could not finish the recording.",
            "Check the video tool in Settings, then try the recording again.",
        ),
        record_core::error_codes::IO => (
            "The recording folder could not be accessed.",
            "Check access and free space in the recording folder, then try again.",
        ),
        record_core::error_codes::GUARDRAIL => (
            "The recording could not be saved within its safety limit.",
            "Keep the recording folder and contact support for recovery.",
        ),
        _ => (
            "The recording could not be completed.",
            "Try the recording again; if it still fails, report the recording id to support.",
        ),
    };
    CutError::new(public_code, message, message).with_suggested_action(action)
}

/// Refresh the Recorder tool path while honoring operator overrides.
fn align_ffmpeg_env() {
    record_tool_alignment::align();
}

fn scene_terminal_error(
    error: record_capture::PrivateSceneCoordinatorError,
) -> record_core::RecordError {
    let (code, message) = if error.is_file_io() {
        (
            record_core::error_codes::IO,
            "seal private Screen-only scene receipt",
        )
    } else {
        (
            record_core::error_codes::CAPTURE,
            recording_failure::FINISH_FAILED,
        )
    };
    // Keep scene diagnostics out of the recorder's native encoder heuristics.
    record_core::RecordError::new(code, message, message)
}

/// Report compiled capabilities and the runtime checks that passed.
pub fn doctor() -> RecordDoctor {
    doctor_projection::doctor()
}

pub(crate) async fn screen_record_doctor(args: Value) -> Result<VerbResult, CutError> {
    doctor_projection::screen_record_doctor(args).await
}

/// Voiceover records only the microphone: admit it from microphone readiness
/// alone. No screen read, list, or capture check happens on this path, and the
/// microphone itself opens only after the take is accepted. When macOS has not
/// asked yet, this start makes it ask and returns what to do next.
#[cfg(any(not(target_os = "linux"), test))]
pub(crate) fn ensure_voiceover_ready() -> Result<(), CutError> {
    microphone::readiness::admit_voiceover(
        microphone::readiness::MicrophoneReadiness::current(),
        record_capture::request_microphone_access,
    )
}

/// Resolve a `<cutproj>/cache/screen_record/` path, creating the dir.
pub(crate) fn screen_record_cache_dir(project_dir: &Path) -> Result<PathBuf, CutError> {
    containment::cache_dir(project_dir)
}

/// Scan on daemon/project open and again immediately before a fresh capture. A scan
/// only ever promotes independently verified finalized checkpoints; live or PID-
/// ambiguous owners are reported as deferred and never signalled.
/// Start a live capture on a background thread (in-process). The thread runs
/// `record_capture::live_capture().capture(cfg, stop)` — which finalizes the source
/// video + EventTrack and writes the `RecordingProject` JSON to `project_path` once
/// the capture ends. Returns IMMEDIATELY; the caller (`screen_record.stop`) polls
/// `project_path` for completion. A failure inside the thread is appended to
/// `log_path` so a stuck/failed capture is diagnosable.
///
/// OPEN-ENDED: when `duration_ms` is `None` the capture runs UNTIL STOPPED —
/// `screen_record.stop` calls [`stop_capture`] which sets this capture's registered
/// flag, ending the recording promptly. When `duration_ms` is `Some(ms)` it is an
/// upper bound (whichever fires first — the deadline or the stop flag — ends it). The
/// flag is registered in [`CAPTURE_STOPS`] under `capture_id` so `stop` can find it.
///
/// Returns an error UP FRONT only when no live-capture backend is compiled for this
/// OS/build (a headless/server build) — so the caller can report a clean
/// `not recording` instead of a thread that silently never produces a file. The
/// desktop-permission prompt (first Linux portal consent / macOS TCC) happens
/// inside `cap.capture()` on the running desktop.
#[allow(clippy::too_many_arguments)]
/// Strip `\\?\` before passing an otherwise-valid path to the Windows capture
/// backend or ffmpeg; `std::fs::canonicalize` returns that prefix on Windows.
/// This is a no-op for ordinary and Unix paths.
pub(crate) fn strip_verbatim_prefix(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p.to_path_buf()
    }
}

pub(in crate::screen_record) struct RecordedStartSettings {
    pub(crate) camera_presentation: record_recovery::RecordedCameraPresentation,
    pub(in crate::screen_record) window_title: Option<String>,
    pub(in crate::screen_record) screen_source: Option<paused_settings::SourceSelection>,
}

impl Default for RecordedStartSettings {
    fn default() -> Self {
        Self {
            camera_presentation: record_recovery::RecordedCameraPresentation::Separate,
            window_title: None,
            screen_source: None,
        }
    }
}

/// Ordinary Start supplies the admitted target and optional frozen public
/// scene snapshot here, including display, window and region requests.
#[allow(clippy::too_many_arguments)]
fn start_capture_with_recording_scenes(
    capture_id: String,
    duration_ms: Option<u64>,
    fps: f64,
    quality: Option<record_core::CaptureQualityRequest>,
    audio: bool,
    microphone_source: record_capture::MicrophoneSource,
    system_audio: bool,
    keys: bool,
    monitor: Option<u32>,
    monitor_id: Option<String>,
    window: Option<String>,
    region: Option<record_capture::CaptureRegion>,
    camera_id: Option<String>,
    start_settings: RecordedStartSettings,
    recording_scene_snapshot: Option<record_core::AcceptedStartSnapshot>,
    recording_scene_camera_admitted: bool,
    project_dir: PathBuf,
    out_dir: PathBuf,
    project_path: PathBuf,
    log_path: PathBuf,
) -> Result<(), CutError> {
    start_capture_with_backend(
        capture_id,
        duration_ms,
        fps,
        quality,
        audio,
        microphone_source,
        system_audio,
        keys,
        monitor,
        monitor_id,
        window,
        region,
        camera_id,
        start_settings,
        recording_scene_snapshot,
        recording_scene_camera_admitted,
        project_dir,
        out_dir,
        project_path,
        log_path,
        configured_passive_input_capture(),
        || {
            record_capture::live_capture().ok_or_else(|| {
                record_core::RecordError::new(
                    "capture",
                    "no live capture backend",
                    "live_capture() returned None inside the capture thread",
                )
            })
        },
    )
}

#[allow(clippy::too_many_arguments)]
fn start_capture_with_backend<F>(
    capture_id: String,
    duration_ms: Option<u64>,
    fps: f64,
    quality: Option<record_core::CaptureQualityRequest>,
    audio: bool,
    microphone_source: record_capture::MicrophoneSource,
    system_audio: bool,
    keys: bool,
    monitor: Option<u32>,
    monitor_id: Option<String>,
    window: Option<String>,
    region: Option<record_capture::CaptureRegion>,
    camera_id: Option<String>,
    start_settings: RecordedStartSettings,
    recording_scene_snapshot: Option<record_core::AcceptedStartSnapshot>,
    recording_scene_camera_admitted: bool,
    project_dir: PathBuf,
    out_dir: PathBuf,
    project_path: PathBuf,
    log_path: PathBuf,
    passive_input_capture_active: bool,
    backend: F,
) -> Result<(), CutError>
where
    F: FnOnce() -> record_core::Result<Box<dyn record_capture::Capture>> + Send + 'static,
{
    align_ffmpeg_env();
    validate_capture_settings(duration_ms, fps)?;
    let capture_cadence = cadence::from_server_fps(fps)?;
    // Normalize the `\\?\` verbatim prefix off every runtime capture path before
    // constructing the scene owner or entering a native backend. On Windows the
    // caller canonicalizes these paths, while windows-capture and ffmpeg reject the
    // verbatim spelling (os error 123). Keeping only `out_dir` plain made the same
    // capture directory compare unequal to the verbatim project-owned path during
    // Recording Scenes receipt publication.
    let project_dir = strip_verbatim_prefix(&project_dir);
    let out_dir = strip_verbatim_prefix(&out_dir);
    let project_path = strip_verbatim_prefix(&project_path);
    let log_path = strip_verbatim_prefix(&log_path);
    windows_path::ensure_wgc_checkpoint_path_supported(&out_dir)?;
    let public_recording_scenes = recording_scene_snapshot.is_some();
    let input_capture_active = passive_input_capture_active || (cfg!(target_os = "macos") && keys);
    let control = match recording_scene_snapshot {
        Some(snapshot) => CaptureSessionControl::new_recording_scenes_live(
            duration_ms,
            audio,
            system_audio,
            input_capture_active,
            &project_dir,
            &capture_id,
            snapshot,
            recording_scene_camera_admitted,
        )
        .map_err(|_| {
            CutError::new(
                error_codes::IO,
                "could not prepare Recording Scenes",
                "Recording Scenes could not be prepared.",
            )
            .with_suggested_action("Check access and free space in the project folder, then start the recording again.")
        })?,
        None => CaptureSessionControl::new(
            duration_ms,
            audio,
            system_audio,
            input_capture_active,
        ),
    };
    control.enable_pause(camera_id.is_some())?;
    if recording_controls::paused_settings_supported() {
        control.enable_paused_settings(
            camera_id.clone(),
            start_settings,
            audio.then(|| microphone_source.clone()),
            system_audio,
        )?;
    }
    control.bind_late_sound_capture_dir(&out_dir)?;
    let clock = record_capture::CaptureClock::new()
        .with_pause_gate(control.pause_gate())
        .with_pause_registration(control.pause_registration())
        .with_resume_selection(control.resume_selection());
    let server_microphone = audio && recording_controls::paused_settings_supported();
    let system_audio_pause = if system_audio && cfg!(any(windows, target_os = "linux")) {
        let meter = control.system_audio_meter().ok_or_else(|| {
            CutError::new(
                error_codes::CONFLICT,
                "System sound is not ready to record.",
                "the selected system-sound worker has no readiness meter",
            )
            .with_suggested_action("Check the system sound setting, then start a new recording.")
        })?;
        let handle = system_audio_pause::SystemAudioPauseHandle::new(
            control.pause_gate(),
            meter,
            control.stop_signal(),
        );
        control.register_pause_handle(handle.clone())?;
        Some(handle)
    } else {
        None
    };
    // Held by the worker until it ends; a backend that stops its native audio
    // at the capture-end boundary (macOS) releases it there.
    let system_audio_lease: Option<record_capture::SharedSystemAudioLease> =
        system_audio_capture::reserve(system_audio)?
            .map(|lease| std::sync::Arc::new(std::sync::Mutex::new(Some(lease))));
    let cfg = record_capture::CaptureConfig {
        // Pass `None` straight through for OPEN-ENDED ("record until I stop").
        // The backend treats None as "run until the external stop flag is set".
        duration_ms,
        fps,
        quality,
        capture_cursor: false, // hide the OS cursor; polish re-renders a synthetic one
        monitor,
        // When set, this exact opaque Doctor identity is authoritative over the
        // legacy ordinal. Native backends re-enumerate and refuse rather than
        // substituting a display if it disappeared.
        monitor_id,
        window, // exact opaque app-window id from Doctor (None = whole screen)
        region,
        audio: audio && !server_microphone,
        microphone_source,
        microphone_level: control.microphone_meter(),
        // On macOS the SCK backend captures desktop/system audio inside the same
        // stream (the avfoundation `:default` loopback recorded the MIC, not system audio).
        // Linux/Windows ignore this field and capture system audio via their parallel loopback
        // path above; macOS takes the SCK route and the split happens after capture (below).
        system_audio,
        capture_keys: keys,
        omit_macos_pointer_events: !passive_input_capture_active,
        out_dir: out_dir.to_string_lossy().into_owned(),
        checkpoint: Some(record_capture::CheckpointConfig {
            manifest_dir: out_dir.to_string_lossy().into_owned(),
            interval_ms: recovery::CHECKPOINT_INTERVAL_MS,
        }),
        clock: Some(clock.clone()),
        readiness: Some(control.readiness()),
        controller_placement: Some(control.controller_placement()),
        source_lifecycle: Some(control.source_lifecycle()),
        active_preview: Some(control.active_preview()),
        system_audio_lease: system_audio_lease.clone(),
    };
    #[cfg(target_os = "linux")]
    let mut region_grant = None;
    let reservation = capture_registry::reserve_capture_after_preview_release(
        capture_id.clone(),
        control.clone(),
        Some(project_dir.clone()),
        || {
            #[cfg(target_os = "linux")]
            if let Some(crop) = cfg.region {
                region_grant = Some(source_preview::take_region_grant(
                    cfg.monitor_id.as_deref(),
                    crop,
                )?);
            }
            source_preview::release_for_recording()
        },
    )?;
    if control.observe_backend_start(clock.clone()).is_err() {
        let _ = control.terminalize();
        return Err(CutError::new(
            error_codes::IO,
            "could not start the screen recording",
            "The screen recording could not start.",
        )
        .with_suggested_action(
            "Try starting the recording again; if it still fails, restart ShellX Cut.",
        ));
    }
    if server_microphone {
        if let Err(error) =
            control.start_switchable_microphone(clock, cfg.microphone_source.clone())
        {
            let _ = control.terminalize();
            return Err(error);
        }
    }
    // Written before the native capture opens: if this process dies, the next
    // start of the app still knows a recording was running.
    pending_recordings::note_started(&capture_id, &project_dir);
    let pending_id = capture_id.clone();
    let control_for_thread = control.clone();
    let worker = std::thread::Builder::new()
        .name(format!("cut-capture-{capture_id}"))
        .spawn(move || {
            let _reservation = reservation;
            let _terminal_guard = control_for_thread.terminal_guard();
            let _system_audio_lease = system_audio_lease;
            let result: Result<(), record_core::RecordError> = if !control_for_thread
                .claim_native_launch()
            {
                // `screen_record.stop` linearized before this queued worker
                // reached its native handoff. Do not open a portal/WGC/SCK
                // session or start input/audio sidecars after that terminal
                // request; publish the usual typed terminal evidence instead.
                Err(record_core::RecordError::new(
                    record_core::error_codes::CAPTURE,
                    "screen capture stopped before native start",
                    "screen_record.stop won before the recorder opened its native capture backend",
                )
                .with_action("start a new recording when you are ready to capture"))
            } else {
                let camera_sidecar = camera_capture_sidecar::CameraCaptureSidecar::start(
                    camera_id,
                    &capture_id,
                    &out_dir,
                    cfg.clock.clone(),
                    control_for_thread.stop_signal(),
                    &control_for_thread,
                );
                match camera_sidecar {
                    Err(error) => Err(error),
                    Ok(camera_sidecar) => {
                // Linux/Windows capture system audio beside the screen backend and
                // join it before completion; macOS owns its tap inside native capture.
                let system_audio_worker = if system_audio && !cfg!(target_os = "macos") {
                    let sys_out = out_dir.join("system.wav");
                    let sys_log = log_path.clone();
                    let sys_capture_id = capture_id.clone();
                    let sys_stop = control_for_thread.stop_signal();
                    let sys_meter = control_for_thread.system_audio_meter();
                    let clock = cfg.clock.clone();
                    let pause_for_worker = system_audio_pause.clone();
                    std::thread::Builder::new()
                        .name("cut-system-audio".into())
                        .spawn(move || {
                            let _pause_worker = pause_for_worker.as_ref().map(|handle| handle.worker_guard());
                            let Some(capture_started) = clock
                                .as_ref()
                                .and_then(|clock| clock.wait_started(&sys_stop))
                            else {
                                return;
                            };
                            let gate = clock.as_ref().and_then(|clock| clock.pause_gate().cloned());
                            if system_audio::capture_system_audio_artifact_with_pause_gate(
                                &sys_out,
                                duration_ms,
                                sys_stop,
                                capture_started,
                                sys_meter,
                                gate,
                            ).is_err() {
                                if let Ok(mut f) = std::fs::OpenOptions::new()
                                    .create(true)
                                    .append(true)
                                    .open(&sys_log)
                                {
                                    use std::io::Write;
                                    let _ = writeln!(f, "system-audio capture skipped [capture] for {sys_capture_id}");
                                }
                            }
                        })
                        .inspect_err(|_| {
                            if let Some(handle) = &system_audio_pause {
                                handle.mark_finished();
                            }
                            let _ = control_for_thread.terminalize();
                            tracing::error!(capture_id = %capture_id, failure_kind = "thread_spawn");
                        })
                        .ok()
                } else {
                    None
                };
                // Resolve the backend INSIDE the thread (the trait object is not moved across
                // threads; only this factory crosses the spawn boundary). Stop can
                // still race after the launch claim, so check it once more before
                // entering native code; once native code is entered, all existing
                // platform backends share this same stop signal.
                let captured = (|| {
                    #[cfg(target_os = "linux")]
                    let cap = match region_grant { Some(grant) => record_capture::live_linux_region_capture(grant), None => backend()? };
                    #[cfg(not(target_os = "linux"))]
                    let cap = backend()?;
                    if control_for_thread.stop_requested() {
                        return Err(record_core::RecordError::new(
                            record_core::error_codes::CAPTURE,
                            "screen capture stopped before native start",
                            "screen_record.stop arrived while the recorder was preparing its native capture backend",
                        )
                        .with_action("start a new recording when you are ready to capture"));
                    }
                    let prepublished_project = cap.prepublished_project();
                    admit_public_scene_capture_owner(
                        public_recording_scenes,
                        prepublished_project,
                    )?;
                    cap.capture(&cfg, control_for_thread.stop_signal())
                        .map(|output| (output, prepublished_project))
                })();
                // A natural deadline and a backend error both stop the private
                // lifecycle before they wake sidecars for finalization.
                let scene_terminal = match captured.as_ref() {
                    Ok((output, _)) => control_for_thread
                        .terminalize_after_capture(output.events.duration_ms),
                    Err(_) => control_for_thread.terminalize(),
                }
                .map_err(scene_terminal_error);
                // Close the writer before publishing the terminal or releasing the reservation.
                let camera_outcome = camera_capture_sidecar::CameraCaptureSidecar::finish_for_screen(
                    camera_sidecar,
                    captured.is_ok(),
                )
                .inspect_err(|error| camera_capture_sidecar::log_failure(&log_path, error));
                let late_microphone = control_for_thread.finish_late_microphone();
                let late_system_audio = {
                    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
                    { control_for_thread.finish_late_system_audio(&log_path) }
                    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
                    { Ok(()) }
                };
                system_audio_capture::finalize_worker(system_audio_worker, &log_path)
                    .and(late_system_audio)
                    .and(late_microphone.map_err(|error| record_core::RecordError::new(
                        record_core::error_codes::CAPTURE, error.message, error.cause,
                    )))
                    .and_then(|late_microphone| captured.map(|captured| (late_microphone, captured)))
                    .and_then(|(late_microphone, (mut out, prepublished_project))| {
                        scene_terminal?;
                        let mut camera_outcome = camera_outcome?;
                        camera_outcome.log_diagnostic(&log_path);
                        camera_outcome.persist_notice(&out_dir)?;
                        control_for_thread.save_sound_notes(&out_dir, &capture_id);
                        out.camera_artifact = camera_outcome.resolve_artifact(&out_dir)?;
                        out.webcam_video = out
                            .camera_artifact
                            .as_ref()
                            .map(|artifact| artifact.video.clone());
                        camera_only_tail::finish(&out_dir, &mut out)?;
                        // Current macOS capture writes Core Audio system.wav beside a
                        // video-only source. Keep the compatibility normalizer for an
                        // older source that still carries embedded SCK audio.
                        #[cfg(target_os = "macos")]
                        if system_audio {
                            split_mac_system_audio(std::path::Path::new(&out.source_video))
                                .map_err(|cause| {
                                    record_core::RecordError::new(
                                        "ffmpeg",
                                        "cannot safely read recorded system audio",
                                        cause.to_string(),
                                    )
                                    .with_action("use a readable capture source and retry recording")
                                })?;
                        }
                        if let Some((path, outcome)) = late_microphone {
                            out.audio = path;
                            out.microphone_outcome = outcome;
                        }
                        microphone::persist_capture_outcome(&out_dir, out.microphone_outcome)?;
                        let project = out.into_project_with_capture_cadence(capture_cadence);
                        let bytes = input_hook_startup::project_bytes(
                            &project,
                            &control_for_thread.input_hook_startup(),
                            prepublished_project,
                        ).map_err(|e| {
                            record_core::RecordError::new(
                                "io",
                                "serialize RecordingProject",
                                e.to_string(),
                            )
                        })?;
                        // A public Recording Scenes receipt commits the exact
                        // source and serialized project bytes first. Stop only
                        // polls project.json, so it cannot observe a finalized
                        // project before its scene replay is durable.
                        scene_projection_start::publish_completed_projection(
                            &control_for_thread,
                            &project_dir,
                            &capture_id,
                            &out_dir,
                            &project_path,
                            &project,
                            &bytes,
                        )?;
                        paused_take_guard::admit_live_source(
                            &out_dir,
                            Path::new(&project.source_video),
                        )
                        .map_err(|error| {
                            record_core::RecordError::new(
                                "io",
                                "verify paused recording source",
                                error.to_string(),
                            )
                        })?;
                        // The final project projection is published before the manifest's
                        // authoritative Complete receipt. A private pause owner may already
                        // have atomically published the same checked projection alongside its
                        // source/events receipt; never replace that no-replace evidence.
                        if prepublished_project {
                            verify_prepublished_project(&project_path, &bytes)?;
                        } else {
                            record_recovery::replace_synced(&project_path, &bytes).map_err(
                                |e| {
                                    record_core::RecordError::new(
                                        "io",
                                        "write project.json",
                                        e.to_string(),
                                    )
                                },
                            )?;
                        }
                        recovery::complete(&out_dir, Path::new(&project.source_video)).map_err(
                            |e| {
                                record_core::RecordError::new(
                                    "io",
                                    "publish recording receipt",
                                    e.to_string(),
                                )
                            },
                        )?;
                        Ok(())
                    })
                    }
                }
            };
            // Covers a Stop-before-launch rejection as well as the ordinary
            // native completion path. The operation is idempotent and preserves
            // the one terminal state before recovery/error publication.
            let _ = control_for_thread.terminalize();
            if let Err(e) = result {
                // Seal before reporting: Stop returns as soon as the failure is
                // published, and the capture must not be left unsealed (it
                // would show as an unresolved capture until a restart).
                let kept = recovery::seal_after_failure(&out_dir);
                let e = recording_failure::explain(
                    e,
                    control_for_thread.stop_requested(),
                    control_for_thread.readiness_status(),
                    kept.as_ref(),
                );
                let mut e = recording_failure::with_kept_take(e, kept.as_ref());
                if recording_failure::nothing_recorded(&e) {
                    if let Some(note) = pending_recordings::mark_nothing_recorded(&out_dir) {
                        e.cause = format!("{} {note}", e.cause);
                    }
                }
                pending_recordings::after_failure(
                    &capture_id,
                    recording_failure::nothing_recorded(&e),
                );
                let _ = capture_terminal::publish_failure(&project_dir, &capture_id, &e);
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log_path)
                {
                    use std::io::Write;
                    let _ = writeln!(
                        f,
                        "capture failed [{}] for {}",
                        record_err(e.clone()).code, capture_id
                    );
                }
            }
        });
    if worker.is_err() {
        pending_recordings::remove(&pending_id);
        let _ = control.terminalize();
        return Err(CutError::new(
            error_codes::IO,
            "could not start the screen recording",
            "The screen recording could not start.",
        )
        .with_suggested_action(
            "Try starting the recording again; if it still fails, restart ShellX Cut.",
        ));
    }
    Ok(())
}

/// A prepublished owner makes `project.json` visible inside its native capture
/// transaction. Public scenes instead seal a create-only receipt first, so it
/// is refused before that owner can enter `Capture::capture` until it can join
/// both publications atomically.
fn admit_public_scene_capture_owner(
    public_recording_scenes: bool,
    prepublished_project: bool,
) -> record_core::Result<()> {
    if public_recording_scenes && prepublished_project {
        return Err(record_core::RecordError::new(
            record_core::error_codes::CAPTURE,
            "Recording Scenes cannot start on a prepublished capture owner",
            "this capture owner would make project.json visible before the required Recording Scenes receipt",
        )
        .with_action("start an ordinary screen capture or use a capture owner that atomically publishes the public scene receipt"));
    }
    Ok(())
}

fn verify_prepublished_project(project_path: &Path, expected: &[u8]) -> record_core::Result<()> {
    if !record_recovery::is_plain_regular_file(project_path).unwrap_or(false) {
        return Err(record_core::RecordError::new(
            "io",
            "verify prepublished project.json",
            "the private capture owner did not publish a local project projection",
        ));
    }
    let actual = std::fs::read(project_path).map_err(|error| {
        record_core::RecordError::new("io", "read prepublished project.json", error.to_string())
    })?;
    if actual != expected {
        return Err(record_core::RecordError::new(
            "io",
            "verify prepublished project.json",
            "the private capture projection differs from its returned recording project",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn start_capture_with_test_backend<F>(
    capture_id: String,
    duration_ms: Option<u64>,
    fps: f64,
    audio: bool,
    system_audio: bool,
    keys: bool,
    monitor: Option<u32>,
    monitor_id: Option<String>,
    window: Option<String>,
    region: Option<record_capture::CaptureRegion>,
    project_dir: PathBuf,
    out_dir: PathBuf,
    project_path: PathBuf,
    log_path: PathBuf,
    backend: F,
) -> Result<(), CutError>
where
    F: FnOnce() -> record_core::Result<Box<dyn record_capture::Capture>> + Send + 'static,
{
    start_capture_with_backend(
        capture_id,
        duration_ms,
        fps,
        None,
        audio,
        record_capture::MicrophoneSource::SystemDefault,
        system_audio,
        keys,
        monitor,
        monitor_id,
        window,
        region,
        None,
        RecordedStartSettings::default(),
        None,
        false,
        project_dir,
        out_dir,
        project_path,
        log_path,
        configured_passive_input_capture(),
        backend,
    )
}

/// Normalize a legacy macOS source that still embeds system audio.
/// Current Core Audio capture writes `system.wav` beside a video-only source;
/// this best-effort compatibility path preserves the separate-`a_system` contract.
#[cfg(target_os = "macos")]
fn split_mac_system_audio(source_mp4: &Path) -> Result<(), CutError> {
    use std::process::Command;
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    let mut command = Command::new(&ffprobe);
    command.args([
        "-v",
        "error",
        "-select_streams",
        "a",
        "-show_entries",
        "stream=index",
        "-of",
        "csv=p=0",
    ]);
    cut_media::ffmpeg::push_ffprobe_literal_input(&mut command, source_mp4);
    let has_audio = crate::dispatch::run_bounded_foreground_command(
        &mut command,
        "probe screen-record system audio",
    )
    .map(|o| o.stdout.iter().any(u8::is_ascii_digit))
    .unwrap_or(false);
    if !has_audio {
        return Ok(()); // no muxed desktop audio — leave the recording as video + mic
    }
    let dir = source_mp4.parent().unwrap_or_else(|| Path::new("."));
    let system_wav = dir.join("system.wav");
    // 1) system.wav source: the recorder's SCStream `Audio` output handler now writes the
    //    AUTHORITATIVE 48 kHz system.wav directly from PCM. Only fall back to extracting
    //    the muxed desktop audio here if that file is absent (older engine / no handler output) —
    //    extracting unconditionally would CLOBBER the handler's file with the muxed copy.
    if !system_wav.is_file() {
        let mut command = Command::new(&ffmpeg);
        command.args(["-hide_banner", "-loglevel", "error", "-y"]);
        cut_media::ffmpeg::push_ffmpeg_literal_input(&mut command, source_mp4)?;
        command
            .args(["-map", "0:a:0", "-ac", "2", "-ar", "48000"])
            .arg(&system_wav);
        let _ = crate::dispatch::run_bounded_foreground_command(
            &mut command,
            "extract screen-record system audio",
        );
    }
    // 2) strip source.mp4 → VIDEO-ONLY (fast remux, no re-encode) via a temp file then rename.
    let tmp = dir.join("source.video.mp4");
    let mut command = Command::new(&ffmpeg);
    command.args(["-hide_banner", "-loglevel", "error", "-y"]);
    cut_media::ffmpeg::push_ffmpeg_literal_input(&mut command, source_mp4)?;
    command
        .args(["-map", "0:v:0", "-c", "copy", "-an"])
        .arg(&tmp);
    let stripped = crate::dispatch::run_bounded_foreground_command(
        &mut command,
        "strip screen-record system audio",
    );
    if matches!(stripped, Ok(output) if output.status.success()) && tmp.is_file() {
        let _ = std::fs::rename(&tmp, source_mp4);
    }
    Ok(())
}

/// The per-OS ffmpeg loopback source for DESKTOP/SYSTEM audio (the game-recording
/// 2nd track). Returns `(format, input)` for `ffmpeg -f <format> -i <input>`.
///
/// PulseAudio-compatible hosts expose the default sink monitor as
/// `@DEFAULT_MONITOR@`; this is distinct from the default microphone source.
#[cfg(all(not(windows), not(target_os = "linux")))] // Windows/Linux use native loopback capture.
fn system_audio_source() -> (&'static str, &'static str) {
    #[cfg(target_os = "macos")]
    {
        // Superseded on the recording path: macOS captures desktop/system audio
        // INSIDE the ScreenCaptureKit stream (see `split_mac_system_audio`), so `start_capture`
        // skips this parallel ffmpeg path on Mac. avfoundation `:default` is the MIC, not system
        // audio — kept only as the last-resort source for the (ignored) loopback unit test.
        ("avfoundation", ":default")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        ("pulse", "@DEFAULT_MONITOR@")
    }
}

#[cfg(all(test, not(windows), unix))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SystemAudioStopStrategy {
    Sigint(i32),
    Kill,
}

#[cfg(all(test, not(windows), unix))]
fn system_audio_stop_strategy(pid: u32) -> SystemAudioStopStrategy {
    match i32::try_from(pid) {
        Ok(pid) => SystemAudioStopStrategy::Sigint(pid),
        Err(_) => SystemAudioStopStrategy::Kill,
    }
}

/// Capture DESKTOP/SYSTEM audio for `duration_ms` to `out` as a 48 kHz stereo WAV via
/// ffmpeg's per-OS loopback ([`system_audio_source`]). This is the recording's SYSTEM track
/// (the game/app sound); the MIC stays the recorder's own synced track, so polish can place
/// them as two independently mixable Cut audio tracks. Duration-bounded (the Record UI path).
#[cfg(all(not(windows), not(target_os = "linux")))] // Windows/Linux use native loopback capture.
pub fn capture_system_audio(out: &Path, duration_ms: u64) -> Result<(), CutError> {
    align_ffmpeg_env();
    let (fmt, input) = system_audio_source();
    let dur = format!("{:.3}", duration_ms as f64 / 1000.0);
    // Use the RESOLVED ffmpeg, not a bare "ffmpeg": on Windows/macOS ffmpeg isn't on
    // PATH (it's in the app-data tools dir), so a bare spawn can fail before
    // capture produces a finalized system-audio file.
    let mut command = std::process::Command::new(cut_media::toolpath::ffmpeg());
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            fmt,
            "-i",
            input,
            "-t",
            &dur,
            "-ac",
            "2",
            "-ar",
            "48000",
            "-y",
        ])
        .arg(out);
    let status = crate::dispatch::run_bounded_foreground_command(
        &mut command,
        "capture screen-record system audio",
    )?
    .status;
    if !status.success() {
        return Err(CutError::new(
            error_codes::IO,
            "system-audio capture failed",
            "the system audio could not be recorded on this computer",
        )
        .with_suggested_action(
            "Check system audio permissions and the audio device, then start a new recording.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
