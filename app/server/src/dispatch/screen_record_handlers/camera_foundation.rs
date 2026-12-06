//! CameraArtifact@1 placement for the recorder polish orchestrator.
//!
//! This consumes an already-validated capture artifact. It does not enumerate,
//! open, preview, or record a native camera, so it must not be treated as B7
//! live-camera readiness. The server owns the durable import one artifact at a
//! time: an identity-bound track lets a retry after a restart adopt a completed
//! import/track/clip rather than create a second camera take.

use super::*;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub(super) struct CameraPlacement {
    pub(super) asset_id: Option<String>,
    pub(super) clip_id: Option<String>,
    pub(super) track_id: Option<String>,
}

#[derive(Debug)]
enum CameraOwner {
    /// A prior attempt persisted the full camera placement. It is safe to
    /// return it unchanged: the track is deliberately editable after import.
    Existing(CameraPlacement),
    /// No durable clip owns this artifact yet. A previous interrupted attempt
    /// may nevertheless have registered the camera asset, in which case the
    /// next attempt must reuse that asset instead of importing a duplicate.
    Pending {
        project_dir: PathBuf,
        reusable_asset_id: Option<String>,
    },
}

/// A verified camera ready for the recording landing.
#[derive(Debug)]
pub(super) enum PreparedCamera {
    /// A previous attempt already placed this camera; nothing is staged.
    Existing(CameraPlacement),
    /// The camera asset is registered; its track and clip are staged with the
    /// screen clip in the landing's one history step.
    Pending {
        asset_id: String,
        track_id: String,
        visible: bool,
        first_frame_offset_ms: u64,
        duration_ms: u64,
    },
}

/// Verify the sealed camera video and register it in Assets, without any
/// timeline change. Assets are not timeline edits: like the screen clip's
/// asset, the camera asset stays in Assets after an Undo of the recording.
pub(super) async fn prepare_camera_artifact(
    state: &AppState,
    actor: &Actor,
    camera: Option<(&Path, &record_core::CameraArtifact)>,
    separate: bool,
) -> Result<Option<PreparedCamera>, CutError> {
    let Some((video_path, artifact)) = camera else {
        return Ok(None);
    };

    let (video_path, _) = verify_camera_source(video_path, artifact)?;
    crate::screen_record::verified_camera_end(&video_path, artifact)?;
    let track_id = if separate {
        camera_track_id(artifact).replacen("v_camera_", "Camera_", 1)
    } else {
        camera_track_id(artifact)
    };
    let (project_dir, reusable_asset_id) =
        match durable_camera_owner(state, &track_id, &video_path, artifact).await? {
            CameraOwner::Existing(placement) => {
                return Ok(Some(PreparedCamera::Existing(placement)))
            }
            CameraOwner::Pending {
                project_dir,
                reusable_asset_id,
            } => (project_dir, reusable_asset_id),
        };
    let asset_id = match reusable_asset_id {
        Some(asset_id) => asset_id,
        None => {
            let picture = video_path.clone();
            crate::dispatch::safety::run_blocking("media.import.picture", move || {
                cut_media::picture_decode::check_if_picture(&picture)
            })
            .await?;
            verify_camera_source(&video_path, artifact)?;
            let asset = cut_core::Asset {
                full_file_digest: None,
                path: video_path.display().to_string(),
                hash: camera_asset_hash(artifact),
                probe: None,
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            };
            let (asset_id, op) = {
                let mut guard = state.project.write().await;
                let store = guard.as_mut().ok_or_else(no_project)?;
                if store.dir != project_dir {
                    return Err(CutError::new(
                        error_codes::CONFLICT,
                        "recording changed before the camera was added",
                        "another project became active while the camera was prepared",
                    )
                    .with_suggested_action("retry adding the recording"));
                }
                store.record_import(
                    None,
                    asset,
                    actor.clone(),
                    Some("auto: screen_record.polish camera video".into()),
                )?
            };
            if !crate::project_copy_source::remember_local_source(
                &video_path,
                &camera_asset_hash(artifact),
            ) {
                tracing::warn!(
                    capture_id = %artifact.capture_id,
                    kind = "remember_local_source",
                    "Cut could not save the local camera source choice"
                );
            }
            state.events.publish(crate::events::Event::OpApplied { op });
            crate::dispatch::media::spawn_import_chain_placing(
                state.clone(),
                asset_id.clone(),
                video_path,
                camera_asset_hash(artifact),
                None,
                false,
                crate::dispatch::media::ImportPlacement::ByRecording,
            );
            asset_id
        }
    };
    Ok(Some(PreparedCamera::Pending {
        asset_id,
        track_id,
        visible: separate,
        first_frame_offset_ms: artifact.clock.first_frame_offset_ms,
        duration_ms: artifact.media.duration_ms,
    }))
}

