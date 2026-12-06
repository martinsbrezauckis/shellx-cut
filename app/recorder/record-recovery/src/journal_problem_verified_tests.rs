//! The journal-problem fact and its counts come only from what verifies on
//! disk: a receipt that agrees with its own journal proves nothing when the
//! files it names are gone or changed.

use std::fs;
use std::path::Path;

use tempfile::tempdir;

use crate::recovery_tests::segment;
use crate::{
    recovery_status, CaptureStart, ManifestOwner, RecoveryReceipt, RecoveryState, MANIFEST_FILE,
};

fn status_json(root: &Path) -> serde_json::Value {
    serde_json::to_value(recovery_status(root)).unwrap()
}

fn counts(root: &Path) -> (Option<u64>, Option<u64>) {
    let problem = &status_json(root)["journal_problem"];
    (
        problem["parts_kept"].as_u64(),
        problem["parts_dropped"].as_u64(),
    )
}

/// Two checkpoints plus a coherent terminal receipt, exactly what a finished
/// recording carries (the receipt agrees with the journal's own fields).
fn finished(root: &Path) {
    let mut owner = ManifestOwner::begin(root, CaptureStart::new("cap", 100)).unwrap();
    segment(&mut owner, 0);
    segment(&mut owner, 1);
    let source = "source.mp4";
    owner
        .publish_receipt(RecoveryReceipt {
            state: RecoveryState::Complete,
            recovered_segments: 2,
            lost_tail_ms: Some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: Some(0),
            audio_first_packet_offset_ms: None,
            source: Some(source.into()),
            note: "test".into(),
        })
        .unwrap();
    drop(owner);
    fs::write(root.join(source), b"stitched").unwrap();
}

#[test]
fn a_finished_recording_whose_files_verify_shows_no_notice() {
    let root = tempdir().unwrap();
    finished(root.path());
    assert_eq!(counts(root.path()), (None, None));
}

#[test]
fn a_coherent_complete_receipt_over_a_changed_checkpoint_is_shown_with_verified_counts() {
    let root = tempdir().unwrap();
    finished(root.path());
    fs::write(
        root.path().join("checkpoints/segment-000001.mp4"),
        b"changed",
    )
    .unwrap();
    let problem = status_json(root.path())["journal_problem"].clone();
    assert_eq!(problem["kind"], "changed");
    assert_eq!(counts(root.path()), (Some(1), Some(1)));
    assert_eq!(problem["kept_ms"], 100);
}

#[test]
fn a_coherent_complete_receipt_with_a_missing_checkpoint_keeps_only_the_verified_prefix() {
    let root = tempdir().unwrap();
    finished(root.path());
    fs::remove_file(root.path().join("checkpoints/segment-000000.mp4")).unwrap();
    assert_eq!(
        status_json(root.path())["journal_problem"]["kind"],
        "changed"
    );
    assert_eq!(counts(root.path()), (Some(0), Some(2)));
}

#[test]
fn a_coherent_receipt_whose_source_file_is_gone_is_shown() {
    let root = tempdir().unwrap();
    finished(root.path());
    fs::remove_file(root.path().join("source.mp4")).unwrap();
    assert_eq!(
        status_json(root.path())["journal_problem"]["kind"],
        "changed"
    );
    // Both checkpoints still verify: nothing is claimed about them being lost.
    assert_eq!(counts(root.path()), (Some(2), Some(0)));
}

#[cfg(unix)]
#[test]
fn a_receipt_source_that_is_a_link_is_not_trusted() {
    let root = tempdir().unwrap();
    finished(root.path());
    let outside = tempdir().unwrap();
    fs::write(outside.path().join("x.mp4"), b"outside").unwrap();
    fs::remove_file(root.path().join("source.mp4")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("x.mp4"), root.path().join("source.mp4"))
        .unwrap();
    assert_eq!(
        status_json(root.path())["journal_problem"]["kind"],
        "changed"
    );
    assert_eq!(fs::read(outside.path().join("x.mp4")).unwrap(), b"outside");
}

/// The read-only status never moves anything, so a torn tail with a changed
/// earlier checkpoint must count only the checkpoints that really verify.
#[test]
fn a_torn_tail_with_a_changed_earlier_checkpoint_shows_only_verified_parts() {
    let root = tempdir().unwrap();
    let mut owner = ManifestOwner::begin(root.path(), CaptureStart::new("cap", 100)).unwrap();
    segment(&mut owner, 0);
    segment(&mut owner, 1);
    drop(owner);
    let mut bytes = fs::read(root.path().join(MANIFEST_FILE)).unwrap();
    bytes.extend_from_slice(b"{\"kind\":\"checkpoint\",\"seq");
    fs::write(root.path().join(MANIFEST_FILE), bytes).unwrap();
    assert_eq!(counts(root.path()), (Some(2), Some(0)));
    fs::write(
        root.path().join("checkpoints/segment-000000.mp4"),
        b"changed",
    )
    .unwrap();
    assert_eq!(counts(root.path()), (Some(0), Some(2)));
    assert_eq!(
        status_json(root.path())["journal_problem"]["kind"],
        "torn_tail"
    );
    // Nothing was moved by the read.
    assert!(root.path().join("checkpoints/segment-000000.mp4").is_file());
    assert!(!root.path().join("quarantine").exists());
}

