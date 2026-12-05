use super::*;
use std::collections::BTreeMap;

const REFUSAL: &str = "This recording was paused. This version of ShellX Cut cannot recover a paused recording yet. Its folder is kept.";

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                visit(root, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(root, root, &mut out);
    out
}

fn paused(capture: &Path, closed: bool, video: bool) {
    let mut owner = record_recovery::ManifestOwner::open(capture).unwrap();
    owner.pause_start(500).unwrap();
    if closed {
        owner.pause_end(1_500).unwrap();
    }
    let mut wav = hound::WavWriter::create(
        capture.join("mic.wav"),
        hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for _ in 0..96_000 {
        wav.write_sample(1234_i16).unwrap();
    }
    wav.finalize().unwrap();
    if video {
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/first-edit-sample.mp4"),
            capture.join("source.mp4"),
        )
        .unwrap();
        owner
            .publish_receipt(record_recovery::RecoveryReceipt {
                state: RecoveryState::Complete,
                recovered_segments: 0,
                lost_tail_ms: Some(0),
                lost_tail_lower_bound_ms: 0,
                lost_tail_upper_bound_ms: Some(0),
                audio_first_packet_offset_ms: None,
                source: Some("source.mp4".into()),
                note: "fixture".into(),
            })
            .unwrap();
    }
}

async fn refused(closed: bool, video: bool) {
    let (_temp, dir, state) = project("paused-received").await;
    let (id, capture) = interrupted_capture(&dir);
    paused(&capture, closed, video);
    let before = files(&dir);
    let project_before =
        serde_json::to_value(&state.project.read().await.as_ref().unwrap().project).unwrap();
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, error_codes::CONFLICT);
    assert_eq!(error.message, REFUSAL);
    assert_eq!(files(&dir), before);
    assert_eq!(
        serde_json::to_value(&state.project.read().await.as_ref().unwrap().project).unwrap(),
        project_before
    );
}

#[tokio::test]
async fn paused_video_and_sound_are_refused_without_writes() {
    refused(true, true).await;
}
#[tokio::test]
async fn paused_sound_only_is_refused_without_writes() {
    refused(true, false).await;
}
#[tokio::test]
async fn open_pause_is_refused_without_writes() {
    refused(false, false).await;
}

