//! Public `screen_record.start` admission and capture reservation.

use super::start_args::Args;
#[cfg(test)]
use super::start_test_owner::{TestFallbackStartBehavior, TestRegionStartBehavior};
#[cfg(not(test))]
pub(super) struct TestFallbackStartBehavior;
#[cfg(not(test))]
pub(super) struct TestRegionStartBehavior;
use super::*;
use crate::dispatch::{parse_args, snapshot};
use crate::state::AppState;
use cut_core::VerbResult;

pub(crate) async fn screen_record_start_with_actor(
    state: &AppState,
    args: Value,
    actor: cut_core::Actor,
) -> Result<VerbResult, CutError> {
    screen_record_start_inner(state, args, actor, None, None).await
}

pub(super) async fn screen_record_start_inner(
    state: &AppState,
    args: Value,
    actor: cut_core::Actor,
    test_behavior: Option<TestFallbackStartBehavior>,
    test_region: Option<TestRegionStartBehavior>,
) -> Result<VerbResult, CutError> {
    use super::created_project_rollback::{
        refused_fallback_reply, running_take_failure_reply, FallbackProjectTransaction,
        RollbackOutcome,
    };
    let has_region = args.get("region").is_some();
    let has_other_source = ["monitor", "monitor_id", "window"]
        .iter()
        .any(|field| args.get(field).is_some());
    let mut a: Args = parse_args(args).map_err(|error| {
        if has_region {
            super::region_target::invalid_region()
        } else {
            error
        }
    })?;
    super::region_start_admission::validate_selectors(a.region.as_ref(), has_other_source)?;
    if a.region.is_some() && test_region.is_none() {
        super::region_start_admission::ensure_platform()?;
    }
    // Project replacement and native-capture admission share one linearization
    // order. Hold this before selecting the project directory and retain it
    // through reservation/worker/fallback admission, so a switch cannot retarget
    // a capture between snapshot and its native owner becoming visible.
    let _project_transition = state.project_transition.lock().await;
    super::region_start_admission::refuse_while_picker_open()?;
    let prepared_region = a
        .region
        .take()
        .map(super::region_start_admission::prepare_request)
        .transpose()?;
    audio_test_gate::refuse_start_during_audio_test()?;
    let needs_fallback =
        if a.expected_project_identity.is_some() || state.project.read().await.is_some() {
            start_project_identity::admit(state, a.expected_project_identity.as_ref()).await?;
            false
        } else {
            true
        };
    let region_target = if let Some(request) = prepared_region {
        #[cfg(test)]
        let fake_displays = test_region
            .as_ref()
            .map(|behavior| behavior.displays.clone());
        #[cfg(test)]
        let fake_native = fake_displays.is_some();
        Some(
            super::region_start_admission::admit_prepared_with_native(
                state,
                request,
                move || {
                    #[cfg(test)]
                    if let Some(displays) = fake_displays {
                        return Ok(displays);
                    }
                    super::region_geometry_source::fresh_displays()
                },
                move |selection, crop| {
                    #[cfg(test)]
                    if fake_native {
                        return true;
                    }
                    super::region_start_admission::native_selection_is_current(selection, crop)
                },
            )
            .await?,
        )
    } else {
        None
    };
    let finish_pre_creation_err = |error: CutError| -> Result<VerbResult, CutError> {
        if needs_fallback {
            Ok(refused_fallback_reply(error, RollbackOutcome::NotCreated))
        } else {
            Err(error)
        }
    };

    #[cfg(target_os = "linux")]
    let linux_readiness = if a.audio {
        Some(microphone::readiness::MicrophoneReadiness::current_linux().await)
    } else {
        None
    };
    let duration_ms = a.duration_ms;
    let fps = a.fps.unwrap_or(30.0);
    if let Err(error) = validate_capture_settings(duration_ms, fps) {
        return finish_pre_creation_err(error);
    }
    // A completed rehearsal is process-local disposable media, never project
    // material.  Discard it before this ordinary start path creates recovery
    // state or reserves native devices.  A rehearsal still stopping reports a
    // clear conflict instead of racing two capture sessions.
    if let Err(error) = rehearsal::discard_for_recording() {
        return finish_pre_creation_err(error);
    }
    let quality_requested = a.quality.is_some();
    let capture_quality =
        match record_capture::admit_capture_quality(a.quality.clone()).map_err(record_err) {
            Ok(quality) => quality,
            Err(error) => return finish_pre_creation_err(error),
        };
    let cadence = match cadence::from_server_fps(fps) {
        Ok(cadence) => cadence,
        Err(error) => return finish_pre_creation_err(error),
    };
    #[cfg(target_os = "linux")]
    let microphone_source =
        match microphone::source_for_recording_start_linux(a.audio, linux_readiness) {
            Ok(source) => source,
            Err(error) => return finish_pre_creation_err(error),
        };
    #[cfg(not(target_os = "linux"))]
    let microphone_source = match microphone::source_for_recording_start(a.audio) {
        Ok(source) => source,
        Err(error) => return finish_pre_creation_err(error),
    };
    #[cfg(test)]
    if let Some(behavior) = test_region {
        (behavior.capture_result)(region_target.as_ref(), &a)?;
        return super::start_test_owner::run(
            state,
            actor,
            needs_fallback,
            duration_ms,
            cadence,
            TestFallbackStartBehavior {
                capture_result: Box::new(|_, _| Ok(())),
            },
        )
        .await;
    }
    let recorder_doctor = doctor();
    #[cfg(not(test))]
    let _ = test_behavior;
    #[cfg(test)]
    if let Some(custom_capture) = test_behavior {
        return super::start_test_owner::run(
            state,
            actor,
            needs_fallback,
            duration_ms,
            cadence,
            custom_capture,
        )
        .await;
    }

    if let Err(error) = start_readiness::ensure_start_ready(&recorder_doctor.cards, a.keys) {
        return finish_pre_creation_err(error);
    }
    let monitor_target = match region_target
        .as_ref()
        .map(|target| {
            Ok(monitor_start_admission::Target {
                legacy_index: None,
                exact_id: Some(target.monitor_id.clone()),
            })
        })
        .unwrap_or_else(|| {
            monitor_start_admission::admit(
                a.monitor,
                a.monitor_id.as_deref(),
                a.window.is_some(),
                &recorder_doctor.monitors,
            )
        }) {
        Ok(target) => target,
        Err(error) => return finish_pre_creation_err(error),
    };
    if let Err(error) = monitor_start_admission::admit_window(
        a.window.as_deref(),
        recorder_doctor.window_capture_supported,
        &recorder_doctor.windows,
    ) {
        return finish_pre_creation_err(error);
    }
    let pause_enabled = match recording_controls::admit_public_start(
        a.pause,
        fps,
        quality_requested,
        a.keys,
        &monitor_target,
        a.window.is_some(),
        a.camera_id.is_some(),
        a.scenes.is_some(),
    ) {
        Ok(enabled) => enabled,
        Err(error) => return finish_pre_creation_err(error),
    };
    if let Some(camera_id) = a.camera_id.as_deref() {
        if let Err(error) = camera_public::admit_selected(camera_id) {
            return finish_pre_creation_err(error);
        }
    }
    let recording_scene_camera_admitted = a.camera_id.is_some();
    let recording_scene_snapshot =
        match recording_scenes::admit_start_config(a.scenes, recording_scene_camera_admitted)
            .map(Some)
        {
            Ok(snapshot) => snapshot,
            Err(error) => return finish_pre_creation_err(error),
        };
    let recording_scene_start = recording_scene_snapshot
        .as_ref()
        .map(recording_scenes::start_projection);

    if let Err(error) = video_encoder_readiness::admit(
        record_capture::VideoEncoderRequest {
            fps,
            monitor: monitor_target.legacy_index,
            monitor_id: monitor_target.exact_id.clone(),
            window: a.window.clone(),
        },
        region_target.as_ref().map(|target| target.crop),
    ) {
        return finish_pre_creation_err(error);
    }

    let mut fallback_tx = if needs_fallback {
        match FallbackProjectTransaction::create(actor) {
            Ok(tx) => Some(tx),
            Err(failure) => return Ok(failure.into_reply()),
        }
    } else {
        None
    };
    let dir = if let Some(tx) = fallback_tx.as_ref() {
        tx.project_dir_path().to_path_buf()
    } else {
        match snapshot(state).await {
            Ok((_project, _edl, dir, _at)) => dir,
            Err(error) => return finish_pre_creation_err(error),
        }
    };

    let capture_id = new_capture_id();
    if let Err(error) = windows_path::ensure_pre_marker_path(&dir, &capture_id) {
        return if let Some(tx) = fallback_tx {
            let outcome = tx.rollback(state).await;
            Ok(refused_fallback_reply(error, outcome))
        } else {
            Err(error)
        };
    }
    // Earlier interrupted captures are prepared in the background; a new
    // recording never waits for that work.
    let recovery_job = match recovery::background::start(state, &dir) {
        Ok(job) => job,
        Err(error) => {
            return if let Some(tx) = fallback_tx {
                let outcome = tx.rollback(state).await;
                Ok(refused_fallback_reply(error, outcome))
            } else {
                Err(error)
            };
        }
    };
    let out_dir = match create_capture_dir(&dir, &capture_id) {
        Ok(out_dir) => {
            if let Some(tx) = fallback_tx.as_mut() {
                tx.note_capture_dir_created(capture_id.clone());
            }
            out_dir
        }
        Err(error) => {
            return if let Some(tx) = fallback_tx {
                let outcome = tx.rollback(state).await;
                Ok(refused_fallback_reply(error, outcome))
            } else {
                Err(error)
            };
        }
    };
    if let Err(error) = recovery::begin(&out_dir, &capture_id, &cadence) {
        return if let Some(tx) = fallback_tx {
            let outcome = tx.rollback(state).await;
            Ok(refused_fallback_reply(error, outcome))
        } else {
            let _ = std::fs::remove_dir_all(&out_dir);
            Err(error)
        };
    }
    let project_path = match capture_file(&dir, &capture_id, "project.json") {
        Ok(path) => path,
        Err(error) => {
            return if let Some(tx) = fallback_tx {
                let outcome = tx.rollback(state).await;
                Ok(refused_fallback_reply(error, outcome))
            } else {
                let _ = std::fs::remove_dir_all(&out_dir);
                Err(error)
            };
        }
    };
    let camera_presentation: record_recovery::RecordedCameraPresentation = a
        .camera_presentation
        .unwrap_or(super::paused_settings::CameraPresentation::Separate)
        .into();
    let marker_body = json!({
        "capture_id": capture_id,
        "pid": std::process::id(),
        "duration_ms": duration_ms,
        "open_ended": duration_ms.is_none(),
        "fps": fps,
        "cadence": cadence,
        "quality": capture_quality,
        "audio": a.audio,
        // Published before any native producer starts. A failed first run
        // ledger can never make this route look like a legacy microphone part.
        "switchable_microphone": pause_enabled,
        "system_audio": a.system_audio,
        "studio": a.studio,
        "keys": a.keys,
        "camera_id": a.camera_id,
        "camera_presentation": camera_presentation,
        "scenes": recording_scene_start.clone(),
        "pause": pause_enabled.then(|| json!({ "mode": "enabled" })),
    });
    if let Err(error) = publish_marker(
        &dir,
        &capture_id,
        &serde_json::to_vec_pretty(&marker_body).unwrap_or_default(),
    ) {
        return if let Some(tx) = fallback_tx {
            let outcome = tx.rollback(state).await;
            Ok(refused_fallback_reply(error, outcome))
        } else {
            let _ = std::fs::remove_dir_all(&out_dir);
            Err(error)
        };
    }

    let record_log = out_dir.join("record.log");
    let screen_source = if let Some(window) = a.window.clone() {
        Some(super::paused_settings::SourceSelection::Window { window })
    } else if region_target.is_none() {
        monitor_target
            .exact_id
            .clone()
            .map(|monitor_id| super::paused_settings::SourceSelection::Display { monitor_id })
    } else {
        None
    };
    let start_settings = RecordedStartSettings {
        screen_source,
        camera_presentation,
        window_title: a
            .window
            .as_deref()
            .and_then(|id| super::doctor_projection::window_title(&recorder_doctor.windows, id)),
    };
    let start_result = start_capture_with_recording_scenes(
        capture_id.clone(),
        duration_ms,
        fps,
        capture_quality,
        a.audio,
        microphone_source,
        a.system_audio,
        a.keys,
        monitor_target.legacy_index,
        monitor_target.exact_id,
        a.window,
        region_target.map(|target| target.crop),
        a.camera_id,
        start_settings,
        recording_scene_snapshot,
        recording_scene_camera_admitted,
        dir.clone(),
        out_dir.clone(),
        project_path.clone(),
        record_log,
    );
    if let Err(error) = start_result {
        return if let Some(tx) = fallback_tx {
            let outcome = tx.rollback(state).await;
            Ok(refused_fallback_reply(error, outcome))
        } else {
            let _ = std::fs::remove_dir_all(&out_dir);
            Err(error)
        };
    }

    let mut payload = json!({
        "capture_id": capture_id,
        "out_dir": out_dir,
        "status": "recording",
        "duration_ms": duration_ms,
        "open_ended": duration_ms.is_none(),
        "cadence": cadence,
        "scenes": recording_scene_start,
        "pause": { "enabled": pause_enabled },
        "studio_events": crate::screen_record_studio::studio_events_path(&out_dir),
        "recovery_scan": recovery::background::started_report(recovery_job),
        "note": if duration_ms.is_none() {
            "OPEN-ENDED capture: runs until screen_record.stop. The platform may show its one-time screen or camera permission prompt on the desktop."
        } else {
            "capture runs up to duration_ms (or until screen_record.stop). The platform may show its one-time screen or camera permission prompt on the desktop."
        },
    });
    if let Some(tx) = fallback_tx {
        let committed = match tx.commit_after_start_success(state).await {
            Ok(committed) => committed,
            Err(error) => return Ok(running_take_failure_reply(error, &capture_id, duration_ms)),
        };
        payload["created_project"] = json!(true);
        payload["project_name"] = json!(committed.name);
        payload["project_identity"] = committed.identity;
    }

    Ok(VerbResult::ok(payload))
}