/// A receipt that kept 1 of 2 parts and agrees with its own journal, with the
/// second part gone: the missing part is a problem whatever the receipt says.
#[test]
fn a_recovered_receipt_for_one_of_two_parts_with_the_second_missing_is_shown() {
    let root = tempdir().unwrap();
    let mut owner = ManifestOwner::begin(root.path(), CaptureStart::new("cap", 100)).unwrap();
    segment(&mut owner, 0);
    segment(&mut owner, 1);
    owner
        .publish_receipt(RecoveryReceipt {
            state: RecoveryState::Recovered,
            recovered_segments: 1,
            lost_tail_ms: Some(100),
            lost_tail_lower_bound_ms: 100,
            lost_tail_upper_bound_ms: Some(100),
            audio_first_packet_offset_ms: None,
            source: Some("recovered.mp4".into()),
            note: "test".into(),
        })
        .unwrap();
    drop(owner);
    fs::write(root.path().join("recovered.mp4"), b"stitched").unwrap();
    fs::remove_file(root.path().join("checkpoints/segment-000001.mp4")).unwrap();
    assert_eq!(counts(root.path()), (Some(1), Some(1)));
    assert_eq!(
        status_json(root.path())["journal_problem"]["kind"],
        "changed"
    );
}

/// A receipt that claims 0 kept while every part verifies reports what
/// verified, not the receipt's number.
#[test]
fn a_quarantined_receipt_claiming_nothing_kept_reports_the_parts_that_verify() {
    let root = tempdir().unwrap();
    let mut owner = ManifestOwner::begin(root.path(), CaptureStart::new("cap", 100)).unwrap();
    segment(&mut owner, 0);
    segment(&mut owner, 1);
    owner
        .publish_receipt(RecoveryReceipt {
            state: RecoveryState::Quarantined,
            recovered_segments: 0,
            lost_tail_ms: Some(200),
            lost_tail_lower_bound_ms: 200,
            lost_tail_upper_bound_ms: Some(200),
            audio_first_packet_offset_ms: None,
            source: None,
            note: "test".into(),
        })
        .unwrap();
    drop(owner);
    assert_eq!(counts(root.path()), (Some(2), Some(0)));
    assert_eq!(status_json(root.path())["journal_problem"]["kept_ms"], 200);
}

#[test]
fn the_notice_is_one_fixed_sentence_about_what_cut_checked() {
    use crate::{JournalProblem, JournalProblemKind};
    assert_eq!(
        JournalProblem::new(JournalProblemKind::Changed, 2, 1, 83_000).notice,
        "This recording's log is damaged or was changed. Cut kept the parts that still match \
         what was recorded about them (up to 1:23)."
    );
    assert_eq!(
        JournalProblem::new(JournalProblemKind::Order, 0, 0, 0).notice,
        "This recording's log is damaged or was changed. Cut could not match any part of it to \
         what was recorded."
    );
}

// Round 4: the checked status view must not repeat the journal's own claims
// once a check has failed (counts, state, the named result file).

fn status_of(root: &Path) -> crate::CaptureRecoveryStatus {
    recovery_status(root)
}

#[test]
fn a_forged_complete_receipt_over_a_changed_checkpoint_reports_the_verified_counts() {
    let root = tempdir().unwrap();
    finished(root.path());
    fs::write(
        root.path().join("checkpoints/segment-000001.mp4"),
        b"changed",
    )
    .unwrap();
    let status = status_of(root.path());
    assert_eq!(status.checkpoints, 1, "only the verified prefix is counted");
    assert!(
        status
            .receipt
            .as_ref()
            .is_none_or(|receipt| receipt.recovered_segments <= 1),
        "recovered segments never exceed the verified parts"
    );
    assert_ne!(
        status.state,
        crate::CaptureRecoveryState::Complete,
        "a recording whose log failed its check does not read as complete"
    );
    // The row stays one the interface's strict reader accepts: a corrupt
    // state carries no receipt.
    assert_eq!(status.state, crate::CaptureRecoveryState::Corrupt);
    assert!(status.receipt.is_none());
}

#[test]
fn a_forged_complete_receipt_naming_an_absent_result_file_reports_no_result_file() {
    let root = tempdir().unwrap();
    finished(root.path());
    fs::remove_file(root.path().join("source.mp4")).unwrap();
    let status = status_of(root.path());
    assert!(status
        .receipt
        .as_ref()
        .is_none_or(|receipt| receipt.source.is_none()));
    assert_ne!(status.state, crate::CaptureRecoveryState::Complete);
    assert_eq!(status.checkpoints, 2, "both parts still verify");
}

#[test]
fn an_intact_finished_recording_keeps_its_complete_state_and_counts() {
    let root = tempdir().unwrap();
    finished(root.path());
    let status = status_of(root.path());
    assert_eq!(status.state, crate::CaptureRecoveryState::Complete);
    assert_eq!(status.checkpoints, 2);
    let receipt = status.receipt.unwrap();
    assert_eq!(receipt.recovered_segments, 2);
    assert_eq!(receipt.source.as_deref(), Some("source.mp4"));
}
