use super::*;
use record_recovery::{CaptureStart, ManifestOwner, RecoveryReceipt, RecoveryState};

const MESSAGE: &str = "This recording was paused. This version of ShellX Cut cannot recover a paused recording yet. Its folder is kept.";

fn fixture(cache: &Path, id: &str, pause: bool, closed: bool, sealed: bool) -> std::path::PathBuf {
    let root = cache.join(id);
    std::fs::create_dir_all(&root).unwrap();
    let mut owner = ManifestOwner::begin(&root, CaptureStart::new(id, 15_000)).unwrap();
    if pause {
        owner.pause_start(500).unwrap();
        if closed {
            owner.pause_end(1_500).unwrap();
        }
    }
    if sealed {
        owner
            .publish_receipt(RecoveryReceipt {
                state: RecoveryState::Complete,
                recovered_segments: 0,
                lost_tail_ms: Some(0),
                lost_tail_lower_bound_ms: 0,
                lost_tail_upper_bound_ms: Some(0),
                audio_first_packet_offset_ms: Some(250),
                source: Some("source.mp4".into()),
                note: "fixture".into(),
            })
            .unwrap();
    }
    root
}

fn write_completion_projection(capture: &Path) {
    record_recovery::replace_synced(
        &capture.join("project.json"),
        br#"{"source_video":"source.mp4"}"#,
    )
    .unwrap();
}

#[test]
fn completed_takes_keep_their_receipt_without_a_pause_refusal() {
    let temp = tempfile::tempdir().unwrap();
    for (id, pause) in [("cap_paused", true), ("cap_normal", false)] {
        let capture = fixture(temp.path(), id, pause, pause, true);
        let source = capture.join("source.mp4");
        if pause {
            let staged = capture.join("producer-stage.mp4");
            std::fs::copy(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/first-edit-sample.mp4"),
                &staged,
            )
            .unwrap();
            let manifest = record_recovery::read_manifest(&capture).unwrap();
            record_recovery::publish_verified_source(&staged, &source, &manifest).unwrap();
        } else {
            std::fs::write(source, b"video").unwrap();
        }
        write_completion_projection(&capture);
    }

    let page = status_page(temp.path(), None, 50).unwrap();
    assert_eq!(page.captures.len(), 2);
    for row in page.captures {
        assert_eq!(
            row.status.state,
            record_recovery::CaptureRecoveryState::Complete
        );
        assert_eq!(row.message, None, "{}", row.capture_id);
        assert_eq!(row.status.receipt.unwrap().state, RecoveryState::Complete);
    }

    let source = std::fs::OpenOptions::new()
        .write(true)
        .open(temp.path().join("cap_paused/source.mp4"))
        .unwrap();
    let original = source.metadata().unwrap();
    let modified = original.modified().unwrap();
    source
        .set_times(
            std::fs::FileTimes::new()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(60)),
        )
        .unwrap();
    assert_eq!(source.metadata().unwrap().len(), original.len());
    assert_completion_refused(temp.path());

    source.set_len(original.len() + 1).unwrap();
    source
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(source.metadata().unwrap().modified().unwrap(), modified);
    assert_completion_refused(temp.path());
}

fn assert_completion_refused(cache: &Path) {
    let page = status_page(cache, Some("cap_normal"), 50).unwrap();
    let row = &page.captures[0];
    assert_eq!(row.capture_id, "cap_paused");
    assert_eq!(row.message, Some(MESSAGE));
    assert!(!row.recoverable);
    assert!(row.status.receipt.is_none());
}

#[cfg(unix)]
#[test]
fn completed_pause_status_accepts_a_sparse_source_without_hashing_it() {
    let temp = tempfile::tempdir().unwrap();
    let capture = fixture(temp.path(), "cap_paused", true, true, true);
    let source = capture.join("source.mp4");
    let file = std::fs::File::create(&source).unwrap();
    // This sparse fixture is larger than the full-hash gate admits. The
    // placeholder digest also cannot serve as verification of its media.
    file.set_len(65 << 30).unwrap();
    let manifest = record_recovery::read_manifest(&capture).unwrap();
    let binding = record_recovery::paused_source_binding(&capture, &manifest).unwrap();
    assert!(cut_media::cache_trust::remember_paused_source_hash(
        &source,
        &binding,
        &"0".repeat(64),
        Some(&file.metadata().unwrap()),
    ));
    write_completion_projection(&capture);

    let page = status_page(temp.path(), None, 50).unwrap();
    assert_eq!(page.captures[0].message, None);
    assert!(page.captures[0].status.receipt.is_some());
    assert!(!record_recovery::source_origin_matches(&capture, &manifest, &source).unwrap());
}