#[tokio::test]
async fn paused_pending_row_has_no_times_or_recovery_offer() {
    let (_temp, dir, _state) = project("paused-pending").await;
    let (id, capture) = interrupted_capture(&dir);
    paused(&capture, true, false);
    super::super::super::pending_recordings::note_started(&id, &dir);
    let result = super::super::super::pending_recordings::pending_handler(json!({}))
        .await
        .unwrap()
        .result
        .unwrap();
    super::super::super::pending_recordings::remove(&id);
    let row = result["recordings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["capture_id"] == id)
        .unwrap();
    assert_eq!(row["can_recover"], false);
    assert_eq!(row["message"], REFUSAL);
    assert!(row.get("recovered_ms").is_none());
    assert!(row.get("recorded_ms_at_least").is_none());
}

#[test]
fn paused_background_scan_never_seals_or_changes_capture() {
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("cap_paused");
    std::fs::create_dir_all(&capture).unwrap();
    record_recovery::ManifestOwner::begin(
        &capture,
        record_recovery::CaptureStart::new("cap_paused", 15_000),
    )
    .unwrap();
    paused(&capture, true, false);
    std::fs::write(capture.join("source.mp4"), b"saved video").unwrap();
    std::fs::write(
        capture.join("project.json"),
        br#"{"source_video":"source.mp4"}"#,
    )
    .unwrap();
    let before = files(&capture);
    let scan =
        super::super::super::recovery::scan(temp.path(), "missing-ffmpeg", "missing-ffprobe");
    assert!(scan.recovered.is_empty());
    assert_eq!(files(&capture), before);
}

#[tokio::test]
async fn paused_capture_stays_unchanged_during_an_actual_preparation_job() {
    use crate::jobs::JobState;

    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("recording.cutproj");
    let cache = project.join("cache/screen_record");
    let capture = cache.join("cap_paused");
    std::fs::create_dir_all(&capture).unwrap();
    record_recovery::ManifestOwner::begin(
        &capture,
        record_recovery::CaptureStart::new("cap_paused", 15_000),
    )
    .unwrap();
    paused(&capture, true, false);
    std::fs::write(capture.join("source.mp4"), b"saved video").unwrap();
    std::fs::write(
        capture.join("project.json"),
        br#"{"source_video":"source.mp4"}"#,
    )
    .unwrap();
    let before = files(&capture);

    let state = AppState::new();
    assert!(
        super::super::super::recovery::background::start(&state, &project)
            .unwrap()
            .is_none()
    );
    assert_eq!(files(&capture), before);

    // A different, ordinary capture forces the real asynchronous job to scan
    // the same cache, rather than merely exercising the no-job fast path.
    let normal = cache.join("cap_normal");
    std::fs::create_dir(&normal).unwrap();
    record_recovery::ManifestOwner::begin(
        &normal,
        record_recovery::CaptureStart::new("cap_normal", 15_000),
    )
    .unwrap();
    std::fs::write(normal.join("source.mp4"), b"ordinary saved video").unwrap();
    std::fs::write(
        normal.join("project.json"),
        br#"{"source_video":"source.mp4"}"#,
    )
    .unwrap();
    let job_id = super::super::super::recovery::background::start(&state, &project)
        .unwrap()
        .expect("normal capture starts preparation");
    let job = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let job = state.jobs.get(&job_id).unwrap();
            if matches!(job.state, JobState::Done | JobState::Failed) {
                break job;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(job.state, JobState::Done);
    assert!(record_recovery::read_manifest(&normal)
        .unwrap()
        .receipt
        .is_some());
    assert_eq!(files(&capture), before);
}

#[test]
fn paused_capture_audio_export_is_refused() {
    let project = tempfile::tempdir().unwrap();
    let capture = project.path().join("cache/screen_record/cap_paused");
    std::fs::create_dir_all(&capture).unwrap();
    record_recovery::ManifestOwner::begin(
        &capture,
        record_recovery::CaptureStart::new("cap_paused", 15_000),
    )
    .unwrap();
    paused(&capture, true, false);
    let source = capture.join("source.mp4");
    std::fs::write(&source, b"video").unwrap();
    let before = files(&capture);
    let error = super::super::super::export_audio_for_source(
        project.path(),
        &source.canonicalize().unwrap(),
    )
    .unwrap_err();
    assert_eq!(error.code, error_codes::CONFLICT);
    assert_eq!(error.message, REFUSAL);
    assert_eq!(files(&capture), before);
}

#[test]
fn paused_capture_does_not_write_raw_marker_link() {
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("cap_paused");
    std::fs::create_dir_all(&capture).unwrap();
    record_recovery::ManifestOwner::begin(
        &capture,
        record_recovery::CaptureStart::new("cap_paused", 15_000),
    )
    .unwrap();
    paused(&capture, true, false);
    let raw = temp.path().join("raw.mp4");
    std::fs::write(&raw, b"raw").unwrap();
    let before = files(&capture);
    let notice = super::super::super::clip_markers::link_raw_take(&capture, "cap_paused", &raw);
    assert_eq!(notice.as_deref(), Some(REFUSAL));
    assert_eq!(files(&capture), before);
}

#[test]
fn paused_capture_is_not_completed_or_marked_empty() {
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("cap_paused");
    std::fs::create_dir_all(&capture).unwrap();
    record_recovery::ManifestOwner::begin(
        &capture,
        record_recovery::CaptureStart::new("cap_paused", 15_000),
    )
    .unwrap();
    paused(&capture, true, false);
    let before = files(&capture);
    let error =
        super::super::super::recovery::complete(&capture, &capture.join("source.mp4")).unwrap_err();
    assert_eq!(error.code, error_codes::CONFLICT);
    assert_eq!(error.message, REFUSAL);
    assert_eq!(
        super::super::super::pending_recordings::mark_nothing_recorded(&capture).as_deref(),
        Some(REFUSAL)
    );
    assert_eq!(files(&capture), before);
}

#[test]
fn paused_stop_artifacts_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("cap_paused");
    std::fs::create_dir_all(&capture).unwrap();
    record_recovery::ManifestOwner::begin(
        &capture,
        record_recovery::CaptureStart::new("cap_paused", 15_000),
    )
    .unwrap();
    paused(&capture, true, false);
    std::fs::write(capture.join("source.mp4"), b"video").unwrap();
    let error = super::super::super::capture_artifacts::resolve_stop_artifacts(
        &capture,
        "source.mp4",
        None,
        None,
        None,
    )
    .err()
    .expect("paused capture must be refused");
    assert_eq!(error.code, error_codes::CONFLICT);
    assert_eq!(error.message, REFUSAL);
}

#[test]
fn paused_capture_markers_are_not_read_for_timeline() {
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("cap_paused");
    std::fs::create_dir_all(&capture).unwrap();
    record_recovery::ManifestOwner::begin(
        &capture,
        record_recovery::CaptureStart::new("cap_paused", 15_000),
    )
    .unwrap();
    paused(&capture, true, false);
    let event = json!({"version":1, "logical_ts":1, "event":{"logical_ts":1,"t_ms":1000,"source":"recording","kind":"marker","label":"pause"}});
    std::fs::write(capture.join("studio-events.jsonl"), format!("{event}\n")).unwrap();
    assert!(super::super::super::clip_markers::read_capture_markers(&capture).is_empty());
}

#[tokio::test]
async fn paused_stop_waits_for_the_producer_to_publish_its_receipt() {
    use super::super::super::{capture_registry, capture_session_control::CaptureSessionControl};

    let _capture_lock = capture_registry::capture_test_lock().lock().await;
    let (_temp, dir, state) = project("paused-stop-publication").await;
    let (id, capture) = interrupted_capture(&dir);
    let reservation = capture_registry::reserve_test_capture(
        id.clone(),
        CaptureSessionControl::new(None, false, false, false),
    );
    let mut owner = record_recovery::ManifestOwner::open(&capture).unwrap();
    owner.pause_start(500).unwrap();
    owner.pause_end(1500).unwrap();
    drop(owner);
    let staged = capture.join("producer-stage.mp4");
    let source = capture.join("source.mp4");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/first-edit-sample.mp4"),
        &staged,
    )
    .unwrap();
    let manifest = record_recovery::read_manifest(&capture).unwrap();
    record_recovery::publish_verified_source(&staged, &source, &manifest).unwrap();
    record_recovery::replace_synced(
        &capture.join("project.json"),
        &serde_json::to_vec(&json!({"source_video": "source.mp4", "events": {}})).unwrap(),
    )
    .unwrap();

    let stop = dispatch(
        &state,
        "screen_record.stop",
        json!({"capture_id": id}),
        Actor::system(),
    );
    tokio::pin!(stop);
    // Let Stop inspect the visible project before the producer can append
    // Complete. Keep any early reply so the producer still finishes on red.
    let early = tokio::select! {
        biased;
        reply = &mut stop => Some(reply),
        () = std::future::ready(()) => None,
    };
    super::super::super::recovery::complete(&capture, &source).unwrap();
    drop(reservation);
    assert!(
        early.is_none(),
        "Stop replied before the producer completed: {early:?}"
    );
    let reply = stop.await;
    assert!(reply.ok, "{:?}", reply.error);
}

