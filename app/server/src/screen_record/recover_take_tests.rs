//! Recovery of interrupted recordings, with the native capture layer absent:
//! each test builds the files an interrupted capture leaves behind.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

#[path = "paused_recovery_tests.rs"]
mod paused_recovery_tests;

#[test]
fn stitch_limit_refusal_names_the_reason_and_a_recovery_step() {
    let error = recovery_refusal(ManifestError::StitchLimit("the join list is too large"));
    assert!(error.message.contains("safety limit"));
    assert!(error.cause.contains("join list is too large"));
    assert!(error
        .suggested_action
        .as_deref()
        .unwrap_or_default()
        .contains("keep the original capture folder"));
}

async fn project(name: &str) -> (tempfile::TempDir, PathBuf, AppState) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join(format!("{name}.cutproj"));
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": name, "dir": dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    (temp, dir, state)
}

/// A capture folder exactly as a killed recorder leaves it: a journal with an
/// open segment and no receipt, owned by this process but no longer active.
fn interrupted_capture(project_dir: &Path) -> (String, PathBuf) {
    let id = format!(
        "cap_{}_{}_{}",
        std::process::id(),
        super::super::active_capture::unix_ms_now(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let capture = super::super::create_capture_dir(project_dir, &id).unwrap();
    let capture = super::super::strip_verbatim_prefix(&capture);
    record_recovery::ManifestOwner::begin(
        &capture,
        record_recovery::CaptureStart::new(&id, 15_000),
    )
    .unwrap();
    (id, capture)
}

/// An unfinished 16-bit stereo 48 kHz microphone file holding `seconds` of a
/// tone, with the zero sizes a streaming writer leaves before it finishes.
fn unfinished_microphone(capture: &Path, seconds: u32) {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF\0\0\0\0WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&48_000u32.to_le_bytes());
    bytes.extend_from_slice(&192_000u32.to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data\0\0\0\0");
    for frame in 0..48_000 * seconds {
        let value =
            ((frame as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 8_000.0) as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(capture.join(".mic-wav-5f5f.part"), bytes).unwrap();
}

/// The same unfinished format as `unfinished_microphone`, as the system-sound
/// writer leaves it.
fn unfinished_system_sound(capture: &Path, seconds: u32) {
    unfinished_microphone(capture, seconds);
    std::fs::rename(
        capture.join(".mic-wav-5f5f.part"),
        capture.join(".system-wav-6e6e.part"),
    )
    .unwrap();
}

/// Timeline start of a clip: the summed length of the clips before it on its track.
fn clip_start_ms(state_project: &cut_core::Project, clip_id: &str) -> Option<(String, u64)> {
    for track in &state_project.tracks {
        let mut at = 0u64;
        for clip in &track.clips {
            if clip.id() == Some(clip_id) {
                return Some((track.id.clone(), at));
            }
            at += clip.timeline_duration_ms();
        }
    }
    None
}

#[tokio::test]
async fn sound_of_a_recording_killed_before_its_first_video_part_is_recovered() {
    let (_temp, dir, state) = project("killed-early").await;
    let (id, capture) = interrupted_capture(&dir);
    unfinished_microphone(&capture, 2);
    super::super::pending_recordings::note_started(&id, &dir);

    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["video_recovered"], json!(false));
    assert_eq!(result["microphone_recovered"], json!(true));
    assert_eq!(result["clip_ids"].as_array().unwrap().len(), 1);
    assert!(result["message"]
        .as_str()
        .unwrap()
        .starts_with("Only the sound of this recording could be recovered (2 s of sound): none of its picture was saved"), "{}", result["message"]);
    // The journal is sealed, the playable copy exists, the original remains.
    let status = record_recovery::recovery_status(&capture);
    assert!(status.receipt.is_some(), "the capture is sealed");
    let copy = hound::WavReader::open(capture.join("mic.recovered.wav")).unwrap();
    assert_eq!(copy.duration(), 96_000);
    assert!(capture.join(".mic-wav-5f5f.part").is_file());
    // The returned clip is on the timeline.
    let clip_id = result["clip_ids"][0].as_str().unwrap().to_string();
    let guard = state.project.read().await;
    let store = guard.as_ref().unwrap();
    assert!(store
        .project
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter())
        .any(|clip| matches!(clip, cut_core::Clip::Media(media) if media.id == clip_id)));
    drop(guard);
    // Resolved: the next start no longer offers it.
    let pending = super::super::pending_recordings::pending_handler(json!({}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert!(!pending["recordings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["capture_id"] == json!(id)));
}

#[test]
fn switchable_start_without_ledger_never_imports_a_legacy_microphone_part() {
    let temp = tempfile::tempdir().unwrap();
    let (id, capture) = interrupted_capture(temp.path());
    unfinished_microphone(&capture, 1);
    std::fs::write(
        capture.join(".capture.json"),
        serde_json::to_vec(&json!({
            "capture_id": id,
            "pid": std::process::id(),
            "audio": true,
            "pause": { "mode": "enabled" },
            "switchable_microphone": true
        }))
        .unwrap(),
    )
    .unwrap();
    let media = collect(&capture, &id, None).unwrap();
    assert!(
        media.mic.is_none(),
        "a missing first run ledger has no authenticated microphone"
    );
    assert!(!capture.join("mic.recovered.wav").exists());
    assert!(capture.join(".mic-wav-5f5f.part").is_file());
}

#[test]
fn microphone_off_at_switchable_start_without_ledger_never_imports_late_part() {
    let temp = tempfile::tempdir().unwrap();
    let (id, capture) = interrupted_capture(temp.path());
    unfinished_microphone(&capture, 1);
    std::fs::write(
        capture.join(".capture.json"),
        serde_json::to_vec(&json!({
            "capture_id": id,
            "pid": std::process::id(),
            "audio": false,
            "pause": { "mode": "enabled" },
            "switchable_microphone": true
        }))
        .unwrap(),
    )
    .unwrap();
    let media = collect(&capture, &id, None).unwrap();
    assert!(media.mic.is_none(), "a late source requires its run ledger");
    assert!(!capture.join("mic.recovered.wav").exists());
}

#[test]
fn malformed_start_marker_never_admits_a_legacy_microphone_part() {
    let temp = tempfile::tempdir().unwrap();
    let (id, capture) = interrupted_capture(temp.path());
    unfinished_microphone(&capture, 1);
    std::fs::write(capture.join(".capture.json"), br#"[]"#).unwrap();
    let media = collect(&capture, &id, None).unwrap();
    assert!(media.mic.is_none(), "an array is not a Start marker");
    assert!(!capture.join("mic.recovered.wav").exists());
}

#[test]
fn old_start_marker_without_switchable_bit_keeps_legacy_sound_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let (id, capture) = interrupted_capture(temp.path());
    unfinished_microphone(&capture, 1);
    std::fs::write(capture.join(".capture.json"), br#"{"audio":true}"#).unwrap();
    let media = collect(&capture, &id, None).unwrap();
    assert_eq!(media.mic, Some(capture.join("mic.recovered.wav")));
}

/// The notice shown before the person presses recover carries the same
/// truth the recover reply does: what can be kept, against what was recorded.
#[tokio::test]
async fn the_pending_notice_says_what_can_be_recovered_and_matches_the_reply() {
    let (_temp, dir, state) = project("notice-extent").await;
    let (id, capture) = interrupted_capture(&dir);
    unfinished_microphone(&capture, 2);
    super::super::pending_recordings::note_started(&id, &dir);

    let pending = super::super::pending_recordings::pending_handler(json!({}))
        .await
        .unwrap()
        .result
        .unwrap();
    let row = pending["recordings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["capture_id"] == json!(id))
        .expect("the interrupted recording is offered")
        .clone();
    assert_eq!(row["situation"], "interrupted");
    assert!(
        row["message"]
            .as_str()
            .unwrap()
            .ends_with("About 2 s can be recovered, all that was recorded."),
        "{}",
        row["message"]
    );
    assert_eq!(row["recovered_ms"], json!(2_000));
    assert_eq!(row["recorded_ms_at_least"], json!(2_000));
    assert_eq!(row["recorded_longer_unknown"], json!(false));

    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(reply["recovered_ms"], row["recovered_ms"]);
    assert_eq!(reply["recorded_ms_at_least"], row["recorded_ms_at_least"]);
    assert_eq!(
        reply["recorded_longer_unknown"],
        row["recorded_longer_unknown"]
    );
}

#[tokio::test]
async fn a_received_recording_with_a_cut_off_journal_says_so_in_the_reply() {
    let (_temp, dir, state) = project("cut-off-journal").await;
    let (id, capture) = interrupted_capture(&dir);
    unfinished_microphone(&capture, 2);
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(capture.join(record_recovery::MANIFEST_FILE))
            .unwrap();
        file.write_all(b"{\"kind\":\"checkpoint\",\"seq").unwrap();
    }
    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    let message = result["message"].as_str().unwrap();
    assert!(
        message.contains("This recording's log is damaged or was changed."),
        "{message}"
    );
    assert_eq!(result["journal_problem"]["kind"], "torn_tail");
    assert!(!message.contains(capture.to_str().unwrap()));
}

#[tokio::test]
async fn a_recording_with_nothing_saved_says_so_and_names_no_clip() {
    let (_temp, dir, state) = project("nothing-saved").await;
    let (id, capture) = interrupted_capture(&dir);
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, "nothing_recoverable");
    assert_eq!(
        error.message,
        "nothing can be recovered from this recording"
    );
    assert!(error.cause.contains("every 15 seconds"));
    // The capture is sealed instead of staying unresolved.
    assert!(record_recovery::recovery_status(&capture).receipt.is_some());
}

#[tokio::test]
async fn a_recording_still_running_is_not_recovered() {
    let _lock = super::super::capture_registry::capture_test_lock()
        .lock()
        .await;
    let (_temp, dir, state) = project("still-running").await;
    let (id, _capture) = interrupted_capture(&dir);
    let reservation =
        super::super::capture_registry::reserve_project_transition_test_capture(&dir, id.clone());
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, error_codes::CONFLICT);
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("stop it with screen_record.stop")
    );
    drop(reservation);
}

#[tokio::test]
async fn a_recording_of_another_project_names_the_project_to_open() {
    let (_temp, _dir, state) = project("other").await;
    let error = recover_handler(&state, json!({"capture_id": "cap_1_2_3"}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, error_codes::NOT_FOUND);
    assert!(error.suggested_action.unwrap().contains("project.open"));
}

/// A capture sealed as complete with a one-second `source.mp4` made by the
/// configured ffmpeg, as a recording saved at close leaves it.
fn finished_capture_with_video(project_dir: &Path) -> (String, PathBuf) {
    let (id, capture) = interrupted_capture(project_dir);
    let status = std::process::Command::new(cut_media::toolpath::ffmpeg())
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=1:size=64x64:rate=10",
        ])
        .args(["-pix_fmt", "yuv420p"])
        .arg(capture.join("source.mp4"))
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
    let mut owner = record_recovery::ManifestOwner::open(&capture).unwrap();
    owner
        .publish_receipt(record_recovery::RecoveryReceipt {
            state: RecoveryState::Complete,
            recovered_segments: 0,
            lost_tail_ms: Some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: Some(0),
            audio_first_packet_offset_ms: None,
            source: Some("source.mp4".into()),
            note: "test".into(),
        })
        .unwrap();
    (id, capture)
}

fn sentinel() -> (tempfile::TempDir, PathBuf, Vec<u8>) {
    let outside = tempfile::tempdir().unwrap();
    let path = outside.path().join("outside.bin");
    let bytes = b"outside the project".to_vec();
    std::fs::write(&path, &bytes).unwrap();
    (outside, path, bytes)
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_planted_at_the_take_name_is_never_written_through() {
    let (_temp, dir, state) = project("take-link").await;
    let (id, capture) = finished_capture_with_video(&dir);
    unfinished_microphone(&capture, 1);
    let (_outside, outside, bytes) = sentinel();
    std::os::unix::fs::symlink(&outside, capture.join(TAKE_FILE)).unwrap();
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, error_codes::CONFLICT);
    assert!(error.cause.contains("left untouched"), "{}", error.cause);
    assert_eq!(std::fs::read(&outside).unwrap(), bytes);
    // Replace the planted link with a hard link: refused the same way.
    std::fs::remove_file(capture.join(TAKE_FILE)).unwrap();
    std::fs::hard_link(&outside, capture.join(TAKE_FILE)).unwrap();
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, error_codes::CONFLICT);
    assert_eq!(std::fs::read(&outside).unwrap(), bytes);
}

#[tokio::test]
async fn recover_missing_take_refusal_keeps_the_project_location_private() {
    let (temp, dir, state) = project("private-recover-project").await;
    let reply = dispatch(
        &state,
        "screen_record.recover",
        json!({"capture_id": "cap-missing-private"}),
        Actor::system(),
    )
    .await;
    assert!(!reply.ok);
    let error = reply.error.as_ref().unwrap();
    assert_eq!(error.code, error_codes::NOT_FOUND);
    let wire = serde_json::to_string(&reply).unwrap();
    for name in [temp.path().file_name().unwrap(), dir.file_name().unwrap()] {
        assert!(
            !wire.contains(name.to_str().unwrap()),
            "Recover refusal exposed the project location: {wire}"
        );
    }
    assert_eq!(error.message, "this recording is not in the open project");
    assert_eq!(
        error.cause,
        "There is no recording folder for this take in the open project."
    );
    assert!(error
        .suggested_action
        .as_deref()
        .unwrap()
        .contains("project.open"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_saved_video_that_is_a_link_is_refused_without_reading_it() {
    let (temp, dir, state) = project("video-link").await;
    let (id, capture) = finished_capture_with_video(&dir);
    let (_outside, outside, bytes) = sentinel();
    std::fs::remove_file(capture.join("source.mp4")).unwrap();
    std::os::unix::fs::symlink(&outside, capture.join("source.mp4")).unwrap();
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, error_codes::CONFLICT);
    assert!(error.message.contains("link or not an ordinary file"));
    let wire = serde_json::to_string(&VerbResult::err(error.clone())).unwrap();
    for name in [temp.path().file_name().unwrap(), dir.file_name().unwrap()] {
        assert!(
            !wire.contains(name.to_str().unwrap()),
            "Recover refusal exposed the saved-video location: {wire}"
        );
    }
    assert_eq!(
        error.cause,
        "The saved video was left untouched and nothing outside the project was read."
    );
    assert_eq!(std::fs::read(&outside).unwrap(), bytes);
}

#[cfg(unix)]
#[tokio::test]
async fn a_sound_part_that_is_a_link_is_skipped_and_reported() {
    let (_temp, dir, state) = project("part-link").await;
    let (id, capture) = finished_capture_with_video(&dir);
    let (_outside, outside, bytes) = sentinel();
    std::os::unix::fs::symlink(&outside, capture.join("mic.wav")).unwrap();
    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["video_recovered"], json!(true));
    assert_eq!(result["microphone_recovered"], json!(false));
    assert!(result["skipped_files"][0]
        .as_str()
        .unwrap()
        .contains("mic.wav is a link or not an ordinary file"));
    assert_eq!(std::fs::read(&outside).unwrap(), bytes);
}

#[tokio::test]
async fn a_finished_take_with_sound_is_joined_and_placed() {
    let (_temp, dir, state) = project("joined").await;
    let (id, capture) = finished_capture_with_video(&dir);
    unfinished_microphone(&capture, 1);
    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["video_recovered"], json!(true));
    assert_eq!(result["microphone_recovered"], json!(true));
    assert!(capture.join(TAKE_FILE).is_file());
    assert_eq!(result["clip_ids"].as_array().unwrap().len(), 1);
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        let asset = store
            .project
            .tracks
            .iter()
            .filter(|track| {
                matches!(
                    track.kind,
                    cut_core::TrackKind::Video | cut_core::TrackKind::Audio
                )
            })
            .flat_map(|track| &track.clips)
            .filter(|clip| matches!(clip, cut_core::Clip::Media(_)))
            .count();
        assert_eq!(
            asset, 2,
            "first recovery places picture and its sound on separate tracks"
        );
        let before = store.project.tracks.clone();
        store.undo(Actor::system()).unwrap();
        assert!(store
            .project
            .tracks
            .iter()
            .all(|track| track.clips.is_empty()));
        store.redo(Actor::system()).unwrap();
        assert_eq!(store.project.tracks, before);
    }
    assert!(
        !super::super::pending_recordings::has_recoverable_media(&capture),
        "a recording added to the timeline is not offered again"
    );
    // The private staging folder is gone.
    assert!(std::fs::read_dir(&capture)
        .unwrap()
        .flatten()
        .all(|entry| !entry.file_name().to_string_lossy().starts_with(".recover-")));
}

/// Take markers that cannot be saved beside the recovered recording are named in
/// the reply (and its message); recovery itself still succeeds.
#[tokio::test]
async fn markers_that_cannot_be_saved_with_the_recovered_take_are_named() {
    for blocked in [false, true] {
        let (_temp, dir, state) = project("markers-unsaved").await;
        let (id, capture) = finished_capture_with_video(&dir);
        let events = [(100u64, "First"), (200, "Second")]
            .iter()
            .enumerate()
            .map(|(i, (t_ms, label))| {
                json!({"version": 1, "logical_ts": i + 1, "event": {
                    "logical_ts": i + 1, "t_ms": t_ms, "source": "recording",
                    "kind": "marker", "label": label}})
                .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(capture.join("studio-events.jsonl"), events + "\n").unwrap();
        if blocked {
            // A folder holds the sidecar's name, so the write fails on every system.
            let take = capture.join("source.mp4");
            std::fs::create_dir(super::super::clip_markers::baked_sidecar_path(&take)).unwrap();
        }
        let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
            .await
            .unwrap();
        let result = reply.result.unwrap();
        assert_eq!(result["clip_ids"].as_array().unwrap().len(), 1, "{result}");
        let notice = result["clip_markers_notice"].as_str();
        if blocked {
            let notice = notice.expect("the failed save must be reported");
            assert!(
                notice.contains("2 take markers could not be saved with the recovered recording"),
                "{notice}"
            );
            assert!(result["message"].as_str().unwrap().contains(notice));
        } else {
            assert_eq!(notice, None, "{result}");
        }
    }
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "needs the Windows symbolic-link privilege or Developer Mode and ffmpeg; run by the recovery-link-windows rig"]
async fn windows_symlink_recovery_take_is_never_written_through() {
    let (_temp, dir, state) = project("take-link-windows").await;
    let (id, capture) = finished_capture_with_video(&dir);
    unfinished_microphone(&capture, 1);
    let (_outside, outside, bytes) = sentinel();
    std::os::windows::fs::symlink_file(&outside, capture.join(TAKE_FILE))
        .expect("symlink privilege");
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, error_codes::CONFLICT);
    assert_eq!(std::fs::read(&outside).unwrap(), bytes);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_planted_at_the_sound_staging_name_is_never_written_through() {
    let (_temp, dir, state) = project("staging-link").await;
    let (id, capture) = interrupted_capture(&dir);
    unfinished_microphone(&capture, 1);
    let (_outside, outside, bytes) = sentinel();
    std::os::unix::fs::symlink(&outside, capture.join("mic.recovered.wav.repairing")).unwrap();
    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system()).await;
    assert!(reply.is_ok(), "{:?}", reply.err());
    assert_eq!(std::fs::read(&outside).unwrap(), bytes);
}

#[tokio::test]
async fn microphone_and_system_sound_without_video_are_placed_together() {
    let (_temp, dir, state) = project("both-sounds").await;
    let (id, capture) = interrupted_capture(&dir);
    unfinished_system_sound(&capture, 3);
    unfinished_microphone(&capture, 2);
    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["video_recovered"], json!(false));
    assert_eq!(result["microphone_recovered"], json!(true));
    assert_eq!(result["system_audio_recovered"], json!(true));
    let clip_ids: Vec<String> = result["clip_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap().to_string())
        .collect();
    assert_eq!(clip_ids.len(), 2);
    let guard = state.project.read().await;
    let project = &guard.as_ref().unwrap().project;
    let (mic_track, mic_at) = clip_start_ms(project, &clip_ids[0]).unwrap();
    let (system_track, system_at) = clip_start_ms(project, &clip_ids[1]).unwrap();
    assert_ne!(mic_track, system_track, "each sound has its own track");
    assert_eq!(
        mic_at, system_at,
        "sounds recorded together start together ({mic_track}@{mic_at} vs {system_track}@{system_at})"
    );
}

/// Row 185: a recording that asked for system sound but has none on disk says
/// so in the recovery message; one that did not ask says nothing about it.
#[tokio::test]
async fn system_sound_that_could_not_be_recovered_is_named() {
    let (_temp, dir, state) = project("no-system-sound").await;
    let (id, capture) = interrupted_capture(&dir);
    unfinished_microphone(&capture, 2);
    std::fs::write(
        capture.join(".capture.json"),
        br#"{"pid":1,"audio":true,"system_audio":true}"#,
    )
    .unwrap();
    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["system_audio_recovered"], json!(false));
    assert!(
        result["message"]
            .as_str()
            .unwrap()
            .contains("System sound was recorded but could not be recovered"),
        "{result}"
    );

    let (_temp, dir, state) = project("mic-only").await;
    let (id, capture) = interrupted_capture(&dir);
    unfinished_microphone(&capture, 2);
    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    assert!(!reply.result.unwrap()["message"]
        .as_str()
        .unwrap()
        .contains("System sound"));
}

/// A capture killed about 5 s in: one finished 2 s video checkpoint, the next
/// one opened at 2.4 s and never finished, and 5 s of microphone sound.
fn killed_after_one_checkpoint(project_dir: &Path) -> (String, PathBuf) {
    let (id, capture) = interrupted_capture(project_dir);
    let mut owner = record_recovery::ManifestOwner::open(&capture).unwrap();
    let staging = owner.begin_segment(0, 0).unwrap();
    let status = std::process::Command::new(cut_media::toolpath::ffmpeg())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc=duration=2:size=64x64:rate=10")
        .args(["-pix_fmt", "yuv420p", "-f", "mp4"])
        .arg(&staging)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
    owner
        .publish(
            0,
            &staging,
            record_recovery::CheckpointFacts {
                start_ms: 0,
                end_ms: 2_000,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            record_recovery::MediaFacts {
                duration_ms: 2_000,
                decoded_video_frames: 20,
                has_audio: false,
                width: Some(64),
                height: Some(64),
                codec_name: Some("h264".into()),
                avg_frame_rate: None,
                r_frame_rate: None,
                color: None,
            },
        )
        .unwrap();
    owner.begin_segment(1, 2_400).unwrap();
    drop(owner);
    unfinished_microphone(&capture, 5);
    (id, capture)
}

/// P5: a recovered take says what was recovered against what was recorded,
/// and the lower bound of the lost tail is what the files prove, not zero.
#[tokio::test]
async fn a_recovered_take_says_how_much_of_the_recording_it_kept() {
    let (_temp, dir, state) = project("kept-of-recorded").await;
    let (id, _capture) = killed_after_one_checkpoint(&dir);
    super::super::pending_recordings::note_started(&id, &dir);
    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["video_recovered"], json!(true));
    assert_eq!(result["recovered_ms"], json!(2_000));
    assert_eq!(result["recorded_ms_at_least"], json!(5_000));
    assert_eq!(result["lost_tail_lower_bound_ms"], json!(3_000));
    assert_eq!(result["recorded_longer_unknown"], json!(false));
    assert_eq!(result["sound_after_picture"], json!(true));
    assert_eq!(
        result["message"],
        json!(
            "Recovered 2 s of about 5 s. The last 3 s were not saved before the recording stopped. \
             Their sound was recovered and placed after the picture. \
             The recovered recording was added to the end of the timeline."
        )
    );
}

/// A recorder killed after one saved picture part keeps sound to the end: the
/// sound recorded after the saved picture is placed after it, not cut.
#[tokio::test]
async fn a_killed_take_names_the_missing_picture_and_keeps_its_sound() {
    let (_temp, dir, state) = project("killed-later").await;
    let (id, capture) = interrupted_capture(&dir);
    let mut owner = record_recovery::ManifestOwner::open(&capture).unwrap();
    let staging = owner.begin_segment(0, 0).unwrap();
    let status = std::process::Command::new(cut_media::toolpath::ffmpeg())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc=duration=2:size=64x64:rate=10")
        .args(["-pix_fmt", "yuv420p", "-f", "mp4"])
        .arg(&staging)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
    let media = record_recovery::verify_media(
        &cut_media::toolpath::ffmpeg().to_string_lossy(),
        &cut_media::toolpath::ffprobe().to_string_lossy(),
        &staging,
    )
    .unwrap();
    owner
        .publish(
            0,
            &staging,
            record_recovery::CheckpointFacts {
                start_ms: 0,
                end_ms: 2_000,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            media,
        )
        .unwrap();
    // The next picture part was still open when the recorder was killed.
    let open = owner.begin_segment(1, 2_000).unwrap();
    std::fs::write(&open, b"unfinished picture part").unwrap();
    drop(owner);
    unfinished_microphone(&capture, 5);

    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["video_recovered"], json!(true));
    let picture = result["recovered_ms"].as_u64().unwrap();
    assert!(picture.abs_diff(2_000) <= 100, "{result}");
    assert_eq!(result["recorded_ms_at_least"], json!(5_000));
    assert_eq!(result["lost_tail_lower_bound_ms"], json!(5_000 - picture));
    assert_eq!(result["sound_after_picture"], json!(true));
    let message = result["message"].as_str().unwrap();
    assert!(
        message.starts_with("Recovered 2 s of about 5 s. The last 3 s were not saved before the recording stopped. Their sound was recovered and placed after the picture."),
        "{message}"
    );
    // Picture with its sound, then the sound recorded after the picture.
    let clips = result["clip_ids"].as_array().unwrap();
    assert_eq!(clips.len(), 2, "{result}");
    let guard = state.project.read().await;
    let store = guard.as_ref().unwrap();
    let (track, at) = clip_start_ms(&store.project, clips[1].as_str().unwrap()).unwrap();
    assert_eq!(track, RECOVERED_AUDIO_TRACK);
    assert_eq!(at, picture);
    let tail = store
        .project
        .tracks
        .iter()
        .flat_map(|track| track.clips.iter())
        .find_map(|clip| match clip {
            cut_core::Clip::Media(media) if media.id == clips[1].as_str().unwrap() => {
                Some(media.clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!((tail.src_in_ms, tail.src_out_ms), (picture, 5_000));
}

/// Use the real recovery writer with a nonempty timeline, video markers and
/// the microphone tail: the imported video has no probe in its import op.
#[tokio::test]
async fn recovered_reopen_real_capture_keeps_timeline_and_undo_redo() {
    let (_temp, dir, state) = project("recovered-reopen").await;
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .record_import(
                Some("existing".into()),
                cut_core::Asset {
                    full_file_digest: None,
                    path: "/fixture/existing.mp4".into(),
                    hash: "sha256:existing".into(),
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
        store
            .apply(
                "edit.insert",
                json!({"asset":"existing","track":"v1","at_ms":0,"src_range_ms":[0,1000]}),
                Actor::system(),
                None,
            )
            .unwrap();
    }
    let (id, capture) = killed_after_one_checkpoint(&dir);
    std::fs::write(
        capture.join(crate::screen_record_studio::LEGACY_STUDIO_EVENTS_FILENAME),
        serde_json::to_vec(&json!({"version":1,"events":[
            {"t_ms":500,"source":"recording","kind":"marker","label":"Picture"},
            {"t_ms":3500,"source":"recording","kind":"marker","label":"Sound tail"}
        ]}))
        .unwrap(),
    )
    .unwrap();
    let before_ops = state
        .project
        .read()
        .await
        .as_ref()
        .unwrap()
        .log
        .read_all()
        .unwrap()
        .len();
    let reply = recover_handler(&state, json!({"capture_id":id}), Actor::system())
        .await
        .unwrap();
    let ids = reply.result.unwrap()["clip_ids"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(ids.len(), 2, "picture and recovered sound tail");
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        let ops = store.log.read_all().unwrap();
        let timeline: Vec<_> = ops[before_ops..]
            .iter()
            .filter(|op| op.verb != "media.import")
            .collect();
        assert_eq!(
            timeline.len(),
            1,
            "recovery must write one history record: {timeline:?}"
        );
        assert!(timeline[0]
            .effects
            .iter()
            .any(|e| e.detail.get("recording_landing").is_some()));
        let before = store.project.tracks.clone();
        store.undo(Actor::system()).unwrap();
        for id in &ids {
            assert!(store.project.find_clip(id.as_str().unwrap()).is_none());
        }
        store.redo(Actor::system()).unwrap();
        assert_eq!(store.project.tracks, before);
    }
    let store = state.project.write().await.take().unwrap();
    let before = store.project.tracks.clone();
    let journal = std::fs::read(dir.join("ops.jsonl")).unwrap();
    drop(store);
    let mut reopened = cut_core::ProjectStore::open(&dir).expect("real recovery must reopen");
    assert_eq!(reopened.project.tracks, before);
    assert_eq!(std::fs::read(dir.join("ops.jsonl")).unwrap(), journal);
    reopened.undo(Actor::system()).unwrap();
    for id in &ids {
        assert!(reopened.project.find_clip(id.as_str().unwrap()).is_none());
    }
    reopened.redo(Actor::system()).unwrap();
    assert_eq!(reopened.project.tracks, before);
}

fn write_test_mp4(dest: &Path, fragmented: bool) {
    let mut cmd = std::process::Command::new(cut_media::toolpath::ffmpeg());
    cmd.args([
        "-v",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "testsrc=duration=1:size=64x64:rate=10",
        "-pix_fmt",
        "yuv420p",
    ]);
    if fragmented {
        cmd.args(["-movflags", "frag_keyframe+empty_moov"]);
    }
    let status = cmd.arg(dest).status().expect("ffmpeg runs");
    assert!(status.success());
}

fn assert_camera_reply_names_only(files: &Value, expected: Value) {
    let serialized = files.to_string();
    assert!(
        !serialized.contains("fx203-camera-private-root")
            && !serialized.contains('/')
            && !serialized.contains('\\'),
        "{serialized}"
    );
    assert_eq!(files, &expected);
}

#[tokio::test]
async fn numbered_camera_recovery_reports_only_the_leaf_and_state() {
    let (_temp, dir, state) = project("fx203-camera-private-root-runs").await;
    let (id, capture) = finished_capture_with_video(&dir);
    let staging = capture.join(".camera-staging");
    std::fs::create_dir(&staging).unwrap();
    let first = "camera_0123456789abcdef0123456789abcdef.mp4";
    let tail = "camera_0123456789abcdef0123456789abcdef_run_000001.mp4";
    write_test_mp4(&staging.join(first), false);
    std::fs::write(staging.join(tail), b"unreadable tail").unwrap();

    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_camera_reply_names_only(
        &result["camera_files"],
        json!([
            {"name": first, "kind": "camera (not finalized)", "recovered": true},
            {"name": tail, "kind": "unreadable", "recovered": false}
        ]),
    );
    assert!(capture.join("camera.recovered.mp4").is_file());
    assert!(staging.join(tail).is_file());
}

#[tokio::test]
async fn readable_unsealed_camera_is_recovered_onto_its_own_track() {
    let (_temp, dir, state) = project("fx203-camera-private-root-legacy").await;
    let (id, capture) = finished_capture_with_video(&dir);
    std::fs::create_dir(capture.join("camera")).unwrap();
    write_test_mp4(&capture.join("camera/camera_refused.mp4"), false);

    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["video_recovered"], json!(true));
    assert_eq!(result["camera_recovered"], json!(true));
    assert_eq!(result["clip_ids"].as_array().unwrap().len(), 2);
    let msg = result["message"].as_str().unwrap();
    assert!(msg.contains("camera (not finalized)"), "{msg}");
    assert!(!msg.contains("camera_refused.mp4"), "{msg}");
    assert_camera_reply_names_only(
        &result["camera_files"],
        json!([{"name": "camera_refused.mp4", "kind": "camera (not finalized)", "recovered": true}]),
    );
    let guard = state.project.read().await;
    let store = guard.as_ref().unwrap();
    let cam_track = store
        .project
        .track("v_camera_recovered")
        .expect("recovered camera track must exist");
    assert_eq!(cam_track.clips.len(), 1);
}

#[tokio::test]
async fn fragmented_unsealed_camera_recovers_to_end_of_last_whole_fragment() {
    let (_temp, dir, state) = project("cam-frag").await;
    let (id, capture) = finished_capture_with_video(&dir);
    std::fs::create_dir(capture.join("camera")).unwrap();
    let cam_path = capture.join("camera/camera_frag.mp4");
    write_test_mp4(&cam_path, true);
    let mut bytes = std::fs::read(&cam_path).unwrap();
    // Append a torn trailing moof box header so the last fragment is incomplete.
    bytes.extend_from_slice(&u32::to_be_bytes(4096));
    bytes.extend_from_slice(b"moof");
    bytes.extend_from_slice(&[0u8; 24]);
    std::fs::write(&cam_path, &bytes).unwrap();

    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["camera_recovered"], json!(true));
    assert_eq!(result["clip_ids"].as_array().unwrap().len(), 2);
    assert_eq!(std::fs::read(&cam_path).unwrap(), bytes);
}

#[tokio::test]
async fn unreadable_unsealed_camera_is_kept_and_not_placed() {
    let (_temp, dir, state) = project("cam-unreadable").await;
    let (id, capture) = finished_capture_with_video(&dir);
    std::fs::create_dir(capture.join("camera")).unwrap();
    let bad_path = capture.join("camera").join("camera_broken.mp4");
    std::fs::write(&bad_path, b"corrupt unfinalized camera bytes").unwrap();

    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["video_recovered"], json!(true));
    assert_eq!(result["camera_recovered"], json!(false));
    assert_eq!(result["clip_ids"].as_array().unwrap().len(), 1);
    let msg = result["message"].as_str().unwrap();
    assert!(
        msg.contains(crate::screen_record::recover_camera::UNREADABLE_CAMERA),
        "{msg}"
    );
    assert!(!msg.contains("camera_broken.mp4"), "{msg}");
    assert_eq!(result["camera_files"][0]["kind"], json!("unreadable"));
    assert_eq!(
        result["camera_files"][0]["name"],
        json!("camera_broken.mp4")
    );
    assert!(bad_path.is_file());
    assert!(state
        .project
        .read()
        .await
        .as_ref()
        .unwrap()
        .project
        .track("v_camera_recovered")
        .is_none());
}

#[tokio::test]
async fn unreadable_camera_only_refuses_without_exposing_file_or_place() {
    let (_temp, dir, state) = project("cam-only-bad").await;
    let (id, capture) = interrupted_capture(&dir);
    std::fs::create_dir(capture.join("camera")).unwrap();
    let bad_path = capture.join("camera").join("camera_only_bad.mp4");
    std::fs::write(&bad_path, b"").unwrap();

    let err = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(err.code, "nothing_recoverable");
    assert!(
        err.cause
            .contains(crate::screen_record::recover_camera::UNREADABLE_CAMERA),
        "{}",
        err.cause
    );
    assert!(!serde_json::to_string(&err)
        .unwrap()
        .contains("camera_only_bad.mp4"));
    assert!(bad_path.is_file());
}

#[tokio::test]
async fn readable_camera_only_take_recovers_without_screen_or_sound() {
    let (_temp, dir, state) = project("cam-only-ok").await;
    let (id, capture) = interrupted_capture(&dir);
    std::fs::create_dir(capture.join("camera")).unwrap();
    write_test_mp4(&capture.join("camera/camera_only.mp4"), false);

    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_eq!(result["video_recovered"], json!(false));
    assert_eq!(result["camera_recovered"], json!(true));
    assert_eq!(result["clip_ids"].as_array().unwrap().len(), 1);
    assert!(state
        .project
        .read()
        .await
        .as_ref()
        .unwrap()
        .project
        .track("v_camera_recovered")
        .is_some());
}

#[tokio::test]
async fn corrupt_mp4_payload_with_valid_boxes_is_not_placed_and_cached_unreadable() {
    let (_temp, dir, state) = project("cam-corrupt-mdat").await;
    let (id, capture) = interrupted_capture(&dir);
    std::fs::create_dir(capture.join("camera")).unwrap();
    let cam_path = capture.join("camera").join("camera_corrupt_payload.mp4");
    write_test_mp4(&cam_path, true);
    let mut bytes = std::fs::read(&cam_path).unwrap();
    // Overwrite every `mdat` payload while preserving top-level box sizes/headers
    // so box-level inspection accepts the container until full decode proves failure.
    let mut at = 0usize;
    let mut zeroed_mdat = false;
    while at + 8 <= bytes.len() {
        let size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        assert!(size >= 8 && at + size <= bytes.len());
        if &bytes[at + 4..at + 8] == b"mdat" {
            for b in &mut bytes[at + 8..at + size] {
                *b = 0xff;
            }
            zeroed_mdat = true;
        }
        at += size;
    }
    assert!(zeroed_mdat);
    std::fs::write(&cam_path, &bytes).unwrap();

    let _ = crate::screen_record::recovery::seal_after_failure(&capture);
    let cache = std::fs::read_to_string(capture.join("camera-recovery.json")).unwrap();
    let cache_json: serde_json::Value = serde_json::from_str(&cache).unwrap();
    assert_eq!(cache_json["files"][0]["readable"], json!(false));

    let err = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(err.code, "nothing_recoverable");
    assert!(
        err.cause
            .contains(crate::screen_record::recover_camera::UNREADABLE_CAMERA),
        "{}",
        err.cause
    );
    assert!(!serde_json::to_string(&err)
        .unwrap()
        .contains("camera_corrupt_payload.mp4"));
    assert!(cam_path.is_file());
}

#[test]
fn camera_notices_show_a_place_without_the_extended_windows_prefix() {
    use crate::screen_record::recover_camera::{
        recover_camera_notice, unreadable_camera_detail, CameraRecoveryReport,
    };
    let verbatim = PathBuf::from(r"\\?\C:\proj\cache\cap_1\camera\camera_bad.mp4");
    let report = CameraRecoveryReport {
        unreadable: vec![("camera_bad.mp4".to_string(), verbatim.clone())],
        ..Default::default()
    };
    let notice = recover_camera_notice(&report);
    for text in [
        notice.as_str(),
        unreadable_camera_detail(&report.unreadable),
    ] {
        assert!(text.contains("recording folder"), "{text}");
        assert!(!text.contains("camera_bad.mp4"), "{text}");
        assert!(!text.contains(r"\\?\"), "{text}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn crafted_unix_camera_filename_uses_neutral_public_label_while_keeping_real_name_internally()
{
    let (_temp, dir, state) = project("cam-crafted-unix").await;
    let (id, capture) = finished_capture_with_video(&dir);
    let cam_dir = capture.join("camera");
    std::fs::create_dir(&cam_dir).unwrap();
    let ordinary = "1_camera_ok.mp4";
    let crafted = r"C:\private\camera.mp4";
    let control = "cam\x07ctrl.mp4";
    write_test_mp4(&cam_dir.join(ordinary), false);
    std::fs::write(cam_dir.join(crafted), b"crafted name bytes").unwrap();
    std::fs::write(cam_dir.join(control), b"control char bytes").unwrap();

    let report = crate::screen_record::recover_camera::prepare_for_recover(&capture).unwrap();
    let internal_names: Vec<&str> = report
        .unreadable
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert!(
        internal_names.contains(&crafted) && internal_names.contains(&control),
        "internal report must retain the real file names: {internal_names:?}"
    );
    assert_camera_reply_names_only(
        &serde_json::Value::Array(report.files),
        json!([
            {"name": ordinary, "kind": "camera (not finalized)", "recovered": true},
            {"name": "camera file 2", "kind": "unreadable", "recovered": false},
            {"name": "camera file 3", "kind": "unreadable", "recovered": false}
        ]),
    );

    let reply = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap();
    let result = reply.result.unwrap();
    assert_camera_reply_names_only(
        &result["camera_files"],
        json!([
            {"name": ordinary, "kind": "camera (not finalized)", "recovered": true},
            {"name": "camera file 2", "kind": "unreadable", "recovered": false},
            {"name": "camera file 3", "kind": "unreadable", "recovered": false}
        ]),
    );
}

#[path = "recover_take_journal_tests.rs"]
mod recover_take_journal_tests;

#[path = "recover_take_inventory_tests.rs"]
mod recover_take_inventory_tests;