/// Stage the prepared camera against the staged screen clip. The screen clip
/// and the camera are computed on the same staged project, so the camera
/// window always matches the screen clip that lands with it.
pub(super) fn stage_camera(
    landing: &mut cut_core::RecordingLanding,
    prepared: Option<PreparedCamera>,
    screen_clip_id: Option<&str>,
    screen_asset_id: &str,
    look: Option<&cut_core::recording::CameraLook>,
    camera_only_tail: bool,
    verified_stop_ms: Option<u64>,
) -> Result<CameraPlacement, CutError> {
    let (asset_id, track_id, visible, first_frame_offset_ms, duration_ms) = match prepared {
        None => return Ok(CameraPlacement::default()),
        Some(PreparedCamera::Existing(placement)) => return Ok(placement),
        Some(PreparedCamera::Pending {
            asset_id,
            track_id,
            visible,
            first_frame_offset_ms,
            duration_ms,
        }) => (
            asset_id,
            track_id,
            visible,
            first_frame_offset_ms,
            duration_ms,
        ),
    };
    let (screen_start, mut screen_end) =
        screen_clip_interval_in_project(landing.project(), screen_clip_id, screen_asset_id)?;
    if camera_only_tail {
        screen_end = screen_start
            .saturating_add(first_frame_offset_ms)
            .saturating_add(duration_ms);
        if let Some(stop_ms) = verified_stop_ms {
            // A final camera frame may display past Stop. Keep the whole
            // asset, but end the landed clip at the proven take boundary.
            screen_end = screen_end.min(screen_start.saturating_add(stop_ms));
        }
    }
    let window =
        camera_placement_window(screen_start, screen_end, first_frame_offset_ms, duration_ms)?;
    let clip_id = landing
        .place_camera(cut_core::CameraStaging {
            asset_id: asset_id.clone(),
            track_id: track_id.clone(),
            visible,
            window,
            look: look.cloned(),
        })
        .map_err(|mut error| {
            if error.suggested_action.is_none() {
                error.suggested_action = Some(
                    "review the camera source and track, then retry adding the recording".into(),
                );
            }
            error
        })?;
    Ok(CameraPlacement {
        asset_id: Some(asset_id),
        track_id: clip_id.as_ref().map(|_| track_id),
        clip_id,
    })
}

/// Return only camera source milliseconds overlapping this placed screen clip.
/// An empty intersection keeps the complete camera asset without a zero-length
/// timeline clip. All positions stay on the project's millisecond timeline.
fn camera_placement_window(
    screen_start: u64,
    screen_end: u64,
    first_frame_offset_ms: u64,
    media_duration_ms: u64,
) -> Result<Option<(u64, u64)>, CutError> {
    let camera_start = screen_start
        .checked_add(first_frame_offset_ms)
        .ok_or_else(|| {
            CutError::new(
                error_codes::INVALID_ARGS,
                "camera placement exceeds the project timeline",
                "the screen position and camera delay exceed the supported timeline",
            )
            .with_suggested_action(
                "Move the recording earlier on the timeline, then try placing the camera again.",
            )
        })?;
    let duration = screen_end
        .saturating_sub(camera_start)
        .min(media_duration_ms);
    Ok((duration > 0).then_some((camera_start, duration)))
}

#[cfg(test)]
mod placement_window_tests {
    use super::camera_placement_window;

    #[test]
    fn camera_source_is_bounded_to_actual_screen_clip_not_full_artifact() {
        assert_eq!(
            camera_placement_window(0, 8_917, 1_291, 14_400).unwrap(),
            Some((1_291, 7_626))
        );
        assert_eq!(
            camera_placement_window(2_000, 10_917, 1_291, 14_400).unwrap(),
            Some((3_291, 7_626))
        );
        assert_eq!(
            camera_placement_window(0, 8_917, 1_291, 2_000).unwrap(),
            Some((1_291, 2_000))
        );
        assert_eq!(
            camera_placement_window(0, 8_917, 8_917, 14_400).unwrap(),
            None
        );
        assert_eq!(
            camera_placement_window(0, 8_917, 9_000, 14_400).unwrap(),
            None
        );
        assert_eq!(
            camera_placement_window(0, 8_917, 8_916, 14_400).unwrap(),
            Some((8_916, 1))
        );
        let error = camera_placement_window(u64::MAX, u64::MAX, 1, 1).unwrap_err();
        assert!(error
            .suggested_action
            .unwrap()
            .contains("Move the recording earlier"));
    }
}