/// `screen_record.status{capture_id}` — report only the live first-frame
/// admission fact. This reads process-local reservation state and never opens a
/// native source, touches a capture path, or changes capture lifecycle.
fn source_lifecycle_status(
    readiness: record_capture::CaptureReadinessStatus,
    source: record_capture::CaptureSourceLifecycleStatus,
) -> Value {
    use record_capture::{CaptureReadinessState, CaptureSourceLifecycleState};

    match source.state {
        CaptureSourceLifecycleState::SourceLost => {
            return json!({ "state": "source_lost", "reason": source.reason });
        }
        CaptureSourceLifecycleState::Unavailable => {
            return json!({ "state": "unavailable", "reason": source.reason });
        }
        CaptureSourceLifecycleState::Observing => {}
    }

    match readiness.state {
        CaptureReadinessState::AwaitingFirstScreenFrame => json!({
            "state": "awaiting_first_frame",
            "reason": "The admitted native source has not delivered a screen frame yet.",
        }),
        CaptureReadinessState::Ready => json!({
            "state": "active",
            "reason": "The admitted native source delivered a real screen frame.",
        }),
        CaptureReadinessState::TerminalBeforeFirstScreenFrame => json!({
            "state": "terminal",
            "reason": "Capture ended before a source frame arrived; this does not claim source loss.",
        }),
        CaptureReadinessState::TerminalAfterFirstScreenFrame => json!({
            "state": "terminal",
            "reason": "Capture ended after a source frame arrived; Stop is not relabeled as source loss.",
        }),
    }
}

