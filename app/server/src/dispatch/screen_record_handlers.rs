use super::*;
use crate::screen_record::{clip_markers as take_markers, paused_take_guard};
use std::io::Read;
use std::time::Duration;
use tokio::time::{sleep_until, Instant};
mod camera_foundation;
mod landing;
mod stop_files;
mod stop_job;
mod stop_log;
mod stop_outcome;
use stop_files::{
    capture_marker_duration, capture_started_unix_ms, local_regular_file_nonempty, unix_ms_now,
};
pub(super) use stop_job::screen_record_stop;
#[derive(serde::Deserialize)]
#[allow(dead_code)] // `rationale` is operator metadata only.
struct StopArgs {
    capture_id: String,
    #[serde(default)]
    autoedit: bool,
    #[serde(default)]
    mux_raw: bool,
    raw_path: Option<String>,
    rationale: Option<String>,
    reason: Option<String>,
}
// ---------------------------------------------------------------------------
// screen_record.* — integrated Cut recorder orchestration. Low-level recorder
// calls live in screen_record.rs; polish/export orchestration lives here because
// it needs the verb dispatcher.
// ---------------------------------------------------------------------------
/// screen_record.stop{capture_id, autoedit?, rationale?} — finalize a capture
/// started by `screen_record.start` and surface its artifacts.
///
/// "stop" ACTUALLY STOPS the capture. It first calls
/// `screen_record::stop_capture(capture_id)` to set the running capture's external
/// stop flag — for an OPEN-ENDED capture this is what ends the recording (the
/// backend's poll loop sees the flag and finalizes the mp4 + EventTrack). It then
/// polls for the finalized `project.json` or a typed terminal capture failure and
/// reads it. (If cutd restarted mid-capture the in-memory flag is gone — the file
/// poll still recovers a capture that finalized on its own deadline.) Pipeline:
///   1. resolve `<cutproj>/cache/screen_record/<capture_id>/`; missing → NOT_FOUND.
///   1b. SIGNAL stop (`stop_capture`) so an open-ended capture ends now.
///   2. read the local `.capture.json` only for `duration_ms`; the project is
///      always the exact local `<capture>/project.json`.
///   3. POLL for a non-empty local `project.json` and the capture worker to
///      release its reservation, or for a recorder-written terminal failure.
///      Check every 300ms within the existing finalization budget (two capture
///      spans plus 15s, at least 45s and at most 15min).
///   4. parse the RecordingProject → extract `source_video`, `audio?`, and the
///      embedded `events` EventTrack; write the events object to
///      `<dir>/events.json` (pretty) so it feeds the existing
///      `screen_record.autoedit {track}` verb.
///   5. if `autoedit:true`, chain `screen_record.autoedit {track: <events.json>}`
///      and include its produced `plan` path.
///   5b. RAW MODE: if `mux_raw:true`, fold the finished capture's
///      streams (video + mic + system) into ONE standalone export file via
///      `screen_record::mux_raw_sources` and return its path — with NO autoedit and
///      NO polish (the Record panel's "Raw capture" mode: just the recording, as
///      captured). Independent of (and composable with, though the UI doesn't) the
///      `autoedit` chain.
///
/// Returns: `{capture_id, project, source, audio, events, scene_receipt?, plan?, clicks,
/// cursor_samples, cursor_correlation, raw_path?, raw_has_mic, raw_has_system}` — `clicks`/`cursor_samples`
/// are the lengths of the events arrays; the `raw_*` fields are populated only when
/// `mux_raw:true`. Requires an open project. Errors: NO_PROJECT; NOT_FOUND if the
/// capture dir or marker is absent; a CutError if the capture never finalized, the
/// project JSON is malformed, or (raw mode) the ffmpeg combine fails.
async fn screen_record_stop_complete(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    const MAX_RECORDING_PROJECT_JSON_BYTES: u64 = 4 * 1024 * 1024;
    let a: StopArgs = parse_args(args)?;
    let app_exit = stop_outcome::app_exit(a.reason.as_deref())?;
    let (_project, _edl, dir, _at) = snapshot(state).await?;
    crate::screen_record::recovery::validate_capture_id(&a.capture_id)?;
    // 1. Resolve the capture dir through the local component-safe anchor.
    let out_dir = crate::screen_record::existing_capture_dir(&dir, &a.capture_id)?;
    let Some(out_dir) = out_dir else {
        return Err(CutError::new(
            error_codes::NOT_FOUND,
            format!("no such capture '{}'", a.capture_id),
            "the capture_id does not name a capture dir under <project>/cache/screen_record/",
        )
        .with_suggested_action("pass a capture_id returned by screen_record.start"));
    };
    // SIGNAL the running capture to stop EARLY before we wait for publication.
    // For an OPEN-ENDED capture this is what actually ends the recording
    // (the backend's poll loop sees the flag and finalizes); for a duration-bounded
    // one it just ends it a touch sooner. Returns false (and is a no-op) if cutd
    // restarted and lost the in-memory flag — the file poll below still recovers a
    // capture that finalized on its own deadline.
    let _signalled = crate::screen_record::stop_capture(&a.capture_id);
    // 2. Legacy markers may name a project_path, but marker metadata never
    // selects a file to read. The capture-owned local project name is fixed.
    let marker = crate::screen_record::capture_file(&dir, &a.capture_id, ".capture.json")?;
    let marker_duration = capture_marker_duration(&marker, &a.capture_id)?;
    let project_path = crate::screen_record::capture_file(&dir, &a.capture_id, "project.json")?;
    // 3. Wait for project.json and for the worker to finish publishing. Use a
    // work-based budget for checkpoint transcodes and audio teardown.
    let finalization_budget = crate::screen_record::finalization_budget::finalization_wait_budget(
        marker_duration,
        capture_started_unix_ms(&out_dir),
        unix_ms_now(),
    );
    let poll_interval = Duration::from_millis(300);
    let deadline = Instant::now() + Duration::from_millis(finalization_budget.wait_ms);
    let (active, project_ready) = loop {
        // The worker publishes the Complete receipt after project.json and
        // releases this reservation only after its final journal write.
        let active = crate::screen_record::is_capture_active(&a.capture_id);
        let project_ready = local_regular_file_nonempty(&project_path, &a.capture_id)?;
        if project_ready && !active {
            break (active, project_ready);
        }
        if !project_ready {
            if let Some(error) =
                crate::screen_record::capture_terminal_failure(&dir, &a.capture_id)?
            {
                return Err(crate::screen_record::record_err(error));
            }
        }
        let now = Instant::now();
        if now >= deadline {
            break (active, project_ready);
        }
        sleep_until((now + poll_interval).min(deadline)).await;
    };
    if active || !project_ready {
        if active && project_ready {
            if let Some(error) = paused_take_guard::stop_publication_timeout(&out_dir) {
                return Err(error);
            }
        }
        // A project log can contain native text or local paths. Report only a
        // Cut-owned sentence while the capture is still saving.
        let log_tail = stop_log::diagnostic(&out_dir);
        if active {
            // The worker owns the take and is still writing it.
            return Err(stop_outcome::still_saving(
                &a.capture_id,
                finalization_budget.wait_ms,
                log_tail,
            ));
        }
        return Err(stop_timeout_error());
    }
    paused_take_guard::check_stop_completion(&out_dir)?;
    // 4. Parse the RecordingProject; pull source_video, audio, and the events track.
    let project_file = open_recording_project(&project_path)?;
    let proj_bytes = read_recording_project(project_file, MAX_RECORDING_PROJECT_JSON_BYTES)?;
    if proj_bytes.len() as u64 > MAX_RECORDING_PROJECT_JSON_BYTES {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!(
                "capture project.json is too large: {} bytes (limit: {} bytes)",
                proj_bytes.len(),
                MAX_RECORDING_PROJECT_JSON_BYTES
            ),
            "The recording information exceeds its safety limit.",
        )
        .with_suggested_action(
            "discard the capture or regenerate it; screen_record.stop only accepts bounded RecordingProject metadata",
        ));
    }
    let proj: Value = serde_json::from_slice(&proj_bytes).map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "The saved recording information is damaged.",
            "Cut could not read its format.",
        )
        .with_suggested_action(
            "Keep the recording folder and restore the matching information from backup, or make a new recording.",
        )
    })?;
    if !proj.is_object() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "capture project.json must be an object",
            "The recording information is damaged.",
        )
        .with_suggested_action(
            "regenerate the capture; screen_record.stop expects a RecordingProject object with source_video and events",
        ));
    }
    // Cadence evidence is optional and versioned. A legacy project has no
    // such field; malformed or unknown evidence stays absent rather than being
    // inferred from the legacy f32 settings timebase.
    let cadence = proj
        .get("capture_cadence")
        .cloned()
        .and_then(|value| serde_json::from_value::<record_core::CaptureCadence>(value).ok())
        .filter(|cadence| cadence.schema == record_core::CAPTURE_CADENCE_SCHEMA);
    // Output quality is absent for unsupported/legacy backends. Recheck its
    // dimensions and H.264 container facts against the persisted final-source
    // verifier record before returning them to a client.
    let source_facts = proj
        .get("capture_source_facts")
        .cloned()
        .and_then(|value| serde_json::from_value::<record_core::CaptureSourceFacts>(value).ok())
        .filter(|facts| facts.schema == record_core::CAPTURE_SOURCE_FACTS_SCHEMA);
    let quality = proj
        .get("capture_quality")
        .cloned()
        .and_then(|value| {
            serde_json::from_value::<record_core::CaptureQualityResolution>(value).ok()
        })
        .filter(|quality| {
            source_facts
                .as_ref()
                .is_some_and(|facts| quality.matches_verified_source(facts))
        });
    let source_video_raw = proj
        .get("source_video")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CutError::new(
                error_codes::INVALID_ARGS,
                "capture project.json is missing source_video",
                "screen_record.stop requires a non-empty RecordingProject.source_video",
            )
            .with_suggested_action("discard the incomplete capture or retry recording")
        })?;
    let webcam_video_raw = proj
        .get("webcam_video")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let camera_artifact = proj
        .get("camera_artifact")
        .cloned()
        .map(serde_json::from_value::<record_core::CameraArtifact>)
        .transpose()
        .map_err(|_| {
            CutError::new(
                error_codes::INVALID_ARGS,
                "capture project.json camera_artifact is invalid",
                "The camera information is damaged.",
            )
            .with_suggested_action(
                "discard the incomplete camera artifact or retry recording before requesting screen_record.stop",
            )
        })?;
    let audio = proj.get("audio").and_then(|v| v.as_str()).map(String::from);
    // Physical Stop was signaled above. Drain accepted metadata before any
    // artifact or take-marker reader can observe an incomplete Studio prefix.
    crate::screen_record::drain_studio_changes(state).await?;
    let artifacts = crate::screen_record::resolve_stop_artifacts(
        &out_dir,
        source_video_raw,
        camera_artifact,
        webcam_video_raw,
        audio.as_deref(),
    )?;
    // Keep an interrupted or invalid take's pending note until its artifacts
    // have passed the same checks as a completed live take.
    crate::screen_record::pending_recordings::after_stop_saved(&a.capture_id, app_exit);
    let source_video = artifacts.source_video.display().to_string();
    let webcam = artifacts.webcam.clone();
    let camera_artifact = artifacts.camera.as_ref().map(|camera| &camera.artifact);
    let events = proj.get("events").cloned().unwrap_or(Value::Null);
    // Count clicks/cursor samples straight off the parsed arrays (lengths, not data).
    let clicks = events
        .get("clicks")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    let cursor_samples = events
        .get("cursor")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    // New captures preserve how their click positions were obtained. Older project
    // files cannot prove that provenance, so report it as unavailable rather than
    // inferring exactness from coordinates alone.
    let cursor_correlation = events
        .get("cursor_correlation")
        .cloned()
        .unwrap_or_else(|| {
            json!({
                "source": "legacy_unknown",
                "state": "unavailable",
                "exact_clicks": 0,
                "approximate_clicks": 0,
                "unavailable_clicks": clicks,
                "detail": "capture predates cursor-coordinate provenance"
            })
        });

    // Write the events object to its own file so it feeds screen_record.autoedit.
    let events_path = crate::screen_record::capture_file(&dir, &a.capture_id, "events.json")?;
    write_events_file(
        &events_path,
        &serde_json::to_vec_pretty(&events).unwrap_or_default(),
    )?;
    let events_path_s = events_path.display().to_string();

    let mic_stream = artifacts
        .mic
        .as_ref()
        .map(|path| path.display().to_string());
    let system_stream = artifacts
        .system
        .as_ref()
        .map(|path| path.display().to_string());
    let system_timing = artifacts.system_timing.clone();
    let studio_events = artifacts.studio_events.clone();
    // Public scenes are optional for legacy captures. When present, do not
    // surface or forward the receipt until its projection and both committed
    // source/project byte hashes have been revalidated after reopen.
    let receipt = crate::screen_record::completed_receipt_for_stop(&dir, &a.capture_id, &out_dir)?;
    let missing_camera = receipt
        .as_ref()
        .and_then(|receipt| receipt.missing_presenter_camera(artifacts.camera.as_ref()));
    let scene_receipt = receipt.map(|receipt| receipt.path.display().to_string());
    let microphone = crate::screen_record::microphone::capture_outcome_projection(&out_dir);
    let raw_streams = json!({
        "screen": source_video.clone(),
        "camera": webcam.clone(),
        "mic": mic_stream.clone(),
        "system": system_stream.clone(),
        "system_timing": system_timing,
        "studio_events": studio_events.clone(),
    });

    // 5b. RAW MODE: fold the captured streams into ONE standalone raw.mp4 (video +
    //     mic + system, no autoedit/polish). Independent of the autoedit chain below
    //     — the Record panel's "Raw capture" mode calls stop{autoedit:false,
    //     mux_raw:true} so NOTHING is auto-edited or auto-placed; the UI surfaces the
    //     file and offers to import it as-is. The mic/system WAVs sit beside the
    //     source.mp4 in the capture dir (same names polish resolves: mic.wav /
    //     system.wav).
    let mut raw_path: Option<String> = None;
    let mut raw_has_mic = false;
    let mut raw_has_system = false;
    let mut raw_link_note = None;
    if a.mux_raw {
        let inputs = artifacts.raw_mux_inputs(&out_dir)?;
        let raw_out = fence_output_path(
            &dir,
            a.raw_path.as_deref(),
            "exports/raw_recording.mp4",
            OutputPathPolicy::MP4,
        )
        .map_err(stop_outcome::take_kept_in_project)?;
        crate::screen_record::mux_raw_sources(
            &inputs.source_video,
            inputs.mic.as_deref(),
            inputs.system.as_deref(),
            inputs.system_offset_ms,
            &raw_out,
        )
        .map_err(stop_outcome::take_kept_in_project)?;
        raw_has_mic = inputs.mic.is_some();
        raw_has_system = inputs.system.is_some();
        raw_link_note = take_markers::link_raw_take(&out_dir, &a.capture_id, &raw_out);
        crate::screen_record::record_saved_raw(state, &dir, &raw_out)?;
        raw_path = Some(raw_out.display().to_string());
    }

    // 5. Optional chain into autoedit → produce the EditPlan from the events track.
    let mut plan: Option<Value> = None;
    let mut notes = stop_files::capture_notes(&out_dir);
    notes.extend(raw_link_note);
    let presenter_camera_missing = missing_camera.is_some();
    if let Some(error) = missing_camera {
        // Preserve the confirmed raw result, but never invent a screen-only
        // edit or report a plan when the requested Presenter edit is impossible.
        if a.autoedit && raw_path.is_none() {
            return Err(error);
        }
        notes.insert(0, error.message);
    } else if a.autoedit {
        let ae_args = crate::screen_record::autoedit_args_for_capture(
            events_path_s,
            &proj,
            webcam.as_deref(),
            studio_events.as_deref(),
            scene_receipt.as_deref(),
        )?;
        let ae = Box::pin(dispatch(
            state,
            "screen_record.autoedit",
            ae_args,
            actor.clone(),
        ))
        .await;
        if !ae.ok {
            return Ok(ae);
        }
        plan = ae.result.as_ref().and_then(|r| r.get("plan").cloned());
    }

    notes.extend(
        crate::screen_record::system_audio::saved_signal_note(
            artifacts.system.as_deref(),
            a.mux_raw && !raw_has_system,
        )
        .await,
    );
    Ok(VerbResult::ok(json!({
        "capture_id": a.capture_id,
        "presenter_camera_missing": presenter_camera_missing,
        // What is wrong with a take saved with a problem (empty when exact).
        "notes": notes,
        "held_last_frame_ms": record_recovery::recovery_status(&out_dir).held_last_frame_ms,
        "project": project_path,
        "source": source_video,
        "webcam": webcam,
        "camera_artifact": camera_artifact,
        "cadence": cadence,
        "quality": quality,
        "audio": audio,
        "microphone": microphone,
        "events": events_path,
        "studio_events": studio_events,
        "scene_receipt": scene_receipt,
        "raw_streams": raw_streams,
        "plan": plan,
        "clicks": clicks,
        "cursor_samples": cursor_samples,
        "cursor_correlation": cursor_correlation,
        "input_hook": crate::screen_record::input_hook_startup::project_observation(&proj),
        // RAW MODE: the standalone raw recording (null unless mux_raw:true) + which
        // sound sources it folded in, so the UI can tell the user exactly what was saved.
        "raw_path": raw_path,
        "raw_has_mic": raw_has_mic,
        "raw_has_system": raw_has_system,
    }))
    .with_warnings(stop_files::notes_as_warnings(&notes)))
}