/// The staged polished clip, rather than the raw edit plan or requested
/// insertion offset, owns the camera's timeline interval.
pub(super) fn screen_clip_interval_in_project(
    project: &cut_core::Project,
    clip_id: Option<&str>,
    asset_id: &str,
) -> Result<(u64, u64), CutError> {
    // The renderer's projection includes crossfade pullback and speed-ramp
    // subsegments that summing nominal clip durations would miss.
    let edl = cut_core::edl_from_project(project);
    let mut intervals = edl.segments.iter().filter(|segment| {
        segment.track_kind == cut_core::TrackKind::Video
            && segment.clip_id.as_deref() == clip_id
            && segment.asset.as_deref() == Some(asset_id)
    });
    let first = intervals.next().ok_or_else(|| {
        CutError::new(
            error_codes::CONFLICT,
            "polished screen clip is unavailable for camera placement",
            "the matching screen clip is no longer available on the timeline",
        )
        .with_suggested_action(
            "Restore the screen clip to the timeline, then try the recording edit again.",
        )
    })?;
    Ok(intervals.fold(
        (first.timeline_in_ms, first.timeline_out_ms),
        |(start, end), segment| {
            (
                start.min(segment.timeline_in_ms),
                end.max(segment.timeline_out_ms),
            )
        },
    ))
}

/// One stable, collision-resistant identity for the exact `(capture, artifact)`
/// pair. `artifact_id` is only unique within a capture, so using it alone would
/// let unrelated recordings silently share a track after a restart.
fn camera_track_id(artifact: &record_core::CameraArtifact) -> String {
    let mut hasher = Sha256::new();
    hasher.update(artifact.schema.as_bytes());
    hasher.update([0]);
    hasher.update(artifact.capture_id.as_bytes());
    hasher.update([0]);
    hasher.update(artifact.artifact_id.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    // 128 bits keeps an accidental collision beyond the useful lifetime of a
    // project while keeping the user-visible track id compact and legal.
    format!("v_camera_{}", &digest[..32])
}

/// Recheck the sealed camera source at the server boundary. The initial
/// capture-artifact resolver has already done this; repeating it here keeps an
/// import retry from accepting a replacement between discovery and ownership.
fn verify_camera_source(
    video_path: &Path,
    artifact: &record_core::CameraArtifact,
) -> Result<(PathBuf, u64), CutError> {
    artifact.validate().map_err(|_| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "the recorded camera video cannot be added",
            "The recorded camera information is invalid.",
        )
        .with_suggested_action("Keep the recording folder and restore its matching camera information from backup, or make a new recording.")
    })?;
    let byte_length = std::fs::metadata(video_path)
        .map_err(|error| {
            CutError::new(
                error_codes::IO,
                "Cut could not check the saved camera video.",
                super::stop_files::io_cause(
                    "saved camera video file information",
                    error.kind(),
                    error.raw_os_error(),
                    "reading",
                ),
            )
            .with_suggested_action("Check access to the camera video and try again.")
        })?
        .len();
    let (canonical, _) = crate::dispatch::media::verify_attested_media_source(
        video_path,
        &artifact.media.sha256,
        byte_length,
    )?;
    Ok((canonical, byte_length))
}