pub(crate) async fn readiness_status_handler(args: Value) -> Result<VerbResult, CutError> {
    #[derive(serde::Deserialize)]
    struct StatusArgs {
        capture_id: Option<String>,
    }

    let args: StatusArgs = parse_args(args)?;
    let capture_id = args
        .capture_id
        .or_else(|| capture_registry::active_capture_snapshot().map(|(id, _, _)| id));
    let Some(capture_id) = capture_id else {
        return Ok(VerbResult::ok(json!({
            "capture_id": null, "ready": false, "terminal": false, "state": "idle",
            "pause": recording_controls::idle_status(), "logical_media_time_ms": 0,
        })));
    };
    recovery::validate_capture_id(&capture_id)?;
    let control = capture_registry::active_capture_control(&capture_id)
        .ok_or_else(recording_controls::no_recording)?;
    let status = control.readiness_status();
    let source_lifecycle = control.source_lifecycle_status();
    let mut pause = recording_controls::status(&capture_id, control.stop_requested());
    let screen_end = pause["settings"]["screen_end"].clone();
    let camera_only = screen_end.is_object();
    let source_lost = !camera_only
        && matches!(
            source_lifecycle.state,
            record_capture::CaptureSourceLifecycleState::SourceLost
        );
    let pause_in_progress = matches!(
        pause["state"].as_str(),
        Some("pausing" | "paused" | "resuming")
    );
    let paused_source_lost = source_lost && pause_in_progress && !control.stop_requested();
    // A source-loss callback revokes readiness itself, but also make the
    // public projection fail closed if status sampling interleaves that native
    // boundary. Automation must never see source_lost alongside ready:true.
    let (ready, terminal, state) = if camera_only && !status.terminal && !control.stop_requested() {
        (true, false, "ready")
    } else if paused_source_lost {
        if pause["reason"].is_null() {
            pause["reason"] = json!("The recording source is unavailable. The take stays paused; Stop saves what was recorded.");
        }
        (false, false, "paused_source_unavailable")
    } else if source_lost {
        let terminal_state = match status.state {
            record_capture::CaptureReadinessState::AwaitingFirstScreenFrame
            | record_capture::CaptureReadinessState::TerminalBeforeFirstScreenFrame => {
                "terminal_before_first_screen_frame"
            }
            record_capture::CaptureReadinessState::Ready
            | record_capture::CaptureReadinessState::TerminalAfterFirstScreenFrame => {
                "terminal_after_first_screen_frame"
            }
        };
        (false, true, terminal_state)
    } else {
        (status.ready, status.terminal, status.state.as_str())
    };
    // A previous source's readiness cannot speak for the staged replacement.
    let ready = ready
        && pause["state"].as_str() != Some("resuming")
        && !pause["resume_refusal"].is_object();
    let audio_meters = control.audio_meters_status(pause_in_progress);
    let controller_placement = control.controller_placement().status();
    if terminal {
        pause = recording_controls::status(&capture_id, true);
    }
    Ok(VerbResult::ok(json!({
        "capture_id": capture_id,
        "ready": ready,
        "terminal": terminal,
        "logical_media_time_ms": pause["logical_media_time_ms"],
        "pause": pause,
        "state": state,
        "first_screen_frame_unix_ms": status.first_screen_frame_unix_ms,
        "since_first_screen_frame_ms": status
            .first_screen_frame_unix_ms
            .map(|first| super::active_capture::unix_ms_now().saturating_sub(first)),
        "audio_meters": audio_meters,
        "camera_notice": control.camera_notice(),
        "input_hook": control.input_hook_startup(),
        "source_lifecycle": if camera_only {
            json!({"state": "screen_ended", "reason": screen_end["detail"]})
        } else {
            source_lifecycle_status(status, source_lifecycle)
        },
        "controller_placement": {
            "state": controller_placement.state.as_str(),
            "reason": controller_placement.reason,
        },
        // After Stop: which part of the take is being saved, so the app can
        // show progress instead of a bare "stopping".
        "saving": saving_progress(&capture_id, control.stop_requested()),
    })))
}

