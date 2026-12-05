//! A polished recording lands on the timeline as ONE history step.
//!
//! Preparation changes no timeline: the polished screen file, the camera video
//! and the system sound are registered in Assets with automatic placement off,
//! and their probes are awaited. The landing then stages the screen clip (with
//! its sound and clip markers, placed exactly where the first import or the
//! explicit insert placed it before), the camera track, clip and look, the take
//! link and separate sound on one copy of the project under the project write
//! lock and commits them as one record (`cut_core::RecordingLanding`). One Undo
//! removes the whole recording, one Redo restores it, a failure commits no step
//! and no timeline change, and an edit made while the files were prepared stays
//! its own earlier step. Assets and media files stay, as for every import.

use super::camera_foundation::{self, CameraPlacement};
use super::*;
use crate::screen_record::paused_take_guard::CameraTailMic;
use crate::screen_record::system_audio::{self, SystemAudioPlacement, SystemAudioTiming};
use crate::screen_record::{clip_markers, take_edit};
use std::path::Path;

/// The plain name a landed recording shows in the history and in Review.
const RECORDING_ADDED: &str = "Recording added";
const SYSTEM_TRACK: &str = "a_system";

pub(super) struct LandingInput<'a> {
    pub(super) source: &'a Path,
    pub(super) baked: &'a Path,
    pub(super) plan_path: &'a Path,
    pub(super) raw: bool,
    pub(super) track: Option<String>,
    pub(super) at_ms: u64,
    pub(super) rationale: Option<String>,
    pub(super) camera: Option<(&'a Path, &'a record_core::CameraArtifact)>,
    pub(super) separate: bool,
    pub(super) camera_only_tail: bool,
    pub(super) camera_look: Option<&'a cut_core::recording::CameraLook>,
    /// Pause-free WAV and the duration of its physically verified PCM.
    pub(super) tail_mic: Option<(&'a Path, CameraTailMic)>,
    pub(super) system_wav: Option<&'a Path>,
    pub(super) system_timing: Option<SystemAudioTiming>,
}

pub(super) struct Landed {
    pub(super) asset_id: String,
    pub(super) clip_id: Option<String>,
    pub(super) camera: CameraPlacement,
    pub(super) system_clip_id: Option<String>,
    pub(super) system_warnings: Vec<String>,
    /// The first-clip format outcome when the recording became the timeline.
    pub(super) format: Value,
}

/// Land the recording. A refusal keeps its error code and uses fixed text
/// to tell the person that the original recording remains in the project.
pub(super) async fn land(
    state: &AppState,
    actor: &Actor,
    dir: &Path,
    input: LandingInput<'_>,
) -> Result<Landed, CutError> {
    land_whole(state, actor, dir, input)
        .await
        .map_err(not_added)
}