async fn durable_camera_owner(
    state: &AppState,
    track_id: &str,
    video_path: &Path,
    artifact: &record_core::CameraArtifact,
) -> Result<CameraOwner, CutError> {
    let expected_path = video_path.display().to_string();
    let expected_hash = camera_asset_hash(artifact);
    let guard = state.project.read().await;
    let store = guard.as_ref().ok_or_else(no_project)?;
    let project_dir = store.dir.clone();
    let same_path_assets = store
        .project
        .assets
        .iter()
        .filter(|(_, asset)| asset.path == expected_path)
        .collect::<Vec<_>>();
    if same_path_assets
        .iter()
        .any(|(_, asset)| asset.hash != expected_hash)
    {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "the camera video conflicts with a file already in the project",
            "the camera file at this path differs from the version already imported",
        ).with_suggested_action("Keep both files and restore the original camera video from backup before trying again."));
    }
    let reusable_asset_ids = same_path_assets
        .iter()
        .map(|(asset_id, _)| (*asset_id).clone())
        .collect::<Vec<_>>();

    let Some(track) = store
        .project
        .tracks
        .iter()
        .find(|candidate| candidate.id == track_id)
    else {
        return unique_pending_camera_owner(project_dir, reusable_asset_ids);
    };
    if track.kind != cut_core::TrackKind::Video {
        return Err(CutError::new(
            error_codes::CONFLICT,
            "the camera track has the wrong type",
            format!("track '{track_id}' is not a video track"),
        ).with_suggested_action("Report the track id and this message to support before trying the recording edit again."));
    }

    let matching = track
        .clips
        .iter()
        .filter_map(|clip| match clip {
            cut_core::Clip::Media(media)
                if store.project.assets.get(&media.asset).is_some_and(|asset| {
                    asset.path == expected_path && asset.hash == expected_hash
                }) =>
            {
                Some((media.id.clone(), media.asset.clone()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    if let Some((clip_id, asset_id)) = matching.first() {
        if matching.len() > 1
            && matching.iter().all(|(_, asset)| asset == asset_id)
            && store
                .project
                .recordings
                .iter()
                .any(|take| take.camera_asset.as_ref() == Some(asset_id))
        {
            return Ok(CameraOwner::Existing(CameraPlacement {
                asset_id: Some(asset_id.clone()),
                clip_id: Some(clip_id.clone()),
                track_id: Some(track_id.into()),
            }));
        }
    }
    match matching.as_slice() {
        [(clip_id, asset_id)] => Ok(CameraOwner::Existing(CameraPlacement {
            asset_id: Some(asset_id.clone()),
            clip_id: Some(clip_id.clone()),
            track_id: Some(track_id.to_string()),
        })),
        [] if track.clips.is_empty() => {
            unique_pending_camera_owner(project_dir, reusable_asset_ids)
        }
        [] => Err(CutError::new(
            error_codes::CONFLICT,
            "the camera track contains different media",
            format!("track '{track_id}' has no clip for this camera video"),
        ).with_suggested_action("Move the other media to another track, then try the recording edit again.")),
        _ => Err(CutError::new(
            error_codes::CONFLICT,
            "the camera track contains duplicate clips",
            format!(
                "track '{track_id}' has multiple clips for the same camera video"
            ),
        ).with_suggested_action("Report the track id and this message to support before trying the recording edit again.")),
    }
}

fn camera_asset_hash(artifact: &record_core::CameraArtifact) -> String {
    format!("sha256:{}", artifact.media.sha256)
}

fn unique_pending_camera_owner(
    project_dir: PathBuf,
    reusable_asset_ids: Vec<String>,
) -> Result<CameraOwner, CutError> {
    let reusable_asset_id = match reusable_asset_ids.as_slice() {
        [] => None,
        [asset_id] => Some(asset_id.clone()),
        _ => {
            return Err(CutError::new(
                error_codes::CONFLICT,
                "camera artifact has multiple unowned imported assets",
                "the interrupted import left more than one asset claiming this camera recording",
            ).with_suggested_action("Remove the duplicate imported camera assets from the project, then retry the recording import."));
        }
    };
    Ok(CameraOwner::Pending {
        project_dir,
        reusable_asset_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use record_core::{
        CameraClockRange, CameraMediaFacts, CameraTerminalState, CAMERA_ARTIFACT_SCHEMA,
    };
    use serde_json::json;
    use sha2::{Digest, Sha256};

    /// Prepare, stage and commit a camera alone, the way the recording
    /// landing does for a screen clip that is already on the timeline.
    async fn place_camera_artifact(
        state: &AppState,
        actor: &Actor,
        screen_clip_id: Option<&str>,
        screen_asset_id: &str,
        camera: Option<(&Path, &record_core::CameraArtifact)>,
        separate: bool,
        look: Option<&cut_core::recording::CameraLook>,
    ) -> Result<CameraPlacement, CutError> {
        let prepared = prepare_camera_artifact(state, actor, camera, separate).await?;
        let mut guard = state.project.write().await;
        let store = guard.as_mut().ok_or_else(no_project)?;
        let mut landing = cut_core::RecordingLanding::new(&store.project);
        let placed = stage_camera(
            &mut landing,
            prepared,
            screen_clip_id,
            screen_asset_id,
            look,
            false,
            None,
        )?;
        store.commit_recording_landing(landing, actor.clone(), None)?;
        Ok(placed)
    }

    fn artifact(capture_id: &str, artifact_id: &str) -> record_core::CameraArtifact {
        record_core::CameraArtifact::new(
            capture_id,
            artifact_id,
            "camera/camera.mp4",
            CameraClockRange {
                first_frame_offset_ms: 100,
                end_frame_offset_ms: 1_100,
            },
            CameraMediaFacts {
                width: 640,
                height: 480,
                fps_num: 30,
                fps_den: 1,
                frame_count: 30,
                duration_ms: 1_000,
                sha256: "a".repeat(64),
            },
            CameraTerminalState::Complete,
        )
        .unwrap()
    }

    #[test]
    fn camera_track_identity_binds_both_capture_and_artifact() {
        let first = artifact("capture_a", "camera_01");
        assert_eq!(first.schema, CAMERA_ARTIFACT_SCHEMA);
        assert_eq!(camera_track_id(&first), camera_track_id(&first));
        assert_ne!(
            camera_track_id(&first),
            camera_track_id(&artifact("capture_b", "camera_01")),
            "artifact ids are only unique within one capture"
        );
        assert_ne!(
            camera_track_id(&first),
            camera_track_id(&artifact("capture_a", "camera_02"))
        );
    }

    async fn wrong_hash_owner_fixture(
        completed_track: bool,
    ) -> (
        tempfile::TempDir,
        AppState,
        record_core::CameraArtifact,
        PathBuf,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let project_dir = temp.path().join("camera-owner.cutproj");
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name": "camera-owner", "dir": project_dir}),
            Actor::system(),
        )
        .await;
        assert!(
            created.ok,
            "camera test project creation failed: {:?}",
            created.error
        );

        let video_path = temp.path().join("camera.mp4");
        let video_bytes = b"sealed camera fixture";
        std::fs::write(&video_path, video_bytes).unwrap();
        let artifact = record_core::CameraArtifact::new(
            "capture_01",
            "camera_01",
            "camera/camera.mp4",
            CameraClockRange {
                first_frame_offset_ms: 100,
                end_frame_offset_ms: 1_100,
            },
            CameraMediaFacts {
                width: 640,
                height: 480,
                fps_num: 30,
                fps_den: 1,
                frame_count: 30,
                duration_ms: 1_000,
                sha256: format!("{:x}", Sha256::digest(video_bytes)),
            },
            CameraTerminalState::Complete,
        )
        .unwrap();
        let canonical_video = video_path.canonicalize().unwrap();
        let wrong_asset_id = "a_camera_wrong".to_string();
        {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some(wrong_asset_id.clone()),
                    cut_core::Asset {
                        full_file_digest: None,
                        path: canonical_video.display().to_string(),
                        hash: format!("sha256:{}", "b".repeat(64)),
                        probe: None,
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    Actor::system(),
                    None,
                )
                .unwrap();
        }
        if completed_track {
            let track_id = camera_track_id(&artifact);
            let added = dispatch(
                &state,
                "edit.add_track",
                json!({"kind": "video", "id": track_id}),
                Actor::system(),
            )
            .await;
            assert!(added.ok, "camera fixture track failed: {:?}", added.error);
            let inserted = dispatch(
                &state,
                "edit.insert",
                json!({
                    "asset": wrong_asset_id,
                    "track": track_id,
                    "at_ms": 100,
                    "src_range_ms": [0, 1000],
                    "ripple": false,
                }),
                Actor::system(),
            )
            .await;
            assert!(
                inserted.ok,
                "camera fixture clip insertion failed: {:?}",
                inserted.error
            );
        }
        (temp, state, artifact, canonical_video)
    }

    #[tokio::test]
    async fn camera_owner_rejects_same_path_assets_with_a_wrong_hash() {
        for completed_track in [false, true] {
            let (_temp, state, artifact, video_path) =
                wrong_hash_owner_fixture(completed_track).await;
            let error =
                durable_camera_owner(&state, &camera_track_id(&artifact), &video_path, &artifact)
                    .await
                    .expect_err(
                        "same-path asset with the wrong SHA-256 must not be reused or adopted",
                    );
            assert_eq!(error.code, error_codes::CONFLICT);
            assert_eq!(
                error.message,
                "the camera video conflicts with a file already in the project"
            );
            assert!(error
                .suggested_action
                .unwrap()
                .contains("restore the original camera video"));
        }
    }

    async fn placement_fixture() -> (
        tempfile::TempDir,
        AppState,
        record_core::CameraArtifact,
        PathBuf,
        String,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let state = AppState::new();
        let project_dir = temp.path().join("placement.cutproj");
        let created = dispatch(
            &state,
            "project.create",
            json!({"name":"placement", "dir":project_dir}),
            Actor::system(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let camera = temp.path().join("camera.mp4");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-nostats",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:size=320x240:rate=30:duration=1",
                "-pix_fmt",
                "yuv420p",
                "-y",
            ])
            .arg(&camera)
            .status()
            .unwrap();
        assert!(status.success());
        let camera = camera.canonicalize().unwrap();
        let hash = format!("{:x}", Sha256::digest(std::fs::read(&camera).unwrap()));
        let artifact = record_core::CameraArtifact::new(
            "capture_fixture",
            "camera_fixture",
            "camera/camera.mp4",
            CameraClockRange {
                first_frame_offset_ms: 100,
                end_frame_offset_ms: 1_100,
            },
            CameraMediaFacts {
                width: 320,
                height: 240,
                fps_num: 30,
                fps_den: 1,
                frame_count: 30,
                duration_ms: 1_000,
                sha256: hash,
            },
            CameraTerminalState::Complete,
        )
        .unwrap();
        {
            let mut guard = state.project.write().await;
            guard
                .as_mut()
                .unwrap()
                .record_import(
                    Some("screen_fixture".into()),
                    cut_core::Asset {
                        full_file_digest: None,
                        path: "screen.mp4".into(),
                        hash: "screen".into(),
                        probe: Some(json!({"duration_ms": 3000})),
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    Actor::system(),
                    None,
                )
                .unwrap();
        }
        let inserted = dispatch(&state, "edit.insert", json!({"asset":"screen_fixture", "track":"v1", "at_ms":0, "src_range_ms":[0,3000], "ripple":false}), Actor::system()).await;
        assert!(inserted.ok, "{:?}", inserted.error);
        let screen_clip = inserted.result.unwrap()["clip_id"]
            .as_str()
            .unwrap()
            .to_owned();
        (temp, state, artifact, camera, screen_clip)
    }

    #[tokio::test]
    async fn project_clock_longer_than_camera_file_cannot_extend_the_placed_look() {
        let (temp, state, mut artifact, camera, screen_clip) = placement_fixture().await;
        // The file is one second long. A received project can edit both
        // metadata durations to three seconds while keeping its SHA-256.
        artifact.clock.end_frame_offset_ms = 3_100;
        artifact.media.duration_ms = 3_000;
        artifact.validate().unwrap();
        let before = {
            let guard = state.project.read().await;
            let store = guard.as_ref().unwrap();
            let plan = record_core::EditPlan::empty(640, 360, 2_000, 30.0);
            let plan_path = temp.path().join("recording-plan.json");
            std::fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();
            let mut cuts = crate::screen_record::paused_take_guard::RecordedCameraCuts::default();
            cuts.cuts.push(record_recovery::SettingsCut {
                generation: 1,
                recorded_ms: 1_000,
                screen_source: None,
                screen_end: Some(record_recovery::ScreenEndCause::ChoseCameraOnly),
                camera_presentation: Some(record_recovery::RecordedCameraPresentation::Separate),
                camera_layout: None,
                camera_ended: false,
                microphone_enabled: None,
                system_audio_enabled: None,
            });
            let projection = crate::screen_record::camera_look::prepare(
                &store.dir,
                &store.project,
                temp.path(),
                plan_path,
                false,
                crate::screen_record::camera_look::CameraInputs {
                    mode: Some("separate"),
                    artifact: Some((&artifact, &camera)),
                    cuts: &cuts,
                },
            );
            assert!(matches!(projection, Err(error) if error.message.contains("timing exceeds")));
            serde_json::to_vec(&store.project).unwrap()
        };

        let error = place_camera_artifact(
            &state,
            &Actor::system(),
            Some(&screen_clip),
            "screen_fixture",
            Some((&camera, &artifact)),
            true,
            None,
        )
        .await
        .unwrap_err();
        assert!(error.message.contains("timing exceeds"), "{error}");
        let after = {
            let guard = state.project.read().await;
            serde_json::to_vec(&guard.as_ref().unwrap().project).unwrap()
        };
        assert_eq!(before, after, "the overstated camera changed the project");
    }

    #[tokio::test]
    async fn screen_record_camera_placement_undo_removes_camera_addition() {
        let (_temp, state, artifact, camera, screen_clip) = placement_fixture().await;
        let placed = place_camera_artifact(
            &state,
            &Actor::system(),
            Some(&screen_clip),
            "screen_fixture",
            Some((&camera, &artifact)),
            false,
            None,
        )
        .await
        .unwrap();
        let undone = dispatch(&state, "project.undo", json!({}), Actor::system()).await;
        assert!(undone.ok, "{:?}", undone.error);
        let guard = state.project.read().await;
        let project = &guard.as_ref().unwrap().project;
        let remaining = (
            project.find_clip(&screen_clip).is_some(),
            project
                .assets
                .contains_key(placed.asset_id.as_deref().unwrap()),
            project.track(placed.track_id.as_deref().unwrap()).is_some(),
            project
                .find_clip(placed.clip_id.as_deref().unwrap())
                .is_some(),
        );
        assert_eq!(
            remaining,
            (true, true, false, false),
            "remaining screen clip, camera asset (kept in Assets), track, clip after one undo"
        );
    }

    #[tokio::test]
    async fn screen_record_camera_failed_insert_leaves_project_unchanged() {
        let (_temp, state, artifact, camera, screen_clip) = placement_fixture().await;
        {
            let mut guard = state.project.write().await;
            guard
                .as_mut()
                .unwrap()
                .record_import(
                    Some("short_camera".into()),
                    cut_core::Asset {
                        full_file_digest: None,
                        path: camera.display().to_string(),
                        hash: camera_asset_hash(&artifact),
                        probe: Some(json!({"duration_ms": 1})),
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    Actor::system(),
                    None,
                )
                .unwrap();
        }
        let before = {
            let guard = state.project.read().await;
            serde_json::to_vec(&guard.as_ref().unwrap().project).unwrap()
        };
        let error = place_camera_artifact(
            &state,
            &Actor::system(),
            Some(&screen_clip),
            "screen_fixture",
            Some((&camera, &artifact)),
            false,
            None,
        )
        .await
        .expect_err("the known source interval exceeds the imported probe");
        assert_eq!(error.code, error_codes::INVALID_ARGS);
        let guard = state.project.read().await;
        assert_eq!(
            serde_json::to_vec(&guard.as_ref().unwrap().project).unwrap(),
            before,
            "failed camera insertion changed the project"
        );
    }

    #[tokio::test]
    async fn screen_record_recovered_camera_undo_redo_restores_project_file() {
        let (_temp, state, artifact, camera, screen_clip) = placement_fixture().await;
        let project_file = {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("recovered_camera".into()),
                    cut_core::Asset {
                        full_file_digest: None,
                        path: camera.display().to_string(),
                        hash: camera_asset_hash(&artifact),
                        probe: Some(json!({"duration_ms": 1000})),
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    Actor::system(),
                    None,
                )
                .unwrap();
            store.dir.join("project.json")
        };
        let placed = place_camera_artifact(
            &state,
            &Actor::system(),
            Some(&screen_clip),
            "screen_fixture",
            Some((&camera, &artifact)),
            false,
            None,
        )
        .await
        .unwrap();
        assert_eq!(placed.asset_id.as_deref(), Some("recovered_camera"));
        let original = std::fs::read(&project_file).unwrap();
        let undo = dispatch(&state, "project.undo", json!({}), Actor::system()).await;
        assert!(undo.ok, "{:?}", undo.error);
        let redo = dispatch(&state, "project.redo", json!({}), Actor::system()).await;
        assert!(redo.ok, "{:?}", redo.error);
        assert_eq!(
            std::fs::read(project_file).unwrap(),
            original,
            "redo must restore the exact project file"
        );
    }

    #[tokio::test]
    async fn screen_record_old_camera_journal_reopens_and_undoes() {
        let (_temp, state, artifact, camera, _screen_clip) = placement_fixture().await;
        let project_dir = {
            let mut guard = state.project.write().await;
            let store = guard.as_mut().unwrap();
            store
                .record_import(
                    Some("legacy_camera".into()),
                    cut_core::Asset {
                        full_file_digest: None,
                        path: camera.display().to_string(),
                        hash: camera_asset_hash(&artifact),
                        probe: Some(json!({"duration_ms":1000})),
                        transcript: None,
                        perception: None,
                        proxy: None,
                        filmstrip: None,
                    },
                    Actor::system(),
                    None,
                )
                .unwrap();
            store.dir.clone()
        };
        let track = camera_track_id(&artifact);
        for (verb, args) in [
            ("edit.add_track", json!({"kind":"video", "id":track})),
            ("edit.track_visible", json!({"track":track, "on":false})),
            (
                "edit.insert",
                json!({"asset":"legacy_camera", "track":track, "at_ms":100, "src_range_ms":[0,1000], "ripple":false}),
            ),
        ] {
            let reply = dispatch(&state, verb, args, Actor::system()).await;
            assert!(reply.ok, "{verb}: {:?}", reply.error);
        }
        let closed = dispatch(&state, "project.close", json!({}), Actor::system()).await;
        assert!(closed.ok, "{:?}", closed.error);
        let reopened = AppState::new();
        let opened = dispatch(
            &reopened,
            "project.open",
            json!({"path":project_dir}),
            Actor::system(),
        )
        .await;
        assert!(opened.ok, "{:?}", opened.error);
        let undo = dispatch(&reopened, "project.undo", json!({}), Actor::system()).await;
        assert!(undo.ok, "{:?}", undo.error);
        let guard = reopened.project.read().await;
        let project = &guard.as_ref().unwrap().project;
        assert!(project.assets.contains_key("legacy_camera"));
        assert!(project.track(&track).unwrap().clips.is_empty());
    }

    #[tokio::test]
    async fn screen_record_new_camera_undo_redo_restores_project_file() {
        let (_temp, state, artifact, camera, screen_clip) = placement_fixture().await;
        let placed = place_camera_artifact(
            &state,
            &Actor::system(),
            Some(&screen_clip),
            "screen_fixture",
            Some((&camera, &artifact)),
            false,
            None,
        )
        .await
        .unwrap();
        for _ in 0..1200 {
            if state.jobs.list().iter().all(|job| {
                !matches!(
                    job.state,
                    crate::jobs::JobState::Queued | crate::jobs::JobState::Running
                )
            }) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(
            state.jobs.list().iter().all(|job| !matches!(
                job.state,
                crate::jobs::JobState::Queued | crate::jobs::JobState::Running
            )),
            "camera import jobs did not finish"
        );
        let project_file = state
            .project
            .read()
            .await
            .as_ref()
            .unwrap()
            .dir
            .join("project.json");
        let original = std::fs::read(&project_file).unwrap();
        let undo = dispatch(&state, "project.undo", json!({}), Actor::system()).await;
        assert!(undo.ok, "{:?}", undo.error);
        {
            let guard = state.project.read().await;
            let project = &guard.as_ref().unwrap().project;
            assert!(
                project
                    .assets
                    .contains_key(placed.asset_id.as_deref().unwrap()),
                "the camera video stays in Assets after Undo"
            );
            assert!(project
                .find_clip(placed.clip_id.as_deref().unwrap())
                .is_none());
        }
        let redo = dispatch(&state, "project.redo", json!({}), Actor::system()).await;
        assert!(redo.ok, "{:?}", redo.error);
        assert_eq!(
            std::fs::read(project_file).unwrap(),
            original,
            "redo must restore the exact project file after camera analysis"
        );
    }

    #[tokio::test]
    async fn screen_record_camera_without_overlap_is_undoable_without_a_track() {
        let (_temp, state, mut artifact, camera, screen_clip) = placement_fixture().await;
        artifact.clock.first_frame_offset_ms = 4_000;
        artifact.clock.end_frame_offset_ms = 5_000;
        let history_before = state
            .project
            .read()
            .await
            .as_ref()
            .unwrap()
            .undo_history
            .clone();
        let placed = place_camera_artifact(
            &state,
            &Actor::system(),
            Some(&screen_clip),
            "screen_fixture",
            Some((&camera, &artifact)),
            false,
            None,
        )
        .await
        .unwrap();
        assert!(placed.clip_id.is_none());
        assert!(placed.track_id.is_none());
        // A camera outside the screen clip adds no timeline step: the camera
        // video waits in Assets and the screen clip's step stays the latest.
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        assert_eq!(store.undo_history, history_before);
        assert!(store
            .project
            .assets
            .contains_key(placed.asset_id.as_deref().unwrap()));
        assert!(store.project.find_clip(&screen_clip).is_some());
    }

    #[test]
    fn missing_camera_video_reports_distinct_cause_and_next_step() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("private-cam-root/missing.mp4");
        let art = artifact("cap_missing_cam", "cam_01");
        let err = verify_camera_source(&missing, &art).unwrap_err();
        assert_eq!(err.code, error_codes::IO);
        assert_eq!(err.message, "Cut could not check the saved camera video.");
        assert_ne!(err.cause, err.message);
        assert!(!serde_json::to_string(&err)
            .unwrap()
            .contains("private-cam-root"));
        assert!(
            err.suggested_action
                .as_deref()
                .is_some_and(|a| a.contains("camera video")),
            "{err:?}"
        );
    }

    #[test]
    fn remember_local_source_failure_logs_capture_id_and_kind() {
        use std::sync::{Arc, Mutex};
        use tracing::field::{Field, Visit};
        use tracing::span::{Attributes, Id, Record};
        use tracing::{Event, Metadata, Subscriber};

        const CHILD: &str = "CUT_CAMERA_LOG_TEST_CHILD";
        if std::env::var_os(CHILD).is_some() {
            #[derive(Clone, Default)]
            struct Capture(Arc<Mutex<Vec<Vec<String>>>>);

            struct FieldCollector(Vec<String>);
            impl Visit for FieldCollector {
                fn record_debug(&mut self, field: &Field, _value: &dyn std::fmt::Debug) {
                    self.0.push(field.name().to_string());
                }
            }

            impl Subscriber for Capture {
                fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
                    true
                }
                fn new_span(&self, _span: &Attributes<'_>) -> Id {
                    Id::from_u64(1)
                }
                fn record(&self, _span: &Id, _values: &Record<'_>) {}
                fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
                fn event(&self, event: &Event<'_>) {
                    let mut collector = FieldCollector(Vec::new());
                    event.record(&mut collector);
                    self.0.lock().unwrap().push(collector.0);
                }
                fn enter(&self, _span: &Id) {}
                fn exit(&self, _span: &Id) {}
            }

            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let capture = Capture::default();
            let _guard = tracing::subscriber::set_default(capture.clone());
            runtime.block_on(async {
                let (_temp, state, artifact, camera, _screen_clip) = placement_fixture().await;
                let prepared = prepare_camera_artifact(
                    &state,
                    &Actor::system(),
                    Some((&camera, &artifact)),
                    false,
                )
                .await
                .unwrap();
                assert!(prepared.is_some());
            });
            let events = capture.0.lock().unwrap().clone();
            let matching: Vec<&Vec<String>> = events
                .iter()
                .filter(|fields| fields.iter().any(|f| f == "capture_id"))
                .collect();
            assert_eq!(
                matching.len(),
                1,
                "expected 1 capture_id log event: {events:?}"
            );
            let non_id: Vec<&String> = matching[0]
                .iter()
                .filter(|f| *f != "capture_id" && *f != "message")
                .collect();
            assert_eq!(
                non_id.len(),
                1,
                "expected 1 diagnostic field with capture_id: {:?}",
                matching[0]
            );
            assert!(
                non_id[0] == "kind" || non_id[0] == "code",
                "unexpected diagnostic field: {:?}",
                matching[0]
            );
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let choices_file = dir.path().join("source-choices-v1");
        std::fs::write(&choices_file, b"file").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "dispatch::screen_record_handlers::camera_foundation::tests::remember_local_source_failure_logs_capture_id_and_kind",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("SHELLX_CUT_HOME", dir.path())
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "child failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