fn saving_progress(capture_id: &str, stop_requested: bool) -> Value {
    let progress = stop_requested
        .then(|| capture_registry::active_capture_project_dir(capture_id))
        .flatten()
        .and_then(|project| {
            super::existing_capture_dir(&project, capture_id)
                .ok()
                .flatten()
        })
        .and_then(|capture| record_recovery::stitch_progress(&capture));
    match progress {
        Some((parts_done, parts_total)) => {
            json!({"parts_done": parts_done, "parts_total": parts_total})
        }
        None => Value::Null,
    }
}

#[cfg(test)]
mod readiness_status_tests {
    use super::*;

    #[tokio::test]
    async fn ordinary_take_status_waits_for_the_backend_before_pause_is_enabled() {
        let _lock = super::capture_test_lock().lock().await;
        let project = tempfile::tempdir().unwrap();
        let capture_id = "cap_pause_status_ordinary";
        let control = CaptureSessionControl::new(None, false, false, false);
        control.enable_pause(false).unwrap();
        let _reservation = capture_registry::reserve_capture_after_preview_release(
            capture_id.to_owned(),
            control,
            Some(project.path().to_path_buf()),
            || Ok(()),
        )
        .unwrap();
        let result = readiness_status_handler(json!({ "capture_id": capture_id }))
            .await
            .unwrap()
            .result
            .unwrap();
        assert_eq!(result["pause"]["enabled"], false);
        assert_eq!(result["pause"]["state"], "idle");
        assert_eq!(
            result["pause"]["reason"],
            "The recording is still starting. Wait for its first frame."
        );
    }

