use std::fs;
use std::io::Write;

use tempfile::tempdir;

use crate::manifest::AppendFault;
use crate::{
    read_manifest, CaptureStart, CheckpointFacts, EmptyOpenPart, ManifestOwner, MediaFacts,
    PauseSpan, MANIFEST_FILE,
};

fn media(duration_ms: u64) -> MediaFacts {
    MediaFacts {
        duration_ms,
        decoded_video_frames: 1,
        has_audio: false,
        width: None,
        height: None,
        codec_name: None,
        avg_frame_rate: None,
        r_frame_rate: None,
        color: None,
    }
}

fn publish_part(owner: &mut ManifestOwner, sequence: u64, start_ms: u64, end_ms: u64) {
    let staging = owner.begin_segment(sequence, start_ms).unwrap();
    fs::write(&staging, b"verified-picture-bytes").unwrap();
    owner
        .publish(
            sequence,
            &staging,
            CheckpointFacts {
                start_ms,
                end_ms,
                event_offset_ms: start_ms,
                audio_offset_ms: None,
            },
            media(end_ms - start_ms),
        )
        .unwrap();
}

fn closed_empty<'a>(encoder_path: &'a std::path::Path) -> EmptyOpenPart<'a> {
    EmptyOpenPart {
        accepted_frames: 0,
        writer_closed: true,
        encoder_path,
    }
}

#[test]
fn ordinary_stop_discards_empty_tail_without_inventing_a_pause() {
    let dir = tempdir().unwrap();
    let mut owner =
        ManifestOwner::begin(dir.path(), CaptureStart::new("stop-tail", 15_000)).unwrap();
    publish_part(&mut owner, 0, 0, 1_000);
    let staging = owner.begin_segment(1, 1_000).unwrap();
    let stage_dir = staging.parent().unwrap().to_path_buf();
    let before = fs::read_to_string(dir.path().join(MANIFEST_FILE)).unwrap();

    owner
        .discard_empty_open_at_stop(1, 1_000, closed_empty(&staging))
        .unwrap();

    let after = fs::read_to_string(dir.path().join(MANIFEST_FILE)).unwrap();
    assert!(after.starts_with(&before));
    assert_eq!(after.lines().count(), before.lines().count() + 1);
    assert!(!after.contains("pause_start"));
    assert!(!stage_dir.exists());
    let manifest = read_manifest(dir.path()).unwrap();
    assert!(!manifest.has_open_segment());
    assert!(!manifest.has_pauses());
    assert_eq!(manifest.checkpoints.len(), 1);
    assert_eq!(manifest.checkpoints[0].facts.end_ms, 1_000);
    assert_eq!(owner.manifest().checkpoints, manifest.checkpoints);
}

#[test]
fn rapid_resume_stop_preserves_prior_checkpoint_and_real_pause_only() {
    let dir = tempdir().unwrap();
    let mut owner =
        ManifestOwner::begin(dir.path(), CaptureStart::new("resume-stop", 15_000)).unwrap();
    publish_part(&mut owner, 0, 0, 1_000);
    owner.pause_start(1_000).unwrap();
    owner.pause_end(2_000).unwrap();
    let staging = owner.begin_segment(1, 2_000).unwrap();

    owner
        .discard_empty_open_at_stop(1, 2_000, closed_empty(&staging))
        .unwrap();

    let manifest = read_manifest(dir.path()).unwrap();
    assert!(!manifest.has_open_segment());
    assert_eq!(manifest.checkpoints.len(), 1);
    assert_eq!(
        manifest.pause_spans().spans(),
        &[PauseSpan {
            start_ms: 1_000,
            end_ms: 2_000
        }]
    );
    let journal = fs::read_to_string(dir.path().join(MANIFEST_FILE)).unwrap();
    assert_eq!(journal.matches("pause_start").count(), 1);
    assert_eq!(journal.matches("pause_end").count(), 1);
}

