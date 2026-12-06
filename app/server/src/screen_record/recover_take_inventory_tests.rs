//! Follow-up of the damaged-journal notice line: the two inventories
//! (`screen_record.pending` `can_recover`, `screen_record.recovery_status`
//! `recoverable`) offer recovery exactly where `screen_record.recover` goes
//! on. Each case checks both inventories AND the recover verb itself.

use super::*;
use crate::screen_record::pending_recordings::journal_tests::row_of;
use crate::screen_record::recovery::status_page;

fn plain_mic(capture: &Path) {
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
}

fn complete_receipt(capture: &Path) {
    let mut owner = record_recovery::ManifestOwner::open(capture).unwrap();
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
}

/// What the three surfaces say about one capture folder.
struct Offers {
    pending: bool,
    status: bool,
    media: bool,
}

fn offers(id: &str, dir: &Path, capture: &Path) -> Offers {
    let page = status_page(capture.parent().unwrap(), None, 50).unwrap();
    let item = page
        .captures
        .iter()
        .find(|item| item.capture_id == id)
        .expect("listed");
    Offers {
        pending: row_of(id, dir)["can_recover"] == true,
        status: item.recoverable,
        media: crate::screen_record::pending_recordings::has_recoverable_media(capture),
    }
}

async fn recover_refused(state: &AppState, id: &str) -> CutError {
    match recover_handler(state, json!({"capture_id": id}), Actor::system()).await {
        Err(error) => error,
        Ok(_) => panic!("recover must refuse"),
    }
}

fn assert_nothing_offered(offers: &Offers) {
    assert!(!offers.pending, "pending can_recover");
    assert!(!offers.status, "recovery_status recoverable");
    assert!(!offers.media, "has_recoverable_media");
}

#[tokio::test]
async fn a_non_plain_result_with_a_plain_microphone_file_is_not_offered() {
    let (_temp, dir, state) = project("inventory-not-plain-result").await;
    let (id, capture) = interrupted_capture(&dir);
    complete_receipt(&capture);
    // A folder where the named result file should be: not an ordinary file.
    std::fs::create_dir(capture.join("source.mp4")).unwrap();
    plain_mic(&capture);
    assert_nothing_offered(&offers(&id, &dir, &capture));
    let refused = recover_refused(&state, &id).await;
    assert!(
        refused.message.contains("link or not an ordinary file"),
        "{refused:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_result_with_a_plain_microphone_file_is_not_offered() {
    let (_temp, dir, state) = project("inventory-linked-result").await;
    let (id, capture) = interrupted_capture(&dir);
    complete_receipt(&capture);
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("other.mp4"), b"not this recording").unwrap();
    std::os::unix::fs::symlink(outside.path().join("other.mp4"), capture.join("source.mp4"))
        .unwrap();
    plain_mic(&capture);
    assert_nothing_offered(&offers(&id, &dir, &capture));
    let refused = recover_refused(&state, &id).await;
    assert!(
        refused.message.contains("link or not an ordinary file"),
        "{refused:?}"
    );
    assert_eq!(
        std::fs::read(outside.path().join("other.mp4")).unwrap(),
        b"not this recording"
    );
}

#[tokio::test]
async fn a_linked_result_with_a_readable_camera_file_is_not_offered() {
    let (_temp, dir, state) = project("inventory-not-plain-camera").await;
    let (id, capture) = interrupted_capture(&dir);
    complete_receipt(&capture);
    std::fs::create_dir(capture.join("source.mp4")).unwrap();
    std::fs::create_dir(capture.join("camera")).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/first-edit-sample.mp4"),
        capture.join("camera/unbound.mp4"),
    )
    .unwrap();
    assert_nothing_offered(&offers(&id, &dir, &capture));
    recover_refused(&state, &id).await;
}

#[tokio::test]
async fn an_unreadable_journal_with_a_plain_microphone_file_is_not_offered() {
    let (_temp, dir, state) = project("inventory-unreadable-journal").await;
    let (id, capture) = interrupted_capture(&dir);
    plain_mic(&capture);
    std::fs::write(
        capture.join(record_recovery::MANIFEST_FILE),
        b"this is not a journal",
    )
    .unwrap();
    assert!(record_recovery::read_manifest(&capture).is_err());
    assert_nothing_offered(&offers(&id, &dir, &capture));
    let refused = recover_refused(&state, &id).await;
    assert!(
        refused.message.contains("journal cannot be read"),
        "{refused:?}"
    );
}

/// Control: with an ordinary result the sound-only offer is unchanged.
#[tokio::test]
async fn a_readable_journal_with_a_plain_microphone_file_is_still_offered() {
    let (_temp, dir, state) = project("inventory-control-sound").await;
    let (id, capture) = interrupted_capture(&dir);
    plain_mic(&capture);
    let seen = offers(&id, &dir, &capture);
    assert!(seen.pending && seen.status && seen.media);
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(result["video_recovered"], false);
}

/// Item 4: a paused take with an admitted settings cut (camera-only), the
/// fixture of `interrupted_camera_only_take_keeps_unbound_camera_file_off_timeline`.
#[tokio::test]
async fn a_camera_only_settings_cut_take_is_recoverable_in_status_as_recover_adds_it() {
    let (_temp, dir, state) = project("inventory-camera-only").await;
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
    // The decision recover itself takes first.
    assert!(
        crate::screen_record::paused_take_guard::recoverable_pause_manifest(&capture)
            .unwrap()
            .is_some()
    );
    let page = status_page(capture.parent().unwrap(), None, 50).unwrap();
    let item = serde_json::to_value(&page.captures[0]).unwrap();
    assert_eq!(item["recoverable"], true, "{item}");
    assert!(item.get("message").is_none(), "{item}");
    assert_eq!(row_of(&id, &dir)["can_recover"], true);
    let result = recover_handler(&state, json!({"capture_id": id}), Actor::system())
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(result["camera_only_cut_recovered"], true, "{result}");
}