pub(super) fn stop_timeout_error() -> CutError {
    CutError::new(
        error_codes::SIDECAR,
        "The recording did not finish saving in time.",
        "Cut stopped waiting before the recording information was ready.",
    )
    .with_suggested_action(
        "Check Health & Recovery or call screen_record.pending for the unfinished take.",
    )
}

pub(super) fn open_recording_project(
    project_path: &std::path::Path,
) -> Result<std::fs::File, CutError> {
    std::fs::File::open(project_path).map_err(|error| {
        CutError::new(
            error_codes::IO,
            "Cut could not open the saved recording information.",
            stop_files::io_cause(
                "saved recording information",
                error.kind(),
                error.raw_os_error(),
                "opening",
            ),
        )
        .with_suggested_action(
            "Check access to the recording folder, then call screen_record.stop again.",
        )
    })
}

pub(super) fn read_recording_project(
    project_file: std::fs::File,
    max_bytes: u64,
) -> Result<Vec<u8>, CutError> {
    let mut proj_bytes = Vec::new();
    project_file
        .take(max_bytes + 1)
        .read_to_end(&mut proj_bytes)
        .map_err(|error| {
            CutError::new(
                error_codes::IO,
                "Cut opened the recording information but could not read it completely.",
                stop_files::io_cause(
                    "saved recording information",
                    error.kind(),
                    error.raw_os_error(),
                    "reading",
                ),
            )
            .with_suggested_action(
                "Check access to the recording folder, then call screen_record.stop again.",
            )
        })?;
    Ok(proj_bytes)
}