#[tokio::test]
async fn paused_capture_stop_refuses_before_writes_or_note_removal() {
    let (_temp, dir, state) = project("paused-stop").await;
    let (id, capture) = interrupted_capture(&dir);
    paused(&capture, true, false);
    std::fs::write(capture.join("project.json"), b"{}").unwrap();
    super::super::super::pending_recordings::note_started(&id, &dir);
    let before = files(&dir);
    let reply = dispatch(
        &state,
        "screen_record.stop",
        json!({"capture_id": id}),
        Actor::system(),
    )
    .await;
    let pending = super::super::super::pending_recordings::pending_handler(json!({}))
        .await
        .unwrap()
        .result
        .unwrap();
    super::super::super::pending_recordings::remove(&id);
    let error = reply.error.expect("paused Stop is refused");
    assert_eq!(error.code, error_codes::CONFLICT);
    assert_eq!(error.message, REFUSAL);
    assert!(pending["recordings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["capture_id"] == id));
    assert_eq!(files(&dir), before);
}

#[tokio::test]
async fn unreadable_manifest_keeps_existing_refusal() {
    let (_temp, dir, state) = project("unreadable-guard").await;
    let (id, capture) = interrupted_capture(&dir);
    std::fs::write(
        capture.join(record_recovery::MANIFEST_FILE),
        b"not a manifest",
    )
    .unwrap();
    let before = files(&dir);
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, error_codes::IO);
    assert_eq!(error.message, "this recording's journal cannot be read");
    assert_eq!(files(&dir), before);
}

#[tokio::test]
async fn unpaused_interrupted_sound_still_recovers() {
    let (_temp, dir, state) = project("normal-guard").await;
    let (id, capture) = interrupted_capture(&dir);
    unfinished_microphone(&capture, 2);
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(result["microphone_recovered"], true);
}

#[tokio::test]
async fn interrupted_recording_with_verified_source_cuts_imports_one_compact_video() {
    let (_temp, dir, state) = project("recover-source-cuts").await;
    let (id, capture) = interrupted_capture(&dir);
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    let mut owner = record_recovery::ManifestOwner::open(&capture).unwrap();
    for (sequence, start, color) in [(0, 0, "red"), (1, 2000, "green"), (2, 4000, "blue")] {
        let staged = owner.begin_segment(sequence, start).unwrap();
        assert!(std::process::Command::new(&ffmpeg)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("color=c={color}:size=64x64:rate=10:duration=1"))
            .args(["-pix_fmt", "yuv420p", "-f", "mp4"])
            .arg(&staged)
            .status()
            .unwrap()
            .success());
        let media = record_recovery::verify_media(
            &ffmpeg.to_string_lossy(),
            &ffprobe.to_string_lossy(),
            &staged,
        )
        .unwrap();
        owner
            .publish(
                sequence,
                &staged,
                record_recovery::CheckpointFacts {
                    start_ms: start,
                    end_ms: start + 1000,
                    event_offset_ms: start,
                    audio_offset_ms: None,
                },
                media,
            )
            .unwrap();
        owner.pause_start(start + 1000).unwrap();
        owner
            .pause_end_with_settings(
                start + 2000,
                Some(record_recovery::SettingsCut {
                    generation: sequence + 1,
                    recorded_ms: 0,
                    screen_source: Some(record_recovery::RecordedScreenChoice::Window),
                    screen_end: None,
                    camera_presentation: None,
                    camera_layout: None,
                    camera_ended: false,
                    microphone_enabled: None,
                    system_audio_enabled: None,
                }),
            )
            .unwrap();
    }
    owner.begin_segment(3, 6000).unwrap();
    drop(owner);
    unfinished_microphone(&capture, 6);
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(result["video_recovered"], true);
    assert_eq!(result["recovered_ms"], 3000);
    assert_eq!(result["recorded_ms_at_least"], 3000);
    assert_eq!(result["settings_cuts"].as_array().unwrap().len(), 3);
    let project = state.project.read().await;
    let store = project.as_ref().unwrap();
    assert_eq!(store.project.track("v1").unwrap().clips.len(), 1);
    let wav = hound::WavReader::open(capture.join("mic-paused.wav")).unwrap();
    assert_eq!(wav.duration(), 144_000);
}