#[test]
fn empty_first_take_or_unproven_open_part_stays_open() {
    let dir = tempdir().unwrap();
    let mut owner =
        ManifestOwner::begin(dir.path(), CaptureStart::new("no-picture", 15_000)).unwrap();
    let staging = owner.begin_segment(0, 0).unwrap();
    let before = fs::read(dir.path().join(MANIFEST_FILE)).unwrap();
    assert!(owner
        .discard_empty_open_at_stop(0, 0, closed_empty(&staging))
        .is_err());
    assert_eq!(fs::read(dir.path().join(MANIFEST_FILE)).unwrap(), before);
    assert!(owner.manifest().has_open_segment());

    let dir = tempdir().unwrap();
    let mut owner = ManifestOwner::begin(dir.path(), CaptureStart::new("guard", 15_000)).unwrap();
    publish_part(&mut owner, 0, 0, 1_000);
    let staging = owner.begin_segment(1, 1_000).unwrap();
    let before = fs::read(dir.path().join(MANIFEST_FILE)).unwrap();
    assert!(owner
        .discard_empty_open_at_stop(2, 1_000, closed_empty(&staging))
        .is_err());
    assert!(owner
        .discard_empty_open_at_stop(1, 1_001, closed_empty(&staging))
        .is_err());
    assert!(owner
        .discard_empty_open_at_stop(
            1,
            1_000,
            EmptyOpenPart {
                writer_closed: false,
                ..closed_empty(&staging)
            }
        )
        .is_err());
    assert!(owner
        .discard_empty_open_at_stop(
            1,
            1_000,
            EmptyOpenPart {
                accepted_frames: 1,
                ..closed_empty(&staging)
            }
        )
        .is_err());
    fs::write(&staging, b"container header").unwrap();
    assert!(owner
        .discard_empty_open_at_stop(1, 1_000, closed_empty(&staging))
        .is_err());
    assert_eq!(fs::read(dir.path().join(MANIFEST_FILE)).unwrap(), before);
    assert!(owner.manifest().has_open_segment());
}

#[test]
fn planted_discard_fact_cannot_hide_a_first_take_or_nonzero_tail() {
    for (has_prefix, sequence, at_ms) in [(false, 0, 0), (true, 1, 1_001), (true, 2, 1_000)] {
        let dir = tempdir().unwrap();
        let mut owner =
            ManifestOwner::begin(dir.path(), CaptureStart::new("planted", 15_000)).unwrap();
        if has_prefix {
            publish_part(&mut owner, 0, 0, 1_000);
        }
        let open_sequence = if has_prefix { 1 } else { 0 };
        let open_start_ms = if has_prefix { 1_000 } else { 0 };
        let _staging = owner.begin_segment(open_sequence, open_start_ms).unwrap();
        drop(owner);
        let mut journal = fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join(MANIFEST_FILE))
            .unwrap();
        writeln!(
            journal,
            "{{\"kind\":\"discard_empty_open\",\"sequence\":{sequence},\"at_ms\":{at_ms}}}"
        )
        .unwrap();
        assert!(read_manifest(dir.path()).is_err());
    }
}

#[test]
fn failed_discard_append_keeps_open_part_and_its_staging_for_retry() {
    let dir = tempdir().unwrap();
    let mut owner =
        ManifestOwner::begin(dir.path(), CaptureStart::new("retry-stop", 15_000)).unwrap();
    publish_part(&mut owner, 0, 0, 1_000);
    let staging = owner.begin_segment(1, 1_000).unwrap();
    let stage_dir = staging.parent().unwrap().to_path_buf();
    let before = fs::read(dir.path().join(MANIFEST_FILE)).unwrap();

    owner.set_next_append_fault(AppendFault::WritePartialPayload);
    assert!(owner
        .discard_empty_open_at_stop(1, 1_000, closed_empty(&staging))
        .is_err());
    assert_eq!(fs::read(dir.path().join(MANIFEST_FILE)).unwrap(), before);
    assert!(owner.manifest().has_open_segment());
    assert!(stage_dir.is_dir());

    owner
        .discard_empty_open_at_stop(1, 1_000, closed_empty(&staging))
        .unwrap();
    assert!(!stage_dir.exists());
    assert!(!read_manifest(dir.path()).unwrap().has_open_segment());
}