async fn land_whole(
    state: &AppState,
    actor: &Actor,
    dir: &Path,
    input: LandingInput<'_>,
) -> Result<Landed, CutError> {
    // 1. Prepare: Assets and probes only, no timeline change.
    let asset_id = import_unplaced(
        state,
        actor,
        input.baked,
        "auto: screen_record.polish baked recording",
        "The recording",
    )
    .await?;
    let camera =
        camera_foundation::prepare_camera_artifact(state, actor, input.camera, input.separate)
            .await?;
    let camera_artifact = input
        .camera
        .map(|(_, artifact)| serde_json::to_value(artifact))
        .transpose()?;
    let link = if input.raw {
        None
    } else {
        take_edit::prepare_polished_link(
            dir,
            input.source,
            input.plan_path,
            camera_artifact.as_ref(),
        )?
    };
    let mut system_warnings = Vec::new();
    let system = prepare_system_audio(state, actor, &input, &mut system_warnings).await?;
    let tail_mic = if let Some((path, mic)) = input.tail_mic {
        let asset = import_unplaced(
            state,
            actor,
            path,
            "auto: screen_record.polish camera-tail microphone",
            "Microphone audio",
        )
        .await?;
        Some((asset, mic))
    } else {
        None
    };

    // 2. Stage everything on one copy of the project and commit it as one step.
    let staged = {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().ok_or_else(no_project)?;
        crate::request_control::origin::ensure_current_origin(Some(store))?;
        let staged = (|| {
            if store.dir != dir {
                return Err(CutError::new(
                    error_codes::CONFLICT,
                    "another project became active before the recording was added",
                    "the open project is not the project that made this recording",
                )
                .with_suggested_action(
                    "Open the project that made the recording, then add the recording again.",
                ));
            }
            let mut landing = cut_core::RecordingLanding::new(&store.project);
            let track = input.track.as_deref().unwrap_or("v1");
            let (clip_id, first_import) = stage_screen(
                &mut landing,
                &store.dir,
                &asset_id,
                track,
                input.at_ms,
                tail_mic.is_none(),
            )?;
            let verified_stop_ms = if let Some((mic_asset, mic)) = tail_mic {
                let (start_ms, _) = camera_foundation::screen_clip_interval_in_project(
                    landing.project(),
                    clip_id.as_deref(),
                    &asset_id,
                )?;
                stage_tail_mic(&mut landing, &mic_asset, start_ms, mic.duration_ms)?;
                mic.reaches_stop.then_some(mic.duration_ms)
            } else {
                None
            };
            let camera = camera_foundation::stage_camera(
                &mut landing,
                camera,
                clip_id.as_deref(),
                &asset_id,
                input.camera_look,
                input.camera_only_tail,
                verified_stop_ms,
            )?;
            if let Some(link) = link {
                take_edit::stage_polished_link(
                    &mut landing,
                    link,
                    &asset_id,
                    camera.clip_id.clone(),
                    camera.asset_id.clone(),
                    camera_artifact,
                    input.camera_look.cloned(),
                )?;
            }
            let system_clip_id = match system {
                Some((system_asset, timing)) => stage_system_audio(
                    &mut landing,
                    &store.dir,
                    &system_asset,
                    timing.as_ref(),
                    clip_id.as_deref(),
                    input.at_ms,
                    &mut system_warnings,
                )?,
                None => None,
            };
            let rationale = input.rationale.clone().unwrap_or(RECORDING_ADDED.into());
            let op = store.commit_recording_landing(landing, actor.clone(), Some(rationale))?;
            Ok((op, clip_id, first_import, camera, system_clip_id))
        })();
        staged?
    };
    let (op, clip_id, first_import, camera, system_clip_id) = staged;
    if let Some(op) = op {
        state.events.publish(crate::events::Event::OpApplied { op });
    }

    // 3. A recording that became the timeline adopts its format, as a first
    // import does (project metadata, not a history step).
    let format = if first_import {
        adopt_format(state, &asset_id).await
    } else {
        Value::Null
    };
    Ok(Landed {
        asset_id,
        clip_id,
        camera,
        system_clip_id,
        system_warnings,
        format,
    })
}

