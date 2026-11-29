//! A polished recording lands on the timeline as ONE history step.
//!
//! Preparation changes no timeline: the polished screen file, the camera video
//! and the system sound are registered in Assets with automatic placement off,
//! and their probes are awaited. The landing then stages the screen clip (with
//! its sound and clip markers, placed exactly where the first import or the
//! explicit insert placed it before), the camera track, clip and look, the take
//! link and the system sound on one copy of the project under the project write
//! lock and commits them as one record (`cut_core::RecordingLanding`). One Undo
//! removes the whole recording, one Redo restores it, a failure commits no step
//! and no timeline change, and an edit made while the files were prepared stays
//! its own earlier step. Assets and media files stay, as for every import.

use super::camera_foundation::{self, CameraPlacement};
use super::*;
use crate::screen_record::system_audio::{self, SystemAudioPlacement, SystemAudioTiming};
use crate::screen_record::{clip_markers, take_edit};
use std::path::Path;

/// The plain name a landed recording shows in the history and in Review.
const RECORDING_ADDED: &str = "Recording added";
const SYSTEM_TRACK: &str = "a_system";

pub(super) struct LandingInput<'a> {
    pub(super) source: &'a Path,
    pub(super) capture_dir: &'a Path,
    pub(super) baked: &'a Path,
    pub(super) plan_path: &'a Path,
    pub(super) raw: bool,
    pub(super) track: Option<String>,
    pub(super) at_ms: u64,
    pub(super) rationale: Option<String>,
    pub(super) camera: Option<(&'a Path, &'a record_core::CameraArtifact)>,
    pub(super) separate: bool,
    pub(super) camera_look: Option<&'a cut_core::recording::CameraLook>,
    pub(super) system_wav: Option<&'a Path>,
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

/// Land the recording; a refusal anywhere keeps its code, cause and next
/// step and says that nothing was added and where the files are.
pub(super) async fn land(
    state: &AppState,
    actor: &Actor,
    dir: &Path,
    input: LandingInput<'_>,
) -> Result<Landed, CutError> {
    let capture_dir = input.capture_dir.to_path_buf();
    land_whole(state, actor, dir, input)
        .await
        .map_err(|error| not_added(error, &capture_dir))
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
    let link = if input.raw {
        None
    } else {
        take_edit::prepare_polished_link(dir, input.source, input.plan_path)?
    };
    let camera_artifact = input
        .camera
        .map(|(_, artifact)| serde_json::to_value(artifact))
        .transpose()?;
    let mut system_warnings = Vec::new();
    let system = prepare_system_audio(state, actor, &input, &mut system_warnings).await?;

    // 2. Stage everything on one copy of the project and commit it as one step.
    let staged = {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().ok_or_else(no_project)?;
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
            let (clip_id, first_import) =
                stage_screen(&mut landing, &store.dir, &asset_id, track, input.at_ms)?;
            let camera = camera_foundation::stage_camera(
                &mut landing,
                camera,
                clip_id.as_deref(),
                &asset_id,
                input.camera_look,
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
                error.message = format!("{what} could not be imported. {}", error.message);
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
    let timing = system_audio::read_timing(input.capture_dir)?;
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
        let has_audio = probe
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
/// still has. The code, cause and next step stay the refusal's own.
fn not_added(mut error: CutError, capture_dir: &Path) -> CutError {
    error.message = format!(
        "{}. Nothing was added to the timeline; the recording's files stay in {}",
        error.message.trim_end_matches('.'),
        capture_dir.display()
    );
    if error.suggested_action.is_none() {
        error.suggested_action =
            Some("Correct the reported problem, then add the recording again.".into());
    }
    error
}