#[test]
fn completed_pause_claim_without_producer_origin_keeps_the_refusal() {
    let temp = tempfile::tempdir().unwrap();
    for (id, closed) in [("cap_open_pause", false), ("cap_closed_pause", true)] {
        let capture = fixture(temp.path(), id, true, closed, true);
        std::fs::write(capture.join("source.mp4"), b"video").unwrap();
        write_completion_projection(&capture);
    }

    let page = status_page(temp.path(), None, 50).unwrap();
    assert_eq!(page.captures.len(), 2);
    for row in page.captures {
        assert_eq!(
            row.status.state,
            record_recovery::CaptureRecoveryState::Complete
        );
        assert_eq!(row.message, Some(MESSAGE), "{}", row.capture_id);
        assert!(!row.recoverable);
        assert!(row.status.receipt.is_none());
    }
}

#[test]
fn paused_status_has_refusal_without_receipt_times() {
    let temp = tempfile::tempdir().unwrap();
    let capture = fixture(temp.path(), "cap_paused", true, true, true);
    std::fs::write(capture.join("source.mp4"), b"video").unwrap();
    let before = std::fs::read(capture.join(record_recovery::MANIFEST_FILE)).unwrap();
    let page = status_page(temp.path(), None, 50).unwrap();
    let row = serde_json::to_value(&page.captures[0]).unwrap();
    assert_eq!(row["message"], MESSAGE);
    assert_eq!(row["recoverable"], false);
    assert!(row["receipt"].is_null());
    assert!(row["held_last_frame_ms"].is_null());
    assert!(row.get("lost_tail_ms").is_none());
    assert_eq!(
        std::fs::read(capture.join(record_recovery::MANIFEST_FILE)).unwrap(),
        before
    );
}

#[test]
fn paused_sealed_receipt_never_claims_a_saved_or_lost_time() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("cap_paused");
    std::fs::create_dir_all(&root).unwrap();
    let mut owner = ManifestOwner::begin(&root, CaptureStart::new("cap_paused", 15_000)).unwrap();
    let staging = owner.begin_segment(0, 0).unwrap();
    std::fs::write(&staging, b"video checkpoint").unwrap();
    owner
        .publish(
            0,
            &staging,
            record_recovery::CheckpointFacts {
                start_ms: 0,
                end_ms: 250,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            record_recovery::MediaFacts {
                duration_ms: 250,
                decoded_video_frames: 1,
                has_audio: false,
                width: None,
                height: None,
                codec_name: None,
                avg_frame_rate: None,
                r_frame_rate: None,
                color: None,
            },
        )
        .unwrap();
    owner.pause_start(500).unwrap();
    owner.pause_end(1_500).unwrap();
    owner
        .publish_receipt(RecoveryReceipt {
            state: RecoveryState::Quarantined,
            recovered_segments: 0,
            lost_tail_ms: Some(250),
            lost_tail_lower_bound_ms: 250,
            lost_tail_upper_bound_ms: Some(250),
            audio_first_packet_offset_ms: Some(100),
            source: None,
            note: "fixture".into(),
        })
        .unwrap();
    assert_eq!(
        record_recovery::read_manifest(&root)
            .unwrap()
            .receipt
            .unwrap()
            .lost_tail_ms,
        Some(250)
    );
    let page = status_page(temp.path(), None, 50).unwrap();
    let row = serde_json::to_value(&page.captures[0]).unwrap();
    assert!(
        row["receipt"].is_null(),
        "paused receipt leaked: {}",
        row["receipt"]
    );
    assert!(row["held_last_frame_ms"].is_null());
}

#[test]
fn open_pause_is_listed_without_a_recovery_offer() {
    let temp = tempfile::tempdir().unwrap();
    fixture(temp.path(), "cap_open", true, false, false);
    let page = status_page(temp.path(), None, 50).unwrap();
    let row = serde_json::to_value(&page.captures[0]).unwrap();
    assert_eq!(row["message"], MESSAGE);
    assert_eq!(row["recoverable"], false);
    assert!(row["receipt"].is_null());
}

#[test]
fn normal_receipt_projection_is_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let capture = fixture(temp.path(), "cap_normal", false, false, true);
    std::fs::write(capture.join("source.mp4"), b"video").unwrap();
    let original = serde_json::to_value(record_recovery::recovery_status(&capture)).unwrap();
    let page = status_page(temp.path(), None, 50).unwrap();
    let row = serde_json::to_value(&page.captures[0]).unwrap();
    assert_eq!(row["receipt"], original["receipt"]);
    assert_eq!(row["held_last_frame_ms"], original["held_last_frame_ms"]);
    assert!(row.get("message").is_none());
    assert_eq!(row["recoverable"], true);
}