/// Register `path` in Assets without placing it and wait for its probe. A
/// failed import job returns that job's own cause and next step.
async fn import_unplaced(
    state: &AppState,
    actor: &Actor,
    path: &Path,
    rationale: &str,
    what: &str,
) -> Result<String, CutError> {
    let imported = crate::dispatch::media::media_import(
        state,
        json!({"path": path.display().to_string(), "rationale": rationale, "auto_place": false}),
        actor.clone(),
    )
    .await?;
    if !imported.ok {
        return Err(imported.error.unwrap_or_else(|| {
            CutError::new(
                error_codes::JOB_FAILED,
                format!("{what} could not be imported"),
                "media.import refused the file without a reason",
            )
            .with_suggested_action(
                "Add the recording again; if it repeats, check media.import for this file.",
            )
        }));
    }
    let result = imported.result.unwrap_or_default();
    let asset_id = result["asset_id"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| {
            CutError::new(
                error_codes::JOB_FAILED,
                format!("{what} import returned no asset id"),
                "media.import succeeded but did not return result.asset_id",
            )
            .with_suggested_action(
                "Add the recording again; if it repeats, check media.import for this file.",
            )
        })?;
    let Some(job) = result["job_id"].as_str() else {
        return Ok(asset_id);
    };
    for _ in 0..60 {
        let status = Box::pin(dispatch(
            state,
            "jobs.status",
            json!({"job_id": job}),
            actor.clone(),
        ))
        .await;
        let reply = status.result.unwrap_or_default();
        match reply["state"].as_str().unwrap_or("") {
            "done" => break,
            "failed" => {
                let mut error = reply
                    .get("error")
                    .and_then(|error| serde_json::from_value::<CutError>(error.clone()).ok())
                    .unwrap_or_else(|| {
                        CutError::new(
                            error_codes::JOB_FAILED,
                            format!("{what} import job failed"),
                            "the import job did not report an error",
                        )
                        .with_suggested_action(
                            "Check that the recording file is readable, then add the recording again.",
                        )
                    });
                error.message = format!("{what} could not be imported.");
                error.cause = "The recording file could not be imported.".into();
                error.suggested_action =
                    Some("Check the recording file, then try adding it again.".into());
                return Err(error);
            }
            _ => tokio::time::sleep(std::time::Duration::from_millis(300)).await,
        }
    }
    Ok(asset_id)
}

/// The system sound is registered before the landing. A timing record that
/// proves no packet keeps it out, with a warning, exactly as before.
async fn prepare_system_audio(
    state: &AppState,
    actor: &Actor,
    input: &LandingInput<'_>,
    warnings: &mut Vec<String>,
) -> Result<Option<(String, Option<SystemAudioTiming>)>, CutError> {
    let Some(system_wav) = input.system_wav else {
        return Ok(None);
    };
    let timing = input.system_timing.clone();
    if timing
        .as_ref()
        .is_some_and(|timing| timing.first_packet_offset_ms.is_none())
    {
        warnings.push(
            "system audio delivered no proven packets; no system-audio clip was inserted".into(),
        );
        return Ok(None);
    }
    let asset = import_unplaced(
        state,
        actor,
        system_wav,
        "auto: screen_record.polish system audio",
        "System audio",
    )
    .await?;
    Ok(Some((asset, timing)))
}