pub(super) fn write_events_file(
    events_path: &std::path::Path,
    bytes: &[u8],
) -> Result<(), CutError> {
    record_recovery::replace_synced(events_path, bytes).map_err(|error| {
        CutError::new(
            error_codes::IO,
            "The recording events could not be saved.",
            stop_files::io_cause(
                "recording events",
                error.kind(),
                error.raw_os_error(),
                "writing",
            ),
        )
        .with_suggested_action(
            "Check access and available space, then try screen_record.stop again.",
        )
    })
}

pub(super) fn screen_record_polish_subverb_error(step: &str, res: &VerbResult) -> Option<CutError> {
    if res.ok {
        return None;
    }
    let sentence = match step {
        "system audio track creation" => "system audio track creation failed",
        "system audio insert" => "system audio insert failed",
        _ => "Cut could not add this recording to the timeline.",
    };
    let mut error = res.error.clone().unwrap_or_else(|| {
        CutError::new(
            error_codes::JOB_FAILED,
            sentence,
            "Cut received no error details while adding the recording.",
        )
        .with_suggested_action(
            "Retry the recording edit after checking the project and recording files.",
        )
    });
    let (cause, action) = match (error.message.as_str(), error.cause.as_str()) {
        ("track kind mismatch", "audio cannot be inserted on a video track") => (
            "track kind mismatch; audio cannot be inserted on a video track. The destination track accepts video.",
            "Choose an audio track and try again.",
        ),
        _ if res.error.is_none() => (
            "Cut received no error details while adding the recording.",
            "Retry the recording edit after checking the project and recording files.",
        ),
        _ => match error.code.as_str() {
            error_codes::GUARDRAIL => (
                "A timeline guardrail prevented adding the recording.",
                "Unlock the destination track or check timeline limits, then retry the recording edit.",
            ),
            error_codes::NOT_FOUND => (
                "A required project track or imported recording asset was not found.",
                "Check the project tracks and recording files, then retry the recording edit.",
            ),
            error_codes::CONFLICT => (
                "The current timeline state conflicted with adding this recording.",
                "Check the project timeline and retry the recording edit.",
            ),
            _ => (
                "The timeline step could not finish adding this recording.",
                "Retry the recording edit after checking the project and recording files.",
            ),
        },
    };
    error.cause = cause.into();
    error.message = sentence.into();
    error.suggested_action = Some(action.into());
    Some(error)
}

