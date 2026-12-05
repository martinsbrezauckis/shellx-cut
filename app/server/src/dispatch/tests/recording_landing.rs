//! A finished polished recording is ONE history step in every row: camera off,
//! in the picture, or on its own track; a new empty project or one with clips
//! and edits; with or without the take's events, clip markers, microphone and
//! system sound. One Undo gives back the timeline from before the recording,
//! one Redo the landed one, Restore this point reaches both, and the step
//! replays after a reopen. Each row prints `LANDED <row> <state>` so the landed
//! state can be compared with an earlier build.
use super::super::dispatch;
use super::test_actor;
use crate::state::AppState;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Camera {
    Off,
    InPicture,
    OwnTrack,
}

fn ffmpeg(inputs: &[&str], out: &Path) {
    let mut command = std::process::Command::new("ffmpeg");
    command.args(["-nostats", "-loglevel", "error"]);
    for input in inputs {
        command.args(["-f", "lavfi", "-i", input]);
    }
    if out.extension().is_some_and(|e| e == "mp4") {
        command.args(["-pix_fmt", "yuv420p"]);
    }
    let status = command.arg("-y").arg(out).status().unwrap();
    assert!(status.success(), "ffmpeg fixture {}", out.display());
}

const CAPTURE_ID: &str = "cap_landing";
const CAMERA_ID: &str = "camera_landing";

/// The capture folder a finished recording leaves behind.
fn capture(project_dir: &Path, camera: Camera, extras: bool) -> (PathBuf, PathBuf, PathBuf) {
    use sha2::{Digest, Sha256};
    let dir = crate::screen_record::screen_record_cache_dir(project_dir)
        .unwrap()
        .join(CAPTURE_ID);
    std::fs::create_dir_all(dir.join("camera")).unwrap();
    let source = dir.join("source.mp4");
    ffmpeg(&["testsrc=size=320x240:rate=30:duration=3"], &source);
    if extras {
        ffmpeg(
            &["sine=frequency=330:duration=3:sample_rate=48000"],
            &dir.join("mic.wav"),
        );
        ffmpeg(
            &["sine=frequency=440:duration=5:sample_rate=48000"],
            &dir.join("system.wav"),
        );
        std::fs::write(
            dir.join("system-audio.json"),
            br#"{"schema":"shellx-cut/system-audio-timing/1","first_packet_offset_ms":400}"#,
        )
        .unwrap();
        std::fs::write(dir.join("events.json"), b"[]").unwrap();
        let mut lines = String::new();
        for (index, (t_ms, label)) in [(750u64, "Step 1"), (2_200, "Step 2")].iter().enumerate() {
            let event = json!({"logical_ts": index + 1, "t_ms": t_ms, "source": "recording", "kind": "marker", "label": label});
            lines.push_str(
                &json!({"version": 1, "logical_ts": index + 1, "event": event}).to_string(),
            );
            lines.push('\n');
        }
        std::fs::write(dir.join("studio-events.jsonl"), lines).unwrap();
    }
    if camera != Camera::Off {
        let video = dir.join("camera/camera.mp4");
        ffmpeg(&["color=c=red:size=320x240:rate=30:duration=1"], &video);
        let hash = format!("{:x}", Sha256::digest(std::fs::read(&video).unwrap()));
        std::fs::write(dir.join("project.json"), serde_json::to_vec(&json!({
            "source_video": source.display().to_string(),
            "camera_artifact": {"schema":"shellx-record/camera-artifact/1", "capture_id":CAPTURE_ID, "artifact_id":CAMERA_ID, "video":"camera/camera.mp4", "clock":{"first_frame_offset_ms":500,"end_frame_offset_ms":1500}, "media":{"width":320,"height":240,"fps_num":30,"fps_den":1,"frame_count":30,"duration_ms":1000,"sha256":hash}, "terminal_state":"complete"}
        })).unwrap()).unwrap();
    }
    let plan = dir.join("plan.json");
    std::fs::write(
        &plan,
        serde_json::to_vec(&record_core::EditPlan::empty(320, 240, 3000, 30.0)).unwrap(),
    )
    .unwrap();
    (dir, source, plan)
}

/// A completed two-second screen take with a longer, separate camera and a
/// wall-clock microphone WAV. The one-second pause is removed from the WAV.
fn paused_camera_tail_capture(
    project_dir: &Path,
    camera_ms: u64,
    mic_wall_ms: u64,
) -> (PathBuf, PathBuf, PathBuf) {
    paused_camera_tail_capture_with_stop(project_dir, camera_ms, mic_wall_ms, 0, false)
}

