//! Round 4b: the recover reply tells the truth about what it added when the
//! journal failed a check (the dropped parts were saved, not lost; a finished
//! file is added as it is, with its own length).

use super::*;

const DAMAGED: &str = "This recording's log is damaged or was changed.";

fn video(path: &Path, seconds: u32) {
    let status = std::process::Command::new(cut_media::toolpath::ffmpeg())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("testsrc=duration={seconds}:size=64x64:rate=10"))
        .args(["-pix_fmt", "yuv420p"])
        .arg(path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
}

/// Publish `parts` one-second checkpoints made of real video.
fn parts(capture: &Path, parts: u64) {
    let mut owner = record_recovery::ManifestOwner::open(capture).unwrap();
    for sequence in 0..parts {
        let staging = owner.begin_segment(sequence, sequence * 1_000).unwrap();
        video(&staging, 1);
        owner
            .publish(
                sequence,
                &staging,
                record_recovery::CheckpointFacts {
                    start_ms: sequence * 1_000,
                    end_ms: (sequence + 1) * 1_000,
                    event_offset_ms: sequence * 1_000,
                    audio_offset_ms: None,
                },
                record_recovery::MediaFacts {
                    duration_ms: 1_000,
                    decoded_video_frames: 10,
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
    }
}

fn change_last_part(capture: &Path, sequence: u64) {
    let file = capture
        .join("checkpoints")
        .join(format!("segment-{sequence:06}.mp4"));
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.push(0);
    std::fs::write(file, bytes).unwrap();
}

#[tokio::test]
async fn a_finished_video_under_a_failed_check_is_reported_at_its_own_length() {
    let (_temp, dir, state) = project("finished-damaged").await;
    let (id, capture) = interrupted_capture(&dir);
    parts(&capture, 2);
    video(&capture.join("source.mp4"), 3);
    let mut owner = record_recovery::ManifestOwner::open(&capture).unwrap();
    owner
        .publish_receipt(record_recovery::RecoveryReceipt {
            state: RecoveryState::Complete,
            recovered_segments: 2,
            lost_tail_ms: Some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: Some(0),
            audio_first_packet_offset_ms: None,
            source: Some("source.mp4".into()),
            note: "test".into(),
        })
        .unwrap();
    drop(owner);
    change_last_part(&capture, 1);
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    let message = result["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert!(message.contains("added as it was saved"), "{message}");
    assert!(!message.contains("not saved"), "{message}");
    let reported = result["recovered_ms"].as_u64().unwrap();
    assert!(
        (2_900..=3_100).contains(&reported),
        "reported {reported} ms for a 3 s file: {message}"
    );
}

#[tokio::test]
async fn a_part_dropped_by_the_check_is_never_called_not_saved_in_the_reply() {
    let (_temp, dir, state) = project("dropped-damaged").await;
    let (id, capture) = interrupted_capture(&dir);
    parts(&capture, 2);
    change_last_part(&capture, 1);
    unfinished_microphone(&capture, 5);
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    let message = result["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert!(!message.contains("not saved"), "{message}");
    assert!(message.contains("Recovered 1 s."), "{message}");
}

fn finished_receipt(capture: &Path, parts: u64) {
    let mut owner = record_recovery::ManifestOwner::open(capture).unwrap();
    owner
        .publish_receipt(record_recovery::RecoveryReceipt {
            state: RecoveryState::Complete,
            recovered_segments: parts,
            lost_tail_ms: Some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: Some(0),
            audio_first_packet_offset_ms: None,
            source: Some("source.mp4".into()),
            note: "test".into(),
        })
        .unwrap();
}

#[tokio::test]
async fn a_finished_video_is_added_when_its_first_part_changed() {
    // Round 5 item 1: the case the inventories must agree with.
    let (_temp, dir, state) = project("finished-first-changed").await;
    let (id, capture) = interrupted_capture(&dir);
    parts(&capture, 2);
    video(&capture.join("source.mp4"), 3);
    finished_receipt(&capture, 2);
    change_last_part(&capture, 0);
    assert!(
        crate::screen_record::pending_recordings::has_recoverable_media(&capture),
        "the inventories offer the finished file"
    );
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    let message = result["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert!(message.contains("added as it was saved"), "{message}");
    assert_eq!(result["video_recovered"], true);
}

#[tokio::test]
async fn zero_verified_parts_with_sound_say_the_picture_could_not_be_checked() {
    let (_temp, dir, state) = project("zero-verified-sound").await;
    let (id, capture) = interrupted_capture(&dir);
    parts(&capture, 2);
    change_last_part(&capture, 0);
    unfinished_microphone(&capture, 5);
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    let message = result["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert!(!message.contains("was saved"), "{message}");
    assert!(
        !message.contains("stopped before the first part"),
        "{message}"
    );
    assert!(message.contains("could be checked"), "{message}");
}

#[tokio::test]
async fn an_intact_sound_only_recording_keeps_its_words() {
    let (_temp, dir, state) = project("sound-only-intact").await;
    let (id, capture) = interrupted_capture(&dir);
    unfinished_microphone(&capture, 5);
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    let message = result["message"].as_str().unwrap();
    assert!(
        message.contains("none of its picture was saved"),
        "{message}"
    );
    assert!(result["journal_problem"].is_null());
}

#[tokio::test]
async fn the_reported_length_is_that_of_the_file_actually_imported() {
    // A finished video whose sound is longer than its picture is joined; the
    // reply measures the joined take it imported, not the finished video.
    let (_temp, dir, state) = project("finished-joined").await;
    let (id, capture) = interrupted_capture(&dir);
    parts(&capture, 2);
    video(&capture.join("source.mp4"), 3);
    finished_receipt(&capture, 2);
    change_last_part(&capture, 1);
    unfinished_microphone(&capture, 6);
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    let take = PathBuf::from(result["take_path"].as_str().unwrap());
    let imported = cut_media::probe(&take).unwrap().duration_ms.unwrap();
    assert_eq!(
        result["recovered_ms"].as_u64().unwrap(),
        imported,
        "{}",
        result["message"]
    );
}

#[tokio::test]
async fn a_missing_finished_file_with_verified_parts_does_not_say_no_part_could_be_checked() {
    // Round 3: parts verify, the receipt names source.mp4, the file is absent.
    let (_temp, dir, state) = project("missing-result-verified").await;
    let (id, capture) = interrupted_capture(&dir);
    parts(&capture, 2);
    finished_receipt(&capture, 2);
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, "nothing_recoverable");
    assert!(!error.cause.contains("could be checked"), "{}", error.cause);
    assert!(
        error.cause.contains("were checked and kept")
            && error
                .cause
                .contains("there is no finished video file to add"),
        "{}",
        error.cause
    );
}

#[tokio::test]
async fn a_missing_finished_file_under_a_changed_second_part_names_what_was_checked() {
    let (_temp, dir, state) = project("missing-result-second-changed").await;
    let (id, capture) = interrupted_capture(&dir);
    parts(&capture, 2);
    finished_receipt(&capture, 2);
    change_last_part(&capture, 1);
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert!(!error.cause.contains("could be checked"), "{}", error.cause);
    assert!(
        error.cause.contains("were checked and kept"),
        "{}",
        error.cause
    );
}

#[tokio::test]
async fn zero_verified_parts_and_an_absent_finished_file_keep_the_no_part_cause() {
    let (_temp, dir, state) = project("missing-result-zero").await;
    let (id, capture) = interrupted_capture(&dir);
    parts(&capture, 2);
    finished_receipt(&capture, 2);
    change_last_part(&capture, 0);
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert!(
        error
            .cause
            .contains("no part of the video could be checked"),
        "{}",
        error.cause
    );
}

fn quarantined_receipt_without_source(capture: &Path) {
    let mut owner = record_recovery::ManifestOwner::open(capture).unwrap();
    owner
        .publish_receipt(record_recovery::RecoveryReceipt {
            state: RecoveryState::Quarantined,
            recovered_segments: 0,
            lost_tail_ms: Some(2_000),
            lost_tail_lower_bound_ms: 2_000,
            lost_tail_upper_bound_ms: Some(2_000),
            audio_first_packet_offset_ms: None,
            source: None,
            note: "test".into(),
        })
        .unwrap();
}

#[tokio::test]
async fn a_zero_source_receipt_with_verified_parts_does_not_claim_a_missing_file() {
    // Round 4: NoFile is also a receipt that names no result at all.
    let (_temp, dir, state) = project("zero-source-verified").await;
    let (id, capture) = interrupted_capture(&dir);
    parts(&capture, 2);
    quarantined_receipt_without_source(&capture);
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, "nothing_recoverable");
    assert!(!error.cause.contains("could be checked"), "{}", error.cause);
    assert!(!error.cause.contains("is missing"), "{}", error.cause);
    assert!(
        error.cause.contains(
            "its parts were checked and kept, but there is no finished video file to add and no sound was kept"
        ),
        "{}",
        error.cause
    );
}

#[tokio::test]
async fn a_zero_source_receipt_beside_an_ordinary_source_file_does_not_claim_a_missing_file() {
    let (_temp, dir, state) = project("zero-source-beside").await;
    let (id, capture) = interrupted_capture(&dir);
    parts(&capture, 2);
    quarantined_receipt_without_source(&capture);
    std::fs::write(capture.join("source.mp4"), b"stitched").unwrap();
    let error = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap_err();
    assert_eq!(error.code, "nothing_recoverable");
    assert!(!error.cause.contains("is missing"), "{}", error.cause);
    assert!(
        error
            .cause
            .contains("there is no finished video file to add"),
        "{}",
        error.cause
    );
}