#[tokio::test]
async fn interrupted_camera_only_take_keeps_unbound_camera_file_off_timeline() {
    let (_temp, dir, state) = project("recover-camera-only-cut").await;
    let (id, capture) = interrupted_capture(&dir);
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    let mut owner = record_recovery::ManifestOwner::open(&capture).unwrap();
    let staged = owner.begin_segment(0, 0).unwrap();
    assert!(std::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:size=64x64:rate=10:duration=1",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "mp4"
        ])
        .arg(&staged)
        .status()
        .unwrap()
        .success());
    let media = record_recovery::verify_media(
        &ffmpeg.to_string_lossy(),
        &ffprobe.to_string_lossy(),
        &staged,
    )
    .unwrap();
    owner
        .publish(
            0,
            &staged,
            record_recovery::CheckpointFacts {
                start_ms: 0,
                end_ms: 1000,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            media,
        )
        .unwrap();
    owner.pause_start(1000).unwrap();
    owner
        .pause_end_with_settings(
            2000,
            Some(record_recovery::SettingsCut {
                generation: 1,
                recorded_ms: 0,
                screen_source: None,
                screen_end: Some(record_recovery::ScreenEndCause::ChoseCameraOnly),
                camera_presentation: Some(record_recovery::RecordedCameraPresentation::Baked),
                camera_layout: None,
                camera_ended: false,
                microphone_enabled: None,
                system_audio_enabled: None,
            }),
        )
        .unwrap();
    drop(owner);
    std::fs::create_dir(capture.join("camera")).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/first-edit-sample.mp4"),
        capture.join("camera/unbound.mp4"),
    )
    .unwrap();
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(result["camera_only_cut_recovered"], true);
    assert_eq!(result["camera_timing_verified"], false);
    assert_eq!(result["presentation_recovered_as"], "screen_prefix_only");
    assert_eq!(result["camera_recovered"], false);
    assert_eq!(result["camera_file_recovered"], true);
    assert!(result["message"]
        .as_str()
        .unwrap()
        .contains("baked camera tail could not be reconstructed"));
    assert_eq!(result["clip_ids"].as_array().unwrap().len(), 1);
    assert!(capture.join("camera.recovered.mp4").is_file());
    assert_eq!(
        state
            .project
            .read()
            .await
            .as_ref()
            .unwrap()
            .project
            .track("v1")
            .unwrap()
            .clips
            .len(),
        1
    );
    assert_eq!(
        record_recovery::read_manifest(&capture)
            .unwrap()
            .receipt
            .unwrap()
            .source
            .as_deref(),
        Some("recovered.mp4")
    );
}