fn paused_camera_tail_capture_with_stop(
    project_dir: &Path,
    camera_ms: u64,
    mic_wall_ms: u64,
    camera_start_ms: u64,
    mic_at_stop: bool,
) -> (PathBuf, PathBuf, PathBuf) {
    use record_recovery::{
        CaptureStart, ManifestOwner, RecordedCameraPresentation, RecoveryReceipt, RecoveryState,
        ScreenEndCause, SettingsCut,
    };
    use sha2::{Digest, Sha256};

    let dir = crate::screen_record::screen_record_cache_dir(project_dir)
        .unwrap()
        .join(CAPTURE_ID);
    std::fs::create_dir_all(dir.join("camera")).unwrap();
    let staged = dir.join("producer-source.mp4");
    ffmpeg(&["testsrc=size=320x240:rate=30:duration=2"], &staged);
    let source = dir.join("source.mp4");
    let camera = dir.join("camera/camera.mp4");
    ffmpeg(
        &[&format!(
            "color=c=red:size=320x240:rate=30:duration={}",
            camera_ms / 1000
        )],
        &camera,
    );
    let mic = dir.join("mic.wav");
    ffmpeg(
        &[&format!(
            "sine=frequency=330:sample_rate=48000:duration={},aformat=channel_layouts=stereo",
            mic_wall_ms / 1000
        )],
        &mic,
    );

    let mut owner = ManifestOwner::begin(&dir, CaptureStart::new(CAPTURE_ID, 15_000)).unwrap();
    let checkpoint = owner.begin_segment(0, 0).unwrap();
    std::fs::copy(&staged, &checkpoint).unwrap();
    let ffmpeg_path = cut_media::toolpath::ffmpeg();
    let ffprobe_path = cut_media::toolpath::ffprobe();
    let media = record_recovery::verify_media(
        &ffmpeg_path.to_string_lossy(),
        &ffprobe_path.to_string_lossy(),
        &checkpoint,
    )
    .unwrap();
    owner
        .publish(
            0,
            &checkpoint,
            record_recovery::CheckpointFacts {
                start_ms: 0,
                end_ms: 2_000,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            media,
        )
        .unwrap();
    owner.pause_start(2_000).unwrap();
    owner
        .resume_camera_segment(
            3_000,
            1,
            Some(SettingsCut {
                generation: 1,
                recorded_ms: 2_000,
                screen_source: None,
                screen_end: Some(ScreenEndCause::ChoseCameraOnly),
                camera_presentation: Some(RecordedCameraPresentation::Separate),
                camera_layout: None,
                camera_ended: false,
                microphone_enabled: Some(true),
                system_audio_enabled: Some(false),
            }),
        )
        .unwrap();
    owner
        .publish_receipt(RecoveryReceipt {
            state: RecoveryState::Complete,
            recovered_segments: 1,
            lost_tail_ms: Some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: Some(0),
            audio_first_packet_offset_ms: None,
            source: Some("source.mp4".into()),
            note: "completed camera-only take".into(),
        })
        .unwrap();
    let manifest = owner.manifest().clone();
    drop(owner);
    record_recovery::publish_verified_source(&staged, &source, &manifest).unwrap();
    let mic_hash = format!("{:x}", Sha256::digest(std::fs::read(&mic).unwrap()));
    assert!(cut_media::cache_trust::remember_bound_hash(
        &mic,
        &format!(
            "shellx-cut/camera-tail-mic/1:{}{}",
            record_recovery::paused_source_binding(&dir, &manifest).unwrap(),
            if mic_at_stop { ":at-stop" } else { "" }
        ),
        &mic_hash,
    ));
    let camera_hash = format!("{:x}", Sha256::digest(std::fs::read(&camera).unwrap()));
    std::fs::write(
        dir.join("project.json"),
        serde_json::to_vec(&json!({
            "source_video": source.display().to_string(),
            "camera_artifact": {
                "schema": "shellx-record/camera-artifact/1",
                "capture_id": CAPTURE_ID,
                "artifact_id": CAMERA_ID,
                "video": "camera/camera.mp4",
                "clock": {"first_frame_offset_ms": camera_start_ms, "end_frame_offset_ms": camera_start_ms + camera_ms},
                "media": {"width": 320, "height": 240, "fps_num": 30, "fps_den": 1,
                    "frame_count": camera_ms / 1000 * 30, "duration_ms": camera_ms, "sha256": camera_hash},
                "terminal_state": "complete"
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let plan = dir.join("plan.json");
    std::fs::write(
        &plan,
        serde_json::to_vec(&record_core::EditPlan::empty(320, 240, 2_000, 30.0)).unwrap(),
    )
    .unwrap();
    (dir, source, plan)
}

fn polish_args(source: &Path, plan: &Path, camera: Camera) -> Value {
    let mut args = json!({"source": source, "plan": plan});
    match camera {
        Camera::Off => {}
        Camera::InPicture => args["camera"] = json!("baked"),
        Camera::OwnTrack => args["camera"] = json!("separate"),
    }
    args
}

async fn call(state: &AppState, verb: &str, args: Value) -> Value {
    let reply = dispatch(state, verb, args, test_actor()).await;
    assert!(reply.ok, "{verb}: {:?}", reply.error);
    reply.result.unwrap_or_default()
}

async fn settle(state: &AppState) {
    use crate::jobs::JobState;
    let busy = |state: &AppState| {
        state
            .jobs
            .list()
            .iter()
            .any(|job| matches!(job.state, JobState::Queued | JobState::Running))
    };
    for _ in 0..1200 {
        if !busy(state) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("jobs did not finish");
}

async fn new_project(root: &Path, existing: bool) -> (AppState, PathBuf) {
    let state = AppState::new();
    call(
        &state,
        "project.create",
        json!({"name": "landing", "dir": root.join("landing.cutproj")}),
    )
    .await;
    if existing {
        let older = root.join("older.mp4");
        ffmpeg(
            &[
                "testsrc2=size=640x360:rate=25:duration=2",
                "sine=frequency=220:duration=2",
            ],
            &older,
        );
        call(&state, "media.import", json!({"path": older})).await;
        settle(&state).await;
        call(
            &state,
            "edit.add_marker",
            json!({"at_ms": 100, "label": "older edit"}),
        )
        .await;
    }
    let dir = state.project.read().await.as_ref().unwrap().dir.clone();
    (state, dir)
}

/// Tracks, clips, markers, takes and the project format.
async fn timeline(state: &AppState) -> String {
    let guard = state.project.read().await;
    let project = &guard.as_ref().unwrap().project;
    let mut value = cut_core::timeline_snapshot(project).args;
    value["format"] = json!([
        project.settings.width,
        project.settings.height,
        project.settings.fps
    ]);
    value.to_string()
}

async fn history(state: &AppState) -> (Vec<String>, usize) {
    let guard = state.project.read().await;
    let store = guard.as_ref().unwrap();
    (store.undo_history.clone(), store.undo_pos)
}

async fn landed_state(state: &AppState, root: &Path) -> String {
    let guard = state.project.read().await;
    let project = &guard.as_ref().unwrap().project;
    let assets: Vec<(String, String)> = project
        .assets
        .iter()
        .map(|(id, asset)| (id.clone(), asset.path.clone()))
        .collect();
    let mut value = cut_core::timeline_snapshot(project).args;
    value["format"] = json!([
        project.settings.width,
        project.settings.height,
        project.settings.fps
    ]);
    value["assets"] = json!(assets);
    value
        .to_string()
        .replace(&root.display().to_string(), "<root>")
}

fn on_big_stack(test: impl std::future::Future<Output = ()> + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(test)
        })
        .unwrap()
        .join()
        .unwrap();
}

fn row(camera: Camera, existing: bool, extras: bool) {
    on_big_stack(async move {
        let name = format!(
            "{camera:?}/{}/{}",
            if existing { "existing" } else { "empty" },
            if extras { "events+sound" } else { "plain" }
        );
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (state, dir) = new_project(&root, existing).await;
        let (_capture, source, plan) = capture(&dir, camera, extras);
        let before = timeline(&state).await;
        let (before_ids, _) = history(&state).await;
        let reply = call(
            &state,
            "screen_record.polish",
            polish_args(&source, &plan, camera),
        )
        .await;
        settle(&state).await;
        eprintln!("LANDED {name} {}", landed_state(&state, &root).await);
        let landed = timeline(&state).await;
        assert_ne!(landed, before, "{name}: the recording landed");
        assert_eq!(
            reply["camera_clip_id"].is_string(),
            camera != Camera::Off,
            "{name}: {reply}"
        );
        if extras {
            assert!(reply["system_clip_id"].is_string(), "{name}: {reply}");
            assert_eq!(reply["clip_markers_added"], 2, "{name}: {reply}");
            assert_eq!(
                state
                    .project
                    .read()
                    .await
                    .as_ref()
                    .unwrap()
                    .project
                    .recordings
                    .len(),
                1,
                "{name}"
            );
        }

        // Recording imports keep the stable kind and identify their purpose to people.
        let recording_jobs: Vec<_> = state
            .jobs
            .list()
            .into_iter()
            .filter(|job| {
                job.kind == "import_chain"
                    && job.result.as_ref().is_some_and(|result| {
                        result["placement"]["reason"]
                            .as_str()
                            .is_some_and(|reason| {
                                reason.contains("the recording places it on the timeline itself")
                            })
                    })
            })
            .collect();
        assert!(!recording_jobs.is_empty());
        assert!(recording_jobs
            .iter()
            .all(|job| serde_json::to_value(job).unwrap()["display_name"]
                == "Adding recording to the project"));

        // Every import job the landing started says the recording places
        // its file, never "never placed automatically".
        let reasons: Vec<String> = state
            .jobs
            .list()
            .into_iter()
            .filter(|job| job.kind == "import_chain")
            .filter_map(|job| job.result)
            .filter(|result| result["placement"]["placed"] == json!(false))
            .map(|result| {
                result["placement"]["reason"]
                    .as_str()
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        let expected = 1 + usize::from(camera != Camera::Off) + usize::from(extras);
        assert_eq!(reasons.len(), expected, "{name}: {reasons:?}");
        assert!(
            reasons
                .iter()
                .all(|reason| reason.contains("the recording places it on the timeline itself")),
            "{name}: {reasons:?}"
        );

        // Exactly one new history step, named in plain words.
        let (ids, pos) = history(&state).await;
        assert_eq!(
            ids.len(),
            before_ids.len() + 1,
            "{name}: one history step, got {ids:?} after {before_ids:?}"
        );
        assert_eq!(
            &ids[..before_ids.len()],
            &before_ids[..],
            "{name}: older history kept"
        );
        assert_eq!(pos, ids.len() - 1);
        {
            let guard = state.project.read().await;
            let ops = guard.as_ref().unwrap().log.read_all().unwrap();
            let op = ops.iter().find(|op| op.op_id == ids[pos]).unwrap();
            assert_eq!(
                (op.verb.as_str(), op.rationale.as_deref()),
                ("edit.insert", Some("Recording added")),
                "{name}"
            );
            // The real step count stays within the 16 the replay cap is
            // derived from (the cap itself is 64).
            let steps = op
                .effects
                .iter()
                .find_map(|effect| effect.detail.get("recording_landing"))
                .and_then(|detail| detail["steps"].as_array())
                .map(Vec::len)
                .unwrap();
            eprintln!("LANDING-STEPS {name} {steps}");
            assert!((1..=16).contains(&steps), "{name}: {steps} steps");
        }

        // One Undo gives back the timeline before; Assets and files stay.
        call(&state, "project.undo", json!({})).await;
        let mut undone = timeline(&state).await;
        if !existing {
            // The adopted first-clip format is project metadata, as for any first import.
            undone = undone.replace("\"format\":[320,240,30.0]", "\"format\":[1920,1080,30.0]");
        }
        assert_eq!(
            undone, before,
            "{name}: one undo removes the whole recording"
        );
        {
            let guard = state.project.read().await;
            let assets = &guard.as_ref().unwrap().project.assets;
            for key in ["asset_id", "camera_asset_id"] {
                if let Some(id) = reply[key].as_str() {
                    assert!(assets.contains_key(id), "{name}: {key} stays in Assets");
                }
            }
        }
        assert!(source.exists() && PathBuf::from(reply["baked"].as_str().unwrap()).exists());
        call(&state, "project.redo", json!({})).await;
        assert_eq!(
            timeline(&state).await,
            landed,
            "{name}: one redo restores all of it"
        );

        // Restore this point, before and after the recording.
        call(&state, "project.revert", json!({"to": ids[pos - 1]})).await;
        let reverted = timeline(&state).await;
        assert!(
            !reverted.contains(&reply["asset_id"].to_string()),
            "{name}: revert before"
        );
        call(&state, "project.revert", json!({"to": ids[pos]})).await;
        assert_eq!(timeline(&state).await, landed, "{name}: revert after");

        // Save, close, reopen: the same state and the same single step.
        let history_live = history(&state).await;
        call(&state, "project.close", json!({})).await;
        let reopened = AppState::new();
        call(&reopened, "project.open", json!({"path": dir})).await;
        assert_eq!(
            timeline(&reopened).await,
            landed,
            "{name}: replay after reopen"
        );
        assert_eq!(
            history(&reopened).await,
            history_live,
            "{name}: history after reopen"
        );
        call(&reopened, "project.undo", json!({})).await;
        let reopened_undone = timeline(&reopened).await;
        assert!(
            !reopened_undone.contains(&reply["asset_id"].to_string()),
            "{name}: undo after reopen"
        );
        settle(&reopened).await;
    });
}

#[test]
fn recording_landing_camera_off_empty_plain() {
    row(Camera::Off, false, false);
}
#[test]
fn recording_landing_camera_off_empty_events_and_sound() {
    row(Camera::Off, false, true);
}
#[test]
fn recording_landing_camera_off_existing_plain() {
    row(Camera::Off, true, false);
}
#[test]
fn recording_landing_camera_off_existing_events_and_sound() {
    row(Camera::Off, true, true);
}
#[test]
fn recording_landing_camera_in_picture_empty_plain() {
    row(Camera::InPicture, false, false);
}
#[test]
fn recording_landing_camera_in_picture_empty_events_and_sound() {
    row(Camera::InPicture, false, true);
}
#[test]
fn recording_landing_camera_in_picture_existing_plain() {
    row(Camera::InPicture, true, false);
}
#[test]
fn recording_landing_camera_in_picture_existing_events_and_sound() {
    row(Camera::InPicture, true, true);
}
#[test]
fn recording_landing_camera_own_track_empty_plain() {
    row(Camera::OwnTrack, false, false);
}
#[test]
fn recording_landing_camera_own_track_empty_events_and_sound() {
    row(Camera::OwnTrack, false, true);
}
#[test]
fn recording_landing_camera_own_track_existing_plain() {
    row(Camera::OwnTrack, true, false);
}
#[test]
fn recording_landing_camera_own_track_existing_events_and_sound() {
    row(Camera::OwnTrack, true, true);
}

fn camera_tail_microphone_landing(mic_wall_ms: u64, expected_mic_ms: u64) {
    on_big_stack(async move {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (state, dir) = new_project(&root, false).await;
        // The camera is deliberately longer than the microphone. Neither the
        // short screen nor the longer camera may supply the microphone extent.
        let (capture_dir, source, plan) = paused_camera_tail_capture(&dir, 7_000, mic_wall_ms);
        let before = timeline(&state).await;
        let before_history = history(&state).await;
        let reply = call(
            &state,
            "screen_record.polish",
            polish_args(&source, &plan, Camera::OwnTrack),
        )
        .await;
        settle(&state).await;
        let compacted = capture_dir.join("mic-paused.wav");
        let wav = hound::WavReader::open(&compacted).unwrap();
        assert_eq!(
            u64::from(wav.duration()) * 1_000 / u64::from(wav.spec().sample_rate),
            expected_mic_ms
        );
        {
            let guard = state.project.read().await;
            let project = &guard.as_ref().unwrap().project;
            let screen = project
                .track("v1")
                .unwrap()
                .clips
                .iter()
                .find_map(|clip| match clip {
                    cut_core::Clip::Media(media)
                        if media.id == reply["clip_id"].as_str().unwrap() =>
                    {
                        Some(media)
                    }
                    _ => None,
                })
                .unwrap();
            assert!(
                screen.src_out_ms <= 2_100,
                "screen source stays short: {screen:?}"
            );
            let camera = project
                .track(reply["camera_track_id"].as_str().unwrap())
                .unwrap()
                .clips
                .iter()
                .find_map(|clip| match clip {
                    cut_core::Clip::Media(media)
                        if media.id == reply["camera_clip_id"].as_str().unwrap() =>
                    {
                        Some(media)
                    }
                    _ => None,
                })
                .unwrap();
            assert_eq!(camera.src_out_ms - camera.src_in_ms, 7_000);
            let audio = project
                .track("a1t")
                .unwrap()
                .clips
                .iter()
                .find_map(|clip| match clip {
                    cut_core::Clip::Media(media) => Some(media),
                    _ => None,
                })
                .expect("A1 carries the independent camera-tail microphone");
            assert_eq!((audio.src_in_ms, audio.src_out_ms), (0, expected_mic_ms));
            assert_eq!(
                std::fs::canonicalize(&project.assets[&audio.asset].path).unwrap(),
                compacted.canonicalize().unwrap(),
                "A1 uses the pause-compacted WAV rather than the short screen bake"
            );
        }
        let (ids, _) = history(&state).await;
        assert_eq!(ids.len(), before_history.0.len() + 1);
        call(&state, "project.undo", json!({})).await;
        let mut undone = timeline(&state).await;
        undone = undone.replace("\"format\":[320,240,30.0]", "\"format\":[1920,1080,30.0]");
        assert_eq!(
            undone, before,
            "one Undo removes screen, camera and microphone"
        );
    });
}

#[test]
fn camera_only_tail_places_verified_compacted_microphone_past_screen_end() {
    camera_tail_microphone_landing(7_000, 6_000);
}

#[test]
fn camera_only_tail_microphone_stops_at_shorter_verified_wav() {
    camera_tail_microphone_landing(5_000, 4_000);
}

#[test]
fn camera_only_tail_verified_stop_caps_camera_frame_overhang() {
    on_big_stack(async {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (state, dir) = new_project(&root, false).await;
        // The last camera frame runs 21 ms past the producer's actual Stop.
        // Its file and artifact stay complete, while the placed clip ends at
        // the independently proven microphone/Stop boundary.
        let (capture_dir, source, plan) =
            paused_camera_tail_capture_with_stop(&dir, 6_000, 7_000, 21, true);
        let reply = call(
            &state,
            "screen_record.polish",
            polish_args(&source, &plan, Camera::OwnTrack),
        )
        .await;
        settle(&state).await;
        let guard = state.project.read().await;
        let project = &guard.as_ref().unwrap().project;
        let camera_track = project
            .track(reply["camera_track_id"].as_str().unwrap())
            .unwrap();
        let camera = camera_track
            .clips
            .iter()
            .find_map(|clip| match clip {
                cut_core::Clip::Media(media)
                    if media.id == reply["camera_clip_id"].as_str().unwrap() =>
                {
                    Some(media)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!((camera.src_in_ms, camera.src_out_ms), (0, 5_979));
        assert_eq!(
            camera_track
                .clips
                .iter()
                .map(cut_core::Clip::timeline_duration_ms)
                .sum::<u64>(),
            6_000,
            "the camera track ends at true Stop"
        );
        assert_eq!(
            std::fs::canonicalize(&project.assets[&camera.asset].path).unwrap(),
            capture_dir
                .join("camera/camera.mp4")
                .canonicalize()
                .unwrap(),
            "the full recorded camera file stays as the source asset"
        );
        let audio_track = project.track("a1t").unwrap();
        let mic = audio_track
            .clips
            .iter()
            .find_map(|clip| match clip {
                cut_core::Clip::Media(media) => Some(media),
                _ => None,
            })
            .unwrap();
        assert_eq!((mic.src_in_ms, mic.src_out_ms), (0, 6_000));
        assert_eq!(
            audio_track
                .clips
                .iter()
                .map(cut_core::Clip::timeline_duration_ms)
                .sum::<u64>(),
            6_000,
            "A1 reaches true Stop with the camera"
        );
        assert_eq!(
            std::fs::canonicalize(&project.assets[&mic.asset].path).unwrap(),
            capture_dir.join("mic-paused.wav").canonicalize().unwrap()
        );
    });
}

#[test]
fn changed_camera_tail_microphone_cannot_extend_a1() {
    on_big_stack(async {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (state, dir) = new_project(&root, false).await;
        let (capture_dir, source, plan) = paused_camera_tail_capture(&dir, 7_000, 7_000);
        let mic = capture_dir.join("mic.wav");
        let mut bytes = std::fs::read(&mic).unwrap();
        let sample = bytes.len() - 2;
        bytes[sample] ^= 1;
        std::fs::write(&mic, bytes).unwrap();
        let before = timeline(&state).await;
        let before_history = history(&state).await;
        let reply = dispatch(
            &state,
            "screen_record.polish",
            polish_args(&source, &plan, Camera::OwnTrack),
            test_actor(),
        )
        .await;
        let error = reply
            .error
            .expect("changed microphone bytes must be refused");
        assert!(
            format!("{} {}", error.message, error.cause)
                .to_ascii_lowercase()
                .contains("microphone"),
            "{error:?}"
        );
        settle(&state).await;
        assert_eq!(timeline(&state).await, before, "no partial timeline edit");
        assert_eq!(history(&state).await, before_history, "no undo step");
        let guard = state.project.read().await;
        let project = &guard.as_ref().unwrap().project;
        assert!(
            project
                .tracks
                .iter()
                .filter(|track| track.kind == cut_core::TrackKind::Audio)
                .all(|track| {
                    track.clips.iter().all(|clip| match clip {
                        cut_core::Clip::Media(media) => media.src_out_ms <= 2_100,
                        _ => true,
                    })
                }),
            "changed microphone bytes must not yield an extended audio clip"
        );
        assert!(
            source.is_file() && mic.is_file() && capture_dir.join("camera/camera.mp4").is_file(),
            "all original parts of the take remain recoverable"
        );
    });
}

/// The own camera track the landing would use, created and locked first, so
/// the camera step fails after the screen clip was staged.
#[test]
fn recording_landing_failed_camera_placement_leaves_no_step() {
    on_big_stack(async {
        use sha2::{Digest, Sha256};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (state, dir) = new_project(&root, true).await;
        let (capture_dir, source, plan) = capture(&dir, Camera::OwnTrack, true);
        // The camera track identity: schema, capture and artifact ids (camera_foundation).
        let identity = [
            b"shellx-record/camera-artifact/1".as_slice(),
            &[0],
            CAPTURE_ID.as_bytes(),
            &[0],
            CAMERA_ID.as_bytes(),
        ]
        .concat();
        let digest = format!("{:x}", Sha256::digest(identity));
        let track = format!("Camera_{}", &digest[..32]);
        call(
            &state,
            "edit.add_track",
            json!({"kind": "video", "id": track}),
        )
        .await;
        call(
            &state,
            "edit.track_lock",
            json!({"track": track, "on": true}),
        )
        .await;
        let before = timeline(&state).await;
        let before_history = history(&state).await;
        let reply = dispatch(
            &state,
            "screen_record.polish",
            polish_args(&source, &plan, Camera::OwnTrack),
            test_actor(),
        )
        .await;
        let error = reply
            .error
            .expect("the locked camera track refuses the recording");
        assert_eq!(error.code, cut_core::error_codes::CONFLICT, "{error:?}");
        assert!(
            error.message.contains("Nothing was added to the timeline"),
            "{error:?}"
        );
        assert!(
            [&error.message, &error.cause]
                .into_iter()
                .chain(error.suggested_action.iter())
                .all(|text| !text.contains(capture_dir.to_string_lossy().as_ref())),
            "the recording folder must stay private: {error:?}"
        );
        assert!(
            error.cause.contains("is locked"),
            "the cause stays the lock's own: {error:?}"
        );
        assert!(error.suggested_action.is_some(), "{error:?}");
        settle(&state).await;
        assert_eq!(timeline(&state).await, before, "no partial timeline change");
        assert_eq!(history(&state).await, before_history, "no history step");
        assert!(source.exists() && capture_dir.join("camera/camera.mp4").exists());
    });
}

/// A missing camera video refuses before anything is prepared.
#[test]
fn recording_landing_missing_camera_file_leaves_no_step() {
    on_big_stack(async {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (state, dir) = new_project(&root, false).await;
        let (capture_dir, source, plan) = capture(&dir, Camera::OwnTrack, false);
        std::fs::remove_file(capture_dir.join("camera/camera.mp4")).unwrap();
        let before = timeline(&state).await;
        let before_history = history(&state).await;
        let reply = dispatch(
            &state,
            "screen_record.polish",
            polish_args(&source, &plan, Camera::OwnTrack),
            test_actor(),
        )
        .await;
        let error = reply.error.expect("a missing camera video refuses");
        assert!(
            !error.cause.is_empty() && error.suggested_action.is_some(),
            "{error:?}"
        );
        settle(&state).await;
        assert_eq!(timeline(&state).await, before);
        assert_eq!(history(&state).await, before_history);
    });
}

/// An edit made while the recording's files are prepared is its own earlier
/// step and survives an Undo of the recording.
#[test]
fn recording_landing_keeps_an_edit_made_during_preparation() {
    on_big_stack(async {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (state, dir) = new_project(&root, false).await;
        let (capture_dir, source, plan) = capture(&dir, Camera::OwnTrack, true);
        let system = capture_dir.join("system.wav").canonicalize().unwrap();
        crate::dispatch::media::delay_probe_of(
            system.clone(),
            std::time::Duration::from_millis(2_500),
        );
        let before_history = history(&state).await;
        let polish = dispatch(
            &state,
            "screen_record.polish",
            polish_args(&source, &plan, Camera::OwnTrack),
            test_actor(),
        );
        let edit = async {
            for _ in 0..600 {
                let registered = state
                    .project
                    .read()
                    .await
                    .as_ref()
                    .unwrap()
                    .project
                    .assets
                    .values()
                    .any(|a| Path::new(&a.path) == system);
                if registered {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            let on_timeline = state
                .project
                .read()
                .await
                .as_ref()
                .unwrap()
                .project
                .tracks
                .iter()
                .any(|t| !t.clips.is_empty());
            assert!(
                !on_timeline,
                "the timeline is untouched while the recording is prepared"
            );
            call(
                &state,
                "edit.add_marker",
                json!({"at_ms": 1_000, "label": "made meanwhile"}),
            )
            .await;
        };
        let (reply, ()) = tokio::join!(polish, edit);
        assert!(reply.ok, "{:?}", reply.error);
        settle(&state).await;
        let (ids, _) = history(&state).await;
        assert_eq!(
            ids.len(),
            before_history.0.len() + 2,
            "the edit and the recording are two steps"
        );
        call(&state, "project.undo", json!({})).await;
        let after_undo = timeline(&state).await;
        assert!(
            after_undo.contains("made meanwhile"),
            "the edit survives undo of the recording"
        );
        assert!(
            !after_undo.contains("\"clips\":[{"),
            "the recording is gone: {after_undo}"
        );
        call(&state, "project.undo", json!({})).await;
        assert!(!timeline(&state).await.contains("made meanwhile"));
    });
}

/// A person cancels the system sound's import while the recording is being
/// prepared: the landing stops with that job's own refusal and the timeline
/// and history stay exactly as they were.
#[test]
fn recording_landing_cancelled_import_leaves_no_step() {
    on_big_stack(async {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (state, dir) = new_project(&root, true).await;
        let (capture_dir, source, plan) = capture(&dir, Camera::Off, true);
        let system = capture_dir.join("system.wav").canonicalize().unwrap();
        crate::dispatch::media::delay_probe_of(
            system.clone(),
            std::time::Duration::from_millis(3_000),
        );
        let before = timeline(&state).await;
        let before_history = history(&state).await;
        let polish = dispatch(
            &state,
            "screen_record.polish",
            polish_args(&source, &plan, Camera::Off),
            test_actor(),
        );
        let cancel = async {
            let mut job = None;
            for _ in 0..600 {
                let registered = state
                    .project
                    .read()
                    .await
                    .as_ref()
                    .unwrap()
                    .project
                    .assets
                    .values()
                    .any(|a| Path::new(&a.path) == system);
                job = state
                    .jobs
                    .list()
                    .into_iter()
                    .find(|j| {
                        j.kind == "import_chain"
                            && matches!(
                                j.state,
                                crate::jobs::JobState::Running | crate::jobs::JobState::Queued
                            )
                    })
                    .map(|j| j.job_id);
                if registered && job.is_some() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            call(
                &state,
                "jobs.cancel",
                json!({"job_id": job.expect("the system sound import is running")}),
            )
            .await;
        };
        let (reply, ()) = tokio::join!(polish, cancel);
        let error = reply
            .error
            .expect("a cancelled import stops the recording landing");
        assert!(
            error
                .message
                .starts_with("System audio could not be imported"),
            "{error:?}"
        );
        assert!(error.suggested_action.is_some(), "{error:?}");
        settle(&state).await;
        assert_eq!(timeline(&state).await, before, "no partial timeline change");
        assert_eq!(history(&state).await, before_history, "no history step");
        assert!(source.exists() && system.exists());
    });
}

/// RAW MP4 "Add to timeline" as `ui/src/panels/Record/addRawRecordingToTimeline.ts`
/// calls the verbs: `media.import {proxy:false}`, then (only when no clip
/// appeared) one linked placement at the end of the video track. Prints the
/// number of history steps each case makes; each must be one.
#[test]
fn recording_raw_mp4_add_to_timeline_history_steps() {
    on_big_stack(async {
        let mut split = Vec::new();
        for (existing, with_sound) in [(false, false), (false, true), (true, false), (true, true)] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let (state, _dir) = new_project(&root, existing).await;
            let raw = root.join("raw.mp4");
            let mut inputs = vec!["testsrc=size=320x240:rate=30:duration=3"];
            if with_sound {
                inputs.push("sine=frequency=330:duration=3");
            }
            ffmpeg(&inputs, &raw);
            let before = history(&state).await.0.len();
            let imported = call(&state, "media.import", json!({"path": raw, "proxy": false})).await;
            settle(&state).await;
            let asset = imported["asset_id"].as_str().unwrap().to_string();
            let placed = {
                let guard = state.project.read().await;
                guard.as_ref().unwrap().project.tracks.iter().any(|t| {
                    t.clips
                        .iter()
                        .any(|c| matches!(c, cut_core::Clip::Media(m) if m.asset == asset))
                })
            };
            if !placed {
                let end = {
                    let guard = state.project.read().await;
                    let project = &guard.as_ref().unwrap().project;
                    project
                        .track("v1")
                        .map(|t| {
                            t.clips
                                .iter()
                                .map(cut_core::Clip::timeline_duration_ms)
                                .sum::<u64>()
                        })
                        .unwrap_or(0)
                };
                let verb = if with_sound {
                    "edit.insert_linked"
                } else {
                    "edit.insert"
                };
                let mut args = json!({"asset": asset, "at_ms": end, "ripple": true, "rationale": "add the saved raw recording to the timeline"});
                if with_sound {
                    args["video_track"] = json!("v1");
                    args["audio_track"] = json!("a1t");
                } else {
                    args["track"] = json!("v1");
                }
                call(&state, verb, args).await;
            }
            let steps = history(&state).await.0.len() - before;
            eprintln!(
                "RAWMP4 project={} sound={with_sound} auto_placed={placed} history_steps={steps}",
                if existing { "existing" } else { "empty" }
            );
            if steps != 1 {
                split.push(format!(
                    "existing={existing} sound={with_sound}: {steps} steps"
                ));
                continue;
            }
            call(&state, "project.undo", json!({})).await;
            let left = {
                let guard = state.project.read().await;
                guard.as_ref().unwrap().project.tracks.iter().any(|t| {
                    t.clips
                        .iter()
                        .any(|c| matches!(c, cut_core::Clip::Media(m) if m.asset == asset))
                })
            };
            assert!(
                !left,
                "one undo takes the whole raw recording off the timeline"
            );
        }
        assert!(
            split.is_empty(),
            "a raw recording added to the timeline is one Undo step: {split:?}"
        );
    });
}

#[tokio::test]
async fn recording_import_survives_failing_later_job_write() {
    struct HookGuard(PathBuf);
    impl Drop for HookGuard {
        fn drop(&mut self) {
            crate::dispatch::media::clear_after_initial_import_job_admission_hook(&self.0);
        }
    }

    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("rec-admission.cutproj");
    let source = root.path().join("recording.mp4");
    ffmpeg(&["testsrc=size=320x240:rate=30:duration=1"], &source);
    let canonical_source = source.canonicalize().unwrap();

    let state = AppState::new();
    call(
        &state,
        "project.create",
        json!({"name": "rec-admission", "dir": project_dir}),
    )
    .await;

    let jobs_path = project_dir.join("jobs");
    crate::dispatch::media::install_after_initial_import_job_admission_hook(
        canonical_source.clone(),
        Box::new(move || {
            std::fs::remove_dir_all(&jobs_path).unwrap();
            std::fs::write(&jobs_path, b"not a directory").unwrap();
        }),
    );
    let _guard = HookGuard(canonical_source);

    let imported = crate::dispatch::media_import(
        &state,
        json!({"path": source, "proxy": false, "auto_place": false}),
        test_actor(),
    )
    .await
    .unwrap();
    assert!(imported.ok, "media_import failed: {:?}", imported.error);
    let job_id = imported.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    let finished = loop {
        let rec = state.jobs.get(&job_id).expect("job exists");
        if matches!(
            rec.state,
            crate::jobs::JobState::Done | crate::jobs::JobState::Failed
        ) {
            break rec;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "import job {job_id} timed out"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    };

    assert_eq!(
        finished.state,
        crate::jobs::JobState::Done,
        "failing post-admission write must not fail an admitted recording import: {:?}",
        finished.error
    );
    assert_eq!(finished.kind, "import_chain");
    assert_eq!(
        finished.display_name.as_deref(),
        Some("Adding recording to the project")
    );
}
