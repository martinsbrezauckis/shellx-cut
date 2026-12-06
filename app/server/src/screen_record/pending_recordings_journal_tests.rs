//! Round 4: the pending row, the public recovery status and the notice agree
//! with the checking route for a received recording whose receipt is coherent
//! but false (the files it names are absent or changed).

use super::*;

const DAMAGED: &str = "This recording's log is damaged or was changed.";

fn segment(owner: &mut record_recovery::ManifestOwner, sequence: u64) {
    let staging = owner.begin_segment(sequence, sequence * 10_000).unwrap();
    std::fs::write(&staging, format!("part-{sequence}")).unwrap();
    owner
        .publish(
            sequence,
            &staging,
            record_recovery::CheckpointFacts {
                start_ms: sequence * 10_000,
                end_ms: (sequence + 1) * 10_000,
                event_offset_ms: sequence * 10_000,
                audio_offset_ms: None,
            },
            record_recovery::MediaFacts {
                duration_ms: 10_000,
                decoded_video_frames: 1,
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

/// `parts` checkpoints under a coherent Complete receipt naming `source.mp4`
/// (written only when `with_source`).
pub(crate) fn received(id: &str, parts: u64, with_source: bool) -> (tempfile::TempDir, PathBuf) {
    let project = tempfile::tempdir().unwrap();
    let capture = project.path().join("cache").join("screen_record").join(id);
    std::fs::create_dir_all(&capture).unwrap();
    let mut owner =
        record_recovery::ManifestOwner::begin(&capture, record_recovery::CaptureStart::new(id, 1))
            .unwrap();
    for sequence in 0..parts {
        segment(&mut owner, sequence);
    }
    owner
        .publish_receipt(record_recovery::RecoveryReceipt {
            state: record_recovery::RecoveryState::Complete,
            recovered_segments: parts,
            lost_tail_ms: Some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: Some(0),
            audio_first_packet_offset_ms: None,
            source: Some("source.mp4".into()),
            note: "test".into(),
        })
        .unwrap();
    drop(owner);
    if with_source {
        std::fs::write(capture.join("source.mp4"), b"stitched").unwrap();
    }
    (project, capture)
}

pub(crate) fn row_of(id: &str, project: &Path) -> Value {
    note_started(id, project);
    let row = all_notes()
        .iter()
        .filter(|note| note.capture_id == id)
        .find_map(describe)
        .expect("listed");
    remove(id);
    row
}

pub(crate) fn id(tag: &str) -> String {
    format!("cap_r4_{}_{tag}", std::process::id())
}

#[test]
fn a_coherent_complete_receipt_with_an_absent_source_is_not_offered_as_saved() {
    let id = id("nosource");
    let (project, capture) = received(&id, 0, false);
    let row = row_of(&id, project.path());
    assert_eq!(row["can_recover"], false, "{row}");
    assert!(
        record_recovery::recovery_status(&capture)
            .receipt
            .is_none_or(|receipt| receipt.source.is_none()),
        "the checked status names no result file that is absent"
    );
    let message = row["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert!(!message.contains("can be added"), "{message}");
    assert!(!message.contains("finished"), "{message}");
    assert_ne!(row["situation"], "saved_not_added", "{row}");
    assert!(!has_recoverable_media(&capture));
}

#[test]
fn a_forged_complete_receipt_over_a_changed_part_projects_only_verified_counts() {
    let id = id("changed");
    let (project, capture) = received(&id, 2, true);
    std::fs::write(capture.join("checkpoints/segment-000001.mp4"), b"changed").unwrap();
    let row = row_of(&id, project.path());
    assert_eq!(row["checkpoints"], 1, "{row}");
    assert_ne!(row["recovery_state"], "complete", "{row}");
    let message = row["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    // The recorded-time denominator is not the failed part's claimed end.
    assert!(
        !message.contains("of about 20 s") && !message.contains("of about 20"),
        "{message}"
    );
    // The receipt names a finished file: its length is not the kept part's.
    assert!(row.get("recorded_ms_at_least").is_none(), "{row}");
}

#[test]
fn an_intact_finished_recording_is_still_saved_and_complete() {
    let id = id("intact");
    let (project, capture) = received(&id, 2, true);
    let row = row_of(&id, project.path());
    assert_eq!(row["can_recover"], true, "{row}");
    assert_eq!(row["recovery_state"], "complete");
    assert_eq!(row["checkpoints"], 2);
    assert!(row.get("journal_problem").is_none());
    assert!(has_recoverable_media(&capture));
}

/// A 20-second mono sound file, as a finished recording leaves it.
fn twenty_seconds_of_sound(path: &Path) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for _ in 0..8_000 * 20 {
        writer.write_sample(0i16).unwrap();
    }
    writer.finalize().unwrap();
}

#[test]
fn a_part_dropped_by_the_check_is_never_called_not_saved() {
    let id = id("dropped-words");
    let (project, capture) = received(&id, 2, true);
    std::fs::write(capture.join("checkpoints/segment-000001.mp4"), b"changed").unwrap();
    twenty_seconds_of_sound(&capture.join("mic.wav"));
    let row = row_of(&id, project.path());
    let message = row["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert!(!message.contains("not saved"), "{message}");
    // The finished file is what recover adds, so no length of the kept part.
    assert!(
        message.contains("finished recording can be added as the file it is"),
        "{message}"
    );
    assert!(!message.contains("can be recovered"), "{message}");
}

fn row_saved_on_close(id: &str, project: &Path) -> Value {
    note_started(id, project);
    after_stop_saved(id, true);
    let row = all_notes()
        .iter()
        .filter(|note| note.capture_id == id)
        .find_map(describe)
        .expect("listed");
    remove(id);
    row
}

#[test]
fn a_saved_on_close_note_yields_to_a_failed_check() {
    let id = id("closed-damaged");
    let (project, _capture) = received(&id, 2, true);
    std::fs::write(
        project
            .path()
            .join("cache/screen_record")
            .join(&id)
            .join("checkpoints/segment-000001.mp4"),
        b"changed",
    )
    .unwrap();
    let row = row_saved_on_close(&id, project.path());
    let message = row["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert!(!message.contains("was saved"), "{message}");
    assert!(!message.contains("the take"), "{row}");
    assert!(
        !row["suggested_action"]
            .as_str()
            .unwrap()
            .contains("add the take"),
        "{row}"
    );
}

#[test]
fn a_saved_on_close_note_over_an_absent_result_file_claims_nothing_saved() {
    let id = id("closed-nosource");
    let (project, _capture) = received(&id, 0, false);
    let row = row_saved_on_close(&id, project.path());
    let message = row["message"].as_str().unwrap();
    assert_eq!(row["can_recover"], false, "{row}");
    assert!(!message.contains("The recording was saved"), "{message}");
    assert!(!message.contains("can be added"), "{message}");
    assert_eq!(row["situation"], "nothing_saved", "{row}");
}

#[test]
fn an_intact_saved_on_close_note_keeps_its_words() {
    let id = id("closed-intact");
    let (project, _capture) = received(&id, 2, true);
    let row = row_saved_on_close(&id, project.path());
    assert!(row["message"]
        .as_str()
        .unwrap()
        .contains("was saved but is not on the timeline yet"));
    assert!(row.get("journal_problem").is_none());
}

#[test]
fn a_dropped_receipt_with_a_finished_file_still_offers_what_recover_adds() {
    // Round 4b item 1: the saved test reads the checked status, and a
    // contradicted receipt's file name is only a gate.
    let id = id("dropped-source");
    let (project, capture) = received(&id, 2, true);
    std::fs::write(capture.join("checkpoints/segment-000001.mp4"), b"changed").unwrap();
    let status = record_recovery::recovery_status(&capture);
    assert!(status.receipt.is_none() && status.journal_problem.is_some());
    let row = row_of(&id, project.path());
    assert_eq!(row["can_recover"], true, "{row}");
}

#[test]
fn a_dropped_receipt_naming_an_absent_file_is_not_offered_as_a_finished_video() {
    let id = id("dropped-nosource");
    let (project, capture) = received(&id, 2, false);
    std::fs::write(capture.join("checkpoints/segment-000001.mp4"), b"changed").unwrap();
    let row = row_of(&id, project.path());
    assert_ne!(row["situation"], "saved_not_added", "{row}");
    assert!(
        !row["message"]
            .as_str()
            .unwrap()
            .contains("finished recording can be added"),
        "{row}"
    );
}

// ---- Round 5: one admission for the inventories and for recover ----

fn row_after(id: &str, project: &Path, failed: bool) -> Value {
    note_started(id, project);
    if failed {
        after_failure(id, false);
    }
    let row = all_notes()
        .iter()
        .filter(|note| note.capture_id == id)
        .find_map(describe)
        .expect("listed");
    remove(id);
    row
}

#[test]
fn a_finished_file_under_a_changed_first_part_is_offered_like_recover_adds_it() {
    let id = id("first-changed");
    let (project, capture) = received(&id, 2, true);
    std::fs::write(capture.join("checkpoints/segment-000000.mp4"), b"changed").unwrap();
    let status = record_recovery::recovery_status(&capture);
    assert_eq!(status.journal_problem.as_ref().unwrap().parts_kept, 0);
    assert!(status.receipt.is_none());
    let row = row_of(&id, project.path());
    assert_eq!(row["can_recover"], true, "{row}");
    let message = row["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert!(!message.contains("Nothing can be recovered"), "{message}");
    assert!(
        message.contains("finished recording can be added as the file it is"),
        "{message}"
    );
    assert_ne!(row["situation"], "nothing_saved", "{row}");
    assert!(
        row.get("recovered_ms").is_none(),
        "no length is claimed before recover probes the file: {row}"
    );
    assert!(has_recoverable_media(&capture));
}

#[test]
fn a_changed_first_part_without_a_finished_file_offers_nothing() {
    let id = id("first-changed-nosource");
    let (project, capture) = received(&id, 2, false);
    std::fs::write(capture.join("checkpoints/segment-000000.mp4"), b"changed").unwrap();
    let row = row_of(&id, project.path());
    assert_eq!(row["can_recover"], false, "{row}");
    assert!(!has_recoverable_media(&capture));
}

#[test]
fn the_failed_and_interrupted_rows_claim_only_what_was_checked() {
    for failed in [true, false] {
        let id = id(if failed {
            "row-failed"
        } else {
            "row-interrupted"
        });
        let (project, capture) = received(&id, 2, true);
        std::fs::write(capture.join("checkpoints/segment-000000.mp4"), b"changed").unwrap();
        twenty_seconds_of_sound(&capture.join("mic.wav"));
        let row = row_after(&id, project.path(), failed);
        assert_eq!(row["can_recover"], true, "{row}");
        let text = format!("{} {}", row["message"], row["suggested_action"]);
        assert!(text.contains(DAMAGED), "{text}");
        assert!(!text.contains("was saved"), "{text}");
        assert!(!text.contains("What was saved"), "{text}");
        assert!(!text.contains("add what was saved"), "{text}");
        assert!(text.contains("what Cut could check"), "{text}");
    }
}

#[test]
fn intact_failed_and_interrupted_rows_keep_their_words() {
    let id1 = id("row-failed-intact");
    let (project, _capture) = received(&id1, 2, true);
    let row = row_after(&id1, project.path(), true);
    assert!(
        row["message"].as_str().unwrap().contains("was saved."),
        "{row}"
    );
    assert!(row.get("journal_problem").is_none());
}

#[test]
fn nothing_saved_under_a_failed_check_does_not_say_nothing_was_saved() {
    let id = id("row-nothing-checked");
    let (project, capture) = received(&id, 2, false);
    std::fs::write(capture.join("checkpoints/segment-000000.mp4"), b"changed").unwrap();
    let row = row_of(&id, project.path());
    assert_eq!(row["situation"], "nothing_saved", "{row}");
    let message = row["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert!(
        !message.contains("before any part of it was saved"),
        "{message}"
    );
    assert!(message.contains("could be checked"), "{message}");
}

#[cfg(unix)]
#[test]
fn a_finished_file_that_is_a_link_is_not_offered_and_nothing_outside_is_read() {
    // recover refuses a result that is a link; the inventories say the same.
    let id = id("source-link");
    let (project, capture) = received(&id, 2, false);
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("other.mp4"), b"not this recording").unwrap();
    std::os::unix::fs::symlink(outside.path().join("other.mp4"), capture.join("source.mp4"))
        .unwrap();
    std::fs::write(capture.join("checkpoints/segment-000000.mp4"), b"changed").unwrap();
    let row = row_of(&id, project.path());
    assert_eq!(row["can_recover"], false, "{row}");
    assert!(!has_recoverable_media(&capture));
    assert_eq!(
        std::fs::read(outside.path().join("other.mp4")).unwrap(),
        b"not this recording"
    );
}

/// Round 6: a Complete receipt with a plain finished file and a changed SECOND
/// part. Recover imports the whole finished file, so the row must not claim
/// the one verified second as the recoverable length.
#[test]
fn a_finished_file_under_a_changed_second_part_is_not_measured_by_the_kept_part() {
    let id = id("second-changed");
    let (project, capture) = received(&id, 2, true);
    std::fs::write(capture.join("checkpoints/segment-000001.mp4"), b"changed").unwrap();
    let status = record_recovery::recovery_status(&capture);
    assert_eq!(status.journal_problem.as_ref().unwrap().parts_kept, 1);
    let row = row_of(&id, project.path());
    assert_eq!(row["can_recover"], true, "{row}");
    let message = row["message"].as_str().unwrap();
    assert!(message.contains(DAMAGED), "{message}");
    assert!(
        message.contains("finished recording can be added as the file it is"),
        "{message}"
    );
    assert!(!message.contains("can be recovered"), "{message}");
    assert_eq!(row["recovered_extent_state"], "not_measured", "{row}");
    for field in [
        "recovered_ms",
        "recorded_ms_at_least",
        "recorded_longer_unknown",
    ] {
        assert!(
            row.get(field).is_none(),
            "{field} comes from the checkpoint extent, not from the file recover adds: {row}"
        );
    }
}

/// Round 2: a received Complete recording whose two parts verify but whose
/// named result is not an ordinary file. Recover refuses the result, so the
/// row offers nothing; it must still not say that no part could be checked.
fn assert_refused_result_row_is_truthful(row: &Value) {
    assert_eq!(row["can_recover"], false, "{row}");
    assert_eq!(row["situation"], "nothing_saved", "{row}");
    assert_eq!(row["journal_problem"]["parts_kept"], 2, "{row}");
    let message = row["message"].as_str().unwrap();
    assert!(
        !message.contains("no part of its picture could be checked"),
        "{message}"
    );
    assert!(
        message.contains("finished video is not an ordinary file"),
        "{message}"
    );
    assert!(message.contains("Nothing can be recovered"), "{message}");
}

fn put_plain_mic(capture: &Path) {
    std::fs::write(capture.join("mic.wav"), vec![0_u8; 4096]).unwrap();
}

#[test]
fn a_refused_directory_result_with_verified_parts_does_not_say_no_part_was_checked() {
    let id = id("dir-result-verified");
    let (project, capture) = received(&id, 2, false);
    std::fs::create_dir(capture.join("source.mp4")).unwrap();
    put_plain_mic(&capture);
    let row = row_of(&id, project.path());
    assert_refused_result_row_is_truthful(&row);
}

#[cfg(unix)]
#[test]
fn a_refused_linked_result_with_verified_parts_does_not_say_no_part_was_checked() {
    let id = id("link-result-verified");
    let (project, capture) = received(&id, 2, false);
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("other.mp4"), b"not this recording").unwrap();
    std::os::unix::fs::symlink(outside.path().join("other.mp4"), capture.join("source.mp4"))
        .unwrap();
    put_plain_mic(&capture);
    let row = row_of(&id, project.path());
    assert_refused_result_row_is_truthful(&row);
    assert_eq!(
        std::fs::read(outside.path().join("other.mp4")).unwrap(),
        b"not this recording"
    );
}

#[test]
fn a_refused_result_with_a_camera_file_promises_no_recovery() {
    let id = id("dir-result-camera");
    let (project, capture) = received(&id, 2, false);
    std::fs::create_dir(capture.join("source.mp4")).unwrap();
    std::fs::create_dir(capture.join("camera")).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/first-edit-sample.mp4"),
        capture.join("camera/unbound.mp4"),
    )
    .unwrap();
    let row = row_of(&id, project.path());
    assert_refused_result_row_is_truthful(&row);
    let message = row["message"].as_str().unwrap();
    assert!(!message.contains("Kept for recovery"), "{message}");
    assert!(!message.contains("Recover verifies"), "{message}");
}

// ---- Round 3: verified parts, the finished file the receipt names is absent ----

fn assert_missing_result_row_is_truthful(row: &Value, parts_kept: u64) {
    assert_eq!(row["can_recover"], false, "{row}");
    assert_eq!(row["situation"], "nothing_saved", "{row}");
    assert_eq!(row["journal_problem"]["parts_kept"], parts_kept, "{row}");
    let message = row["message"].as_str().unwrap();
    assert!(!message.contains("could be checked"), "{message}");
    assert!(
        message.contains("were checked and kept")
            && message.contains("there is no finished video file Cut can add"),
        "{message}"
    );
    assert!(!message.contains("is missing"), "{message}");
    assert!(!message.contains("not an ordinary file"), "{message}");
}

#[test]
fn a_missing_finished_file_with_verified_parts_does_not_say_no_part_was_checked() {
    let id = id("missing-result-verified");
    let (project, capture) = received(&id, 2, false);
    let status = record_recovery::recovery_status(&capture);
    assert_eq!(status.journal_problem.as_ref().unwrap().parts_kept, 2);
    let row = row_of(&id, project.path());
    assert_missing_result_row_is_truthful(&row, 2);
}

#[test]
fn a_missing_finished_file_under_a_changed_second_part_says_what_was_checked() {
    let id = id("missing-result-second-changed");
    let (project, capture) = received(&id, 2, false);
    std::fs::write(capture.join("checkpoints/segment-000001.mp4"), b"changed").unwrap();
    let row = row_of(&id, project.path());
    assert_missing_result_row_is_truthful(&row, 1);
}

#[test]
fn zero_verified_parts_keep_the_no_part_sentence() {
    let id = id("missing-result-zero");
    let (project, capture) = received(&id, 2, false);
    std::fs::write(capture.join("checkpoints/segment-000000.mp4"), b"changed").unwrap();
    let row = row_of(&id, project.path());
    assert_eq!(row["journal_problem"]["parts_kept"], 0, "{row}");
    let message = row["message"].as_str().unwrap();
    assert!(
        message.contains("no part of its picture could be checked"),
        "{message}"
    );
}

#[test]
fn an_already_added_recording_with_verified_parts_does_not_say_no_part_was_checked() {
    // Round 3 row walk: the third way to a row with can_recover false and
    // parts_kept > 0 (the take is already on the timeline, a part later failed).
    let id = id("added-verified");
    let (project, capture) = received(&id, 2, true);
    std::fs::write(capture.join("checkpoints/segment-000001.mp4"), b"changed").unwrap();
    std::fs::write(
        capture.join(super::super::recover_take::ADDED_MARKER),
        b"{}",
    )
    .unwrap();
    let row = row_of(&id, project.path());
    assert_eq!(row["can_recover"], false, "{row}");
    assert_eq!(row["journal_problem"]["parts_kept"], 1, "{row}");
    let message = row["message"].as_str().unwrap();
    assert!(!message.contains("could be checked"), "{message}");
    assert!(message.contains("were checked and kept"), "{message}");
}

// ---- Round 4: say only what the checks established ----

/// Two verified parts under a valid Quarantined receipt that names no result
/// (`source: None`, zero recovered segments).
fn received_quarantined_without_source(id: &str) -> (tempfile::TempDir, PathBuf) {
    let project = tempfile::tempdir().unwrap();
    let capture = project.path().join("cache").join("screen_record").join(id);
    std::fs::create_dir_all(&capture).unwrap();
    let mut owner =
        record_recovery::ManifestOwner::begin(&capture, record_recovery::CaptureStart::new(id, 1))
            .unwrap();
    segment(&mut owner, 0);
    segment(&mut owner, 1);
    owner
        .publish_receipt(record_recovery::RecoveryReceipt {
            state: record_recovery::RecoveryState::Quarantined,
            recovered_segments: 0,
            lost_tail_ms: Some(20_000),
            lost_tail_lower_bound_ms: 20_000,
            lost_tail_upper_bound_ms: Some(20_000),
            audio_first_packet_offset_ms: None,
            source: None,
            note: "test".into(),
        })
        .unwrap();
    drop(owner);
    (project, capture)
}

fn assert_no_finished_file_sentence_only(row: &Value) {
    assert_eq!(row["can_recover"], false, "{row}");
    let message = row["message"].as_str().unwrap();
    assert!(!message.contains("could be checked"), "{message}");
    assert!(!message.contains("is missing"), "{message}");
    assert!(
        message.contains(
            "Its parts were checked and kept, but there is no finished video file Cut can add."
        ),
        "{message}"
    );
}

#[test]
fn a_zero_source_receipt_with_verified_parts_does_not_claim_a_missing_file() {
    let id = id("quarantined-zero-source");
    let (project, _capture) = received_quarantined_without_source(&id);
    let row = row_of(&id, project.path());
    assert_eq!(row["journal_problem"]["parts_kept"], 2, "{row}");
    assert_no_finished_file_sentence_only(&row);
}

#[test]
fn a_zero_source_receipt_beside_an_ordinary_source_file_does_not_claim_a_missing_file() {
    // The receipt does not name source.mp4, so the file is not checked here.
    let id = id("quarantined-zero-source-beside");
    let (project, capture) = received_quarantined_without_source(&id);
    std::fs::write(capture.join("source.mp4"), b"stitched").unwrap();
    let row = row_of(&id, project.path());
    assert_eq!(row["journal_problem"]["parts_kept"], 2, "{row}");
    assert_no_finished_file_sentence_only(&row);
}

#[test]
fn an_added_marker_beside_a_plain_result_does_not_claim_nothing_more_can_be_added() {
    // Recover does not refuse the marker, so the row may not say it cannot add.
    let id = id("added-marker-plain-result");
    let (project, capture) = received(&id, 2, true);
    std::fs::write(capture.join("checkpoints/segment-000001.mp4"), b"changed").unwrap();
    std::fs::write(
        capture.join(super::super::recover_take::ADDED_MARKER),
        b"{}",
    )
    .unwrap();
    let row = row_of(&id, project.path());
    assert_eq!(row["can_recover"], false, "{row}");
    assert_eq!(row["journal_problem"]["parts_kept"], 1, "{row}");
    let message = row["message"].as_str().unwrap();
    assert!(!message.contains("nothing more Cut can add"), "{message}");
    assert!(!message.contains("nothing Cut can add"), "{message}");
    assert!(
        message.contains("Its parts were checked and kept."),
        "{message}"
    );
}