    #[tokio::test]
    async fn status_requires_a_delivered_frame_and_never_admits_a_terminal_capture() {
        let _capture_lock = super::capture_test_lock().lock().await;
        let project_root = tempfile::tempdir().expect("test project root");
        let capture_id = format!("cap_readiness_{}", std::process::id());
        let control = CaptureSessionControl::new(None, true, true, false);
        let readiness = control.readiness();
        let reservation = super::capture_registry::reserve_capture_after_preview_release(
            capture_id.clone(),
            control.clone(),
            Some(project_root.path().to_path_buf()),
            || Ok(()),
        )
        .unwrap();

        let pending = readiness_status_handler(json!({"capture_id": capture_id}))
            .await
            .unwrap()
            .result
            .unwrap();
        assert_eq!(pending["state"], "awaiting_first_screen_frame");
        assert_eq!(pending["ready"], false);
        assert_eq!(pending["terminal"], false);
        assert_eq!(pending["source_lifecycle"]["state"], "unavailable");
        assert_eq!(pending["controller_placement"]["state"], "unavailable");
        assert!(pending["controller_placement"]["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty()));
        assert_eq!(
            pending["audio_meters"]["microphone"]["state"],
            "awaiting_samples"
        );
        assert_eq!(
            pending["audio_meters"]["system_audio"]["state"],
            if cfg!(target_os = "macos") {
                "unavailable"
            } else {
                "awaiting_samples"
            }
        );

        assert_eq!(pending["input_hook"]["state"], "unobserved");
        readiness.publish_input_hook_startup(record_capture::InputHookStartup {
            state: record_capture::InputHookStartupState::Unavailable,
            backend: record_capture::InputHookBackend::RdevinWindows,
            reason: Some(record_capture::InputHookStartupReason::StartupFailed),
            capture_keys: true,
        });
        readiness.mark_first_screen_frame_delivered();
        let ready = readiness_status_handler(json!({"capture_id": capture_id}))
            .await
            .unwrap()
            .result
            .unwrap();
        assert_eq!(ready["state"], "ready");
        assert_eq!(ready["ready"], true);
        assert_eq!(ready["input_hook"]["state"], "unavailable");
        assert_eq!(ready["input_hook"]["capture_keys"], true);
        assert_eq!(ready["terminal"], false);
        assert_eq!(ready["source_lifecycle"]["state"], "unavailable");

        control.terminalize().unwrap();
        let terminal = readiness_status_handler(json!({"capture_id": capture_id}))
            .await
            .unwrap()
            .result
            .unwrap();
        assert_eq!(terminal["state"], "terminal_after_first_screen_frame");
        assert_eq!(terminal["ready"], false);
        assert_eq!(terminal["terminal"], true);
        assert_eq!(terminal["source_lifecycle"]["state"], "unavailable");
        assert!(terminal["source_lifecycle"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("does not expose")));
        assert_eq!(terminal["audio_meters"]["microphone"]["state"], "stopped");
        assert_eq!(
            terminal["audio_meters"]["system_audio"]["state"],
            if cfg!(target_os = "macos") {
                "unavailable"
            } else {
                "stopped"
            }
        );

        drop(reservation);
        let missing = readiness_status_handler(json!({"capture_id": capture_id}))
            .await
            .unwrap_err();
        assert_eq!(missing.code, error_codes::NOT_FOUND);
    }

    #[tokio::test]
    async fn status_reports_only_an_armed_unexpected_source_close_as_source_loss() {
        let _capture_lock = super::capture_test_lock().lock().await;
        let project_root = tempfile::tempdir().expect("test project root");
        let capture_id = format!("cap_source_loss_{}", std::process::id());
        let control = CaptureSessionControl::new(None, false, false, false);
        let source = control.source_lifecycle();
        let readiness = control.readiness();
        let reservation = super::capture_registry::reserve_capture_after_preview_release(
            capture_id.clone(),
            control,
            Some(project_root.path().to_path_buf()),
            || Ok(()),
        )
        .unwrap();

        source.arm_initial_selected_source("native selected-window close callback is armed.");
        readiness.mark_first_screen_frame_delivered();
        assert!(source.selected_source_closed("selected window closed."));

        let lost = readiness_status_handler(json!({"capture_id": capture_id}))
            .await
            .unwrap()
            .result
            .unwrap();
        assert_eq!(lost["source_lifecycle"]["state"], "source_lost");
        assert_eq!(lost["ready"], false);
        assert_eq!(lost["terminal"], true);
        assert_eq!(lost["state"], "terminal_after_first_screen_frame");
        drop(reservation);
    }
}

#[cfg(test)]
#[path = "start_microphone_tests.rs"]
mod microphone_tests;