#[tokio::test]
async fn published_baked_camera_tail_survives_interruption_before_project_receipt() {
    let (_temp, dir, state) = project("recover-published-camera-tail").await;
    let (id, capture) = interrupted_capture(&dir);
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    let mut owner = record_recovery::ManifestOwner::open(&capture).unwrap();
    let staged = owner.begin_segment(0, 0).unwrap();
    assert!(std::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:size=64x64:rate=10:duration=1",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "mp4"
        ])
        .arg(&staged)
        .status()
        .unwrap()
        .success());
    let segment = record_recovery::verify_media(
        &ffmpeg.to_string_lossy(),
        &ffprobe.to_string_lossy(),
        &staged,
    )
    .unwrap();
    owner
        .publish(
            0,
            &staged,
            record_recovery::CheckpointFacts {
                start_ms: 0,
                end_ms: 1000,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            segment,
        )
        .unwrap();
    owner.pause_start(1000).unwrap();
    owner
        .pause_end_with_settings(
            2000,
            Some(record_recovery::SettingsCut {
                generation: 1,
                recorded_ms: 0,
                screen_source: None,
                screen_end: Some(record_recovery::ScreenEndCause::ChoseCameraOnly),
                camera_presentation: Some(record_recovery::RecordedCameraPresentation::Baked),
                camera_layout: None,
                camera_ended: false,
                microphone_enabled: None,
                system_audio_enabled: None,
            }),
        )
        .unwrap();
    drop(owner);
    let baked_stage = capture.join("producer-baked-stage.mp4");
    assert!(std::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:size=64x64:rate=10:duration=2",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "mp4"
        ])
        .arg(&baked_stage)
        .status()
        .unwrap()
        .success());
    let before_receipt = record_recovery::read_manifest(&capture).unwrap();
    record_recovery::publish_verified_source(
        &baked_stage,
        &capture.join("source.mp4"),
        &before_receipt,
    )
    .unwrap();
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(result["camera_only_cut_recovered"], true);
    assert_eq!(result["camera_timing_verified"], true);
    assert_eq!(result["presentation_recovered_as"], "baked");
    assert_eq!(result["camera_recovered"], true);
    assert_eq!(result["recovered_ms"], 2000);
    assert_eq!(result["clip_ids"].as_array().unwrap().len(), 1);
    assert!(result["take_path"]
        .as_str()
        .unwrap()
        .ends_with("source.mp4"));
    // Recovery sealed checkpoints as usual. The derived timeline source does
    // not rewrite that authoritative receipt.
    assert_eq!(
        record_recovery::read_manifest(&capture)
            .unwrap()
            .receipt
            .unwrap()
            .source
            .as_deref(),
        Some("recovered.mp4")
    );
}