/// Stage the screen clip where it was placed before this change: on a
/// timeline without media clips the recording becomes the timeline (the
/// first video and first audio track at 0, full length, as a first import is
/// placed); otherwise, or when one of those tracks is locked, it is inserted
/// on `track` at `at_ms`, creating that video track when it is absent.
/// Returns the screen clip and whether the recording became the timeline.
fn stage_screen(
    landing: &mut cut_core::RecordingLanding,
    project_dir: &Path,
    asset_id: &str,
    track: &str,
    at_ms: u64,
    mirror_audio: bool,
) -> Result<(Option<String>, bool), CutError> {
    let project = landing.project();
    let probe = project
        .assets
        .get(asset_id)
        .and_then(|asset| asset.probe.clone())
        .unwrap_or(Value::Null);
    let duration = probe
        .get("duration_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            CutError::new(
                error_codes::INVALID_ARGS,
                format!("asset '{asset_id}' has no probe yet — the recording has no known length"),
                "the polished recording was registered but its length was not read in time",
            )
            .with_suggested_action(
                "Wait until the recording's import finishes in Jobs, then add the recording again.",
            )
        })?;
    let first_targets: Vec<String> = if project.tracks.iter().any(|t| {
        matches!(
            t.kind,
            cut_core::TrackKind::Video | cut_core::TrackKind::Audio
        ) && !t.clips.is_empty()
    }) {
        Vec::new()
    } else {
        let has_video = probe.get("width").is_some_and(|w| !w.is_null());
        let has_audio = mirror_audio
            && probe
                .get("has_audio")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let first = |kind: cut_core::TrackKind| {
            project
                .tracks
                .iter()
                .find(|t| t.kind == kind)
                .map(|t| t.id.clone())
        };
        has_video
            .then(|| first(cut_core::TrackKind::Video))
            .flatten()
            .into_iter()
            .chain(
                has_audio
                    .then(|| first(cut_core::TrackKind::Audio))
                    .flatten(),
            )
            .collect()
    };
    let unlocked = first_targets.iter().all(|id| {
        project
            .track(id)
            .is_none_or(|t| cut_core::locked_track::require_unlocked(t).is_ok())
    });
    if !first_targets.is_empty() && unlocked {
        for target in first_targets {
            clip_markers::stage_insert_with_markers(
                landing,
                project_dir,
                json!({"asset": asset_id, "track": target, "at_ms": 0, "src_range_ms": [0, duration], "ripple": false}),
            )?;
        }
        // The screen clip is the first clip of this asset in track order, as
        // the polish adopted an automatically placed first import.
        let clip = landing
            .project()
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .find_map(|c| match c {
                cut_core::Clip::Media(m) if m.asset == asset_id => Some(m.id.clone()),
                _ => None,
            });
        return Ok((clip, true));
    }
    if landing.project().track(track).is_none() {
        landing.apply("edit.add_track", json!({"kind": "video", "id": track}))?;
    }
    let mut insert = json!({"asset": asset_id, "track": track, "at_ms": at_ms, "src_range_ms": [0, duration], "ripple": false});
    // An insert point less than one frame from an edge moves to it, as for edit.insert.
    crate::dispatch::edit_tools::snap_args(landing.project(), &mut insert, &["track"]);
    let clip = clip_markers::stage_insert_with_markers(landing, project_dir, insert)?;
    Ok((Some(clip), false))
}

/// Place the continuous microphone stem from the actual landed screen start.
/// A separate track keeps an existing audio edit out of the landing's way.
fn stage_tail_mic(
    landing: &mut cut_core::RecordingLanding,
    asset_id: &str,
    start_ms: u64,
    duration_ms: u64,
) -> Result<(), CutError> {
    start_ms.checked_add(duration_ms).ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "Microphone audio exceeds the project timeline.",
            "The recording position and verified audio length exceed the supported timeline.",
        )
        .with_suggested_action("Move the recording earlier on the timeline and try again.")
    })?;
    let empty_audio_track = landing.project().tracks.iter().find(|track| {
        track.kind == cut_core::TrackKind::Audio
            && track.clips.is_empty()
            && cut_core::locked_track::require_unlocked(track).is_ok()
    });
    let track = match empty_audio_track {
        Some(track) => track.id.clone(),
        None => landing
            .apply("edit.add_track", json!({"kind": "audio"}))?
            .iter()
            .find_map(|effect| effect.detail["added_track"].as_str().map(str::to_owned))
            .ok_or_else(|| {
                CutError::new(
                    error_codes::CONFLICT,
                    "Microphone audio track could not be created.",
                    "The recording edit did not return an audio track.",
                )
                .with_suggested_action("Add the recording again.")
            })?,
    };
    landing.apply(
        "edit.insert",
        json!({"asset": asset_id, "track": track, "at_ms": start_ms, "src_range_ms": [0, duration_ms], "ripple": false}),
    )?;
    Ok(())
}