/// screen_record.polish{source, plan, track?, at_ms?, rationale?} bakes the
/// recorder's polished MP4 (source + EditPlan → zoom/
/// speed/cursor polish) and drop it onto the timeline. It wraps the work in an
/// auto-checkpoint and lands the whole recording as ONE replayable history step.
///
/// Pipeline:
///   1. CONTENT-ADDRESSED BAKE (the matte pattern): key = `hash_file(source) +
///      "_" + <16-hex of the plan bytes>`; baked mp4 =
///      `<cutproj>/cache/screen_record/<key>.mp4`. If it exists → `cached:true`,
///      skip; else render through the integrated recorder crates (bake-on-demand).
///   2. `landing`: register the baked file, the camera video and the system
///      sound in Assets without placing them and wait for their probes; then
///      stage the screen clip (a first import becomes the timeline; otherwise
///      `track` (default `"v1"`, created when absent) at `at_ms` (default 0)),
///      its clip markers, the camera, the take link and the system sound, and
///      commit them as one `edit.insert` record named "Recording added".
///
/// Returns: `{clip_id, asset_id, baked: <path>, cached: bool, ...}`. Requires an
/// open project. Errors: NOT_FOUND / FFMPEG from the bake; a failed landing
/// commits no timeline change and says where the recording's files are.
pub(super) async fn screen_record_polish(
    state: &AppState,
    args: Value,
    actor: Actor,
) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)] // rationale rides into the auto-checkpoint note
    struct Args {
        source: String,
        plan: String,
        track: Option<String>,
        at_ms: Option<u64>,
        rationale: Option<String>,
        // Skip the slow zoom/cursor re-render — stream-copy the raw capture (+
        // mux the mic) for a fast "stop → editable clip". The plan is still required
        // (kept for cache-keying + a later real polish) but is NOT applied on this path.
        raw: Option<bool>,
        camera: Option<String>,
    }
    let a: Args = parse_args(args)?;
    {
        let project = state.project.read().await;
        crate::request_control::origin::ensure_current_origin(project.as_ref())?;
    }
    let (project, _edl, dir, _at) = snapshot(state).await?;

    let source = crate::screen_record::plain_existing_file_under_project(
        &dir,
        &a.source,
        "recording source",
        "pass the source path returned by screen_record.stop",
    )?;

    // 1. Content-addressed bake (source content + plan bytes → one cache slot).
    let cache = crate::screen_record::screen_record_cache_dir(&dir)?;
    let src_hash = cut_core::hash_file(&source).map_err(|error| {
        CutError::new(
            &error.code,
            "Could not read the recording source.",
            "The recording source could not be read.",
        )
        .with_suggested_action(
            error
                .suggested_action
                .unwrap_or_else(|| "Check access to the recording, then try again.".into()),
        )
    })?;
    let plan_path = resolve_existing_project_file(
        &dir,
        &a.plan,
        "EditPlan",
        "run screen_record.autoedit first and pass the returned plan path",
    )?;
    // The capture records the MIC to a SEPARATE `mic.wav` beside the
    // video `source.mp4` (WGC/ScreenCaptureKit capture video only). The bake MUST mux
    // it back in, or the polished clip is silent — which is exactly what shipped
    // ("replay has no audio track"). Find the mic WAV next to the source and pass it
    // to the render's audio arg. (System/desktop audio = `system.wav` is a separate
    // second-track feature; the mic is the must-have voice track.)
    let source_dir = source.parent().ok_or_else(|| {
        CutError::new(
            error_codes::IO,
            "recording source has no parent directory",
            "the recording source has no parent folder",
        )
        .with_suggested_action("Restore the recording source inside the project, then call screen_record.polish again.")
    })?;
    // CameraArtifact@1 is discovered only beside this already-contained screen
    // source. It remains absent for legacy/screen-only recordings, so this does
    // not alter the existing unavailable-camera behavior.
    let camera_artifact = crate::screen_record::camera_artifact_for_capture(source_dir)?;
    // hash_file returns "sha256:<hex>"; ':' is fine in a filename on every target
    // we ship, but keep the key tidy by replacing it. The `av`/`v` tag keeps a
    // prior video-only bake from being reused now that audio is muxed.
    // raw:true → fast stream-copy (no re-render). Separate cache tag so a raw
    // bake is never served where a polished one was asked for, and vice-versa.
    let raw = a.raw.unwrap_or(false);
    let camera_cuts = if camera_artifact.is_none() {
        Default::default()
    } else {
        crate::screen_record::paused_take_guard::verified_live_layout_cuts(source_dir, &source)?
    };
    let camera_only_tail = camera_cuts.cuts.iter().any(|cut| {
        cut.screen_end.is_some()
            && cut.camera_presentation
                == Some(record_recovery::RecordedCameraPresentation::Separate)
    });
    let sound = crate::screen_record::paused_take_guard::completed_bake_sound(
        source_dir,
        &source,
        camera_only_tail,
    )?;
    let audio = sound.mic.as_deref();
    let (admitted_plan, plan_path, camera_look, separate, camera_note) =
        crate::screen_record::camera_look::prepare(
            &dir,
            &project,
            &cache,
            plan_path,
            raw,
            crate::screen_record::camera_look::CameraInputs {
                mode: a.camera.as_deref(),
                artifact: camera_artifact
                    .as_ref()
                    .map(|c| (&c.artifact, c.video_path.as_path())),
                cuts: &camera_cuts,
            },
        )?;
    let plan_tag = crate::screen_record::plan_cache_tag(&plan_path)?;
    let av_tag = match (raw, audio.is_some()) {
        (true, true) => "raw_av",
        (true, false) => "raw_v",
        (false, true) => "av",
        (false, false) => "v",
    };
    use crate::screen_record::{polish_job, render_cleanup as rc};
    let key = format!("{}_{plan_tag}_{av_tag}", src_hash.replace(':', "_"));
    let (polish_take_id, baked) = rc::polish_destination(&dir, &cache, source_dir, &key, raw)?;
    let baked_s = baked.display().to_string();
    let cached = crate::screen_record::cache_output::reusable_bake(&baked)?;
    // The bake is a visible `screen_record_polish` job bound to this project; it ends when placed.
    let input = polish_job::BakeInput {
        cached,
        raw,
        source: source.clone(),
        baked: baked.clone(),
        audio: audio.map(std::path::Path::to_path_buf),
        plan: admitted_plan,
    };
    let polish = polish_job::bake(state, &project.name, polish_job::bake_work(input)).await?;
    if let Some(reply) = polish_job::waiting_elsewhere(state, &dir, &source, &baked_s).await {
        polish.placed(Ok(reply.clone())).await;
        return Ok(VerbResult::ok(reply));
    }
    let (cm_n, cm_note) = take_markers::for_polish(source_dir, &source, &baked, &plan_path, raw);

    // Auto-checkpoint: "Restore this point" goes back to before the recording.
    let cp = Box::pin(dispatch(
        state,
        "project.checkpoint",
        json!({"name": "before-screen-record-polish", "rationale": "auto: before screen_record.polish"}),
        actor.clone(),
    ))
    .await;
    if !cp.ok {
        let mut cp = cp;
        if let Some(error) = &mut cp.error {
            if error.code == error_codes::IO {
                error.message =
                    "Could not save the checkpoint before polishing the recording.".into();
                error.cause = "The project checkpoint could not be saved.".into();
            } else if error.message == "The project data or request could not be read" {
                error.cause = "The project checkpoint data could not be read.".into();
            }
        }
        return Ok(cp);
    }

    // 2. Register and probe the files, then land the whole recording (screen,
    //    sound, clip markers, camera, take link, system sound) as ONE history
    //    step under the project write lock: see `landing`.
    let landed = landing::land(
        state,
        &actor,
        &dir,
        landing::LandingInput {
            source: &source,
            baked: &baked,
            plan_path: &plan_path,
            raw,
            track: a.track.clone(),
            at_ms: a.at_ms.unwrap_or(0),
            rationale: a.rationale.clone(),
            camera: camera_artifact
                .as_ref()
                .map(|camera| (camera.video_path.as_path(), &camera.artifact)),
            separate,
            camera_only_tail,
            camera_look: camera_look.as_ref(),
            tail_mic: audio.zip(sound.camera_tail_mic),
            system_wav: sound.system.as_deref(),
            system_timing: sound.timing,
        },
    )
    .await;
    let landed = match landed {
        Ok(landed) => landed,
        Err(error) => {
            polish.placed(Err(error.clone())).await;
            return Err(error);
        }
    };
    if !raw {
        rc::remember_polish(&dir, polish_take_id.as_deref(), &source, &baked, cached)?;
    }

    stop_outcome::note_added_to_timeline(&source);
    let reply = json!({
        "placed": true,
        "job_id": polish.job_id,
        "clip_id": landed.clip_id,
        "asset_id": landed.asset_id,
        "camera_look": camera_look,
        "camera_note": camera_note,
        "camera_artifact_id": camera_artifact.as_ref().map(|camera| &camera.artifact.artifact_id),
        "camera_asset_id": landed.camera.asset_id,
        "camera_clip_id": landed.camera.clip_id,
        "camera_track_id": landed.camera.track_id,
        "camera_first_frame_offset_ms": camera_artifact.as_ref().map(|camera| camera.artifact.clock.first_frame_offset_ms),
        "system_clip_id": landed.system_clip_id,
        "system_warnings": landed.system_warnings,
        "format": landed.format,
        "baked": baked,
        "cached": cached,
        "clip_markers_added": cm_n,
        "clip_markers_notice": cm_note,
    });
    polish
        .placed(Ok(
            json!({"clip_id": reply["clip_id"], "baked": reply["baked"]}),
        ))
        .await;
    Ok(VerbResult::ok(reply).with_warnings(take_markers::notice_warnings(&cm_note)))
}