#[tokio::test]
async fn trusted_first_camera_frame_reconstructs_one_interrupted_baked_take() {
    let (_temp, dir, state) = project("recover-pinned-camera-tail").await;
    let (id, capture) = interrupted_capture(&dir);
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let ffprobe = cut_media::toolpath::ffprobe();
    let mut owner = record_recovery::ManifestOwner::open(&capture).unwrap();
    let staged = owner.begin_segment(0, 0).unwrap();
    assert!(std::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:size=64x64:rate=10:duration=1",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "mp4"
        ])
        .arg(&staged)
        .status()
        .unwrap()
        .success());
    let segment = record_recovery::verify_media(
        &ffmpeg.to_string_lossy(),
        &ffprobe.to_string_lossy(),
        &staged,
    )
    .unwrap();
    owner
        .publish(
            0,
            &staged,
            record_recovery::CheckpointFacts {
                start_ms: 0,
                end_ms: 1000,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            segment,
        )
        .unwrap();
    owner.pause_start(1000).unwrap();
    owner
        .pause_end_with_settings(
            2000,
            Some(record_recovery::SettingsCut {
                generation: 1,
                recorded_ms: 0,
                screen_source: None,
                screen_end: Some(record_recovery::ScreenEndCause::ChoseCameraOnly),
                camera_presentation: Some(record_recovery::RecordedCameraPresentation::Baked),
                camera_layout: None,
                camera_ended: false,
                microphone_enabled: None,
                system_audio_enabled: None,
            }),
        )
        .unwrap();
    drop(owner);
    let camera_dir = capture.join("camera");
    std::fs::create_dir(&camera_dir).unwrap();
    let leaf = "camera_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.mp4";
    let camera = camera_dir.join(leaf);
    assert!(std::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:size=64x64:rate=10:duration=3",
            "-pix_fmt",
            "yuv420p",
            "-f",
            "mp4"
        ])
        .arg(&camera)
        .status()
        .unwrap()
        .success());
    record_recovery::camera_timing::CameraTimingPin::publish_first(
        &capture, &id, leaf, &camera, 0, 0, 0,
    )
    .unwrap();
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(result["camera_only_cut_recovered"], true);
    assert_eq!(result["camera_file_recovered"], true);
    assert_eq!(result["camera_recovered"], true);
    assert_eq!(result["camera_timing_verified"], true);
    assert_eq!(result["presentation_recovered_as"], "baked");
    assert_eq!(result["clip_ids"].as_array().unwrap().len(), 1);
    assert!(result["take_path"]
        .as_str()
        .unwrap()
        .ends_with("recovered-camera-baked.mp4"));
    assert!(result["recovered_ms"].as_u64().unwrap() >= 2900);
    assert_eq!(
        record_recovery::read_manifest(&capture)
            .unwrap()
            .receipt
            .unwrap()
            .source
            .as_deref(),
        Some("recovered.mp4")
    );
}