/// Place the recording's system sound on its own `a_system` track, at the first
/// proven packet and clipped to the remaining video span, as before.
fn stage_system_audio(
    landing: &mut cut_core::RecordingLanding,
    project_dir: &Path,
    system_asset: &str,
    timing: Option<&SystemAudioTiming>,
    clip_id: Option<&str>,
    at_ms: u64,
    warnings: &mut Vec<String>,
) -> Result<Option<String>, CutError> {
    let project = landing.project();
    let video_duration_ms = clip_id.and_then(|cid| {
        project
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find_map(|clip| match clip {
                cut_core::Clip::Media(media) if media.id == cid => {
                    Some(media.src_out_ms.saturating_sub(media.src_in_ms))
                }
                _ => None,
            })
    });
    let system_duration_ms = project
        .assets
        .get(system_asset)
        .and_then(|asset| asset.probe.as_ref())
        .and_then(|probe| probe.get("duration_ms"))
        .and_then(Value::as_u64);
    let (system_at_ms, source_duration_ms) =
        match system_audio::plan_placement(at_ms, video_duration_ms, system_duration_ms, timing) {
            SystemAudioPlacement::Insert {
                at_ms,
                source_duration_ms,
            } => (at_ms, source_duration_ms),
            SystemAudioPlacement::Skip { warning } => {
                warnings.push(warning);
                return Ok(None);
            }
        };
    let subverb = |step: &str, error: CutError| {
        screen_record_polish_subverb_error(step, &VerbResult::err(error)).unwrap_or_else(|| {
            CutError::new(
                error_codes::JOB_FAILED,
                format!("{step} failed"),
                "the recording edit failed without reporting a reason",
            )
            .with_suggested_action(
                "Add the recording again; if it fails again, report this message.",
            )
        })
    };
    if landing.project().track(SYSTEM_TRACK).is_none() {
        landing
            .apply(
                "edit.add_track",
                json!({"kind": "audio", "id": SYSTEM_TRACK}),
            )
            .map_err(|error| subverb("system audio track creation", error))?;
    }
    let mut insert = json!({"asset": system_asset, "track": SYSTEM_TRACK, "at_ms": system_at_ms, "ripple": false, "src_range_ms": [0, source_duration_ms]});
    crate::dispatch::edit_tools::snap_args(landing.project(), &mut insert, &["track"]);
    clip_markers::stage_insert_with_markers(landing, project_dir, insert)
        .map(Some)
        .map_err(|error| subverb("system audio insert", error))
}

/// The first-clip format adoption of `media.import`, run for a recording that
/// became the timeline. Its outcome is returned, never dropped.
async fn adopt_format(state: &AppState, asset_id: &str) -> Value {
    let probe = {
        let guard = state.project.read().await;
        guard
            .as_ref()
            .and_then(|store| store.project.assets.get(asset_id))
            .and_then(|asset| asset.probe.clone())
    };
    let Some(probed) =
        probe.and_then(|probe| serde_json::from_value::<cut_media::MediaProbe>(probe).ok())
    else {
        return json!({"adopted": false, "reason": "The recording's size could not be read, so the project format was kept."});
    };
    if probed.kind != "video" {
        return Value::Null;
    }
    let (mut record, warning) =
        crate::dispatch::media::adopt_first_clip_format(state, &probed).await;
    if let Some(warning) = warning {
        record["warning"] = json!(warning);
    }
    record
}

/// A landing that failed committed no timeline change: say what the person
/// still has. Keep the error code for callers that handle specific refusals.
fn not_added(mut error: CutError) -> CutError {
    if error.code == error_codes::CONFLICT
        && error.message == "This edit belongs to a different project."
    {
        return error;
    }
    if take_edit::recording_track_lock_refusal(&mut error) {
        error.message = "Track is locked. Nothing was added to the timeline; the recording's files stay in the project.".into();
        return error;
    }
    let reason = match error.message.trim_end_matches('.') {
        "System audio could not be imported" => "System audio could not be imported",
        "The recording could not be imported" => "The recording could not be imported",
        "system audio track creation failed" => "system audio track creation failed",
        "system audio insert failed" => "system audio insert failed",
        _ => "The recording could not be added to the timeline",
    };
    error.message = format!(
        "{reason}. Nothing was added to the timeline; the recording's files stay in the project."
    );
    error.cause = format!("{reason}.");
    error.suggested_action =
        Some("Check the recording files, then add the recording again.".into());
    error
}
