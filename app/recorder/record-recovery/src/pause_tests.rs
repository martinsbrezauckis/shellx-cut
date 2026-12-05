use std::fs;
use std::io::Write;
use std::time::Instant;

use tempfile::tempdir;

use crate::contract::SCHEMA;
use crate::manifest::AppendFault;
use crate::stitch::plan::MAX_TAKE_MS;
use crate::{
    read_manifest, CaptureStart, CheckpointFacts, EmptyOpenPart, ManifestError, ManifestOwner,
    MediaFacts, PauseSpan, PauseSpans, RecoveryReceipt, RecoveryState, MANIFEST_FILE,
    MAX_PAUSE_SPANS,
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
    }
}

fn publish_part(owner: &mut ManifestOwner, seq: u64, start_ms: u64, end_ms: u64) {
    let staging = owner.begin_segment(seq, start_ms).unwrap();
    fs::write(&staging, format!("part-{seq}")).unwrap();
    owner
        .publish(
            seq,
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

#[test]
fn pause_entries_append_to_v1_manifest_without_rewriting_start_line() {
    let dir = tempdir().unwrap();
    let mut owner = ManifestOwner::begin(dir.path(), CaptureStart::new("cap-1", 15_000)).unwrap();
    publish_part(&mut owner, 0, 0, 14_950);

    let before_pause = fs::read_to_string(dir.path().join(MANIFEST_FILE)).unwrap();
    let first_line_before = before_pause.lines().next().unwrap();
    assert!(first_line_before.contains(SCHEMA));
    assert_eq!(before_pause.lines().count(), 3);

    // First pause appends directly to the /1 manifest without rewriting line 1.
    owner.pause_start(14_950).unwrap();
    let after_first_pause = fs::read_to_string(dir.path().join(MANIFEST_FILE)).unwrap();
    assert!(after_first_pause.starts_with(&before_pause));
    let lines: Vec<&str> = after_first_pause.lines().collect();
    assert_eq!(lines.len(), 4);
    assert!(lines[0].contains(SCHEMA));
    assert_eq!(lines[1], before_pause.lines().nth(1).unwrap());
    assert_eq!(lines[2], before_pause.lines().nth(2).unwrap());
    assert_eq!(lines[3], r#"{"kind":"pause_start","at_ms":14950}"#);

    // Resume, second part, second pause: schema stays /1 and appends cleanly.
    owner.pause_end(25_000).unwrap();
    publish_part(&mut owner, 1, 25_000, 35_000);
    owner.pause_start(35_000).unwrap();
    owner.pause_end(40_000).unwrap();

    let manifest = read_manifest(dir.path()).unwrap();
    assert_eq!(manifest.start.schema, SCHEMA);
    assert!(manifest.has_pauses());
    assert!(!manifest.is_paused());
    assert_eq!(
        manifest.pauses.spans(),
        &[
            PauseSpan {
                start_ms: 14_950,
                end_ms: 25_000,
            },
            PauseSpan {
                start_ms: 35_000,
                end_ms: 40_000,
            },
        ]
    );
}

#[test]
fn recorder_order_at_pause_is_enforced_and_unclosed_pause_is_valid() {
    let dir = tempdir().unwrap();
    let mut owner = ManifestOwner::begin(dir.path(), CaptureStart::new("order", 15_000)).unwrap();
    let staging = owner.begin_segment(0, 0).unwrap();
    // Cannot pause while a checkpoint is still open.
    assert!(owner.pause_start(1_000).is_err());

    fs::write(&staging, b"part0").unwrap();
    owner
        .publish(
            0,
            &staging,
            CheckpointFacts {
                start_ms: 0,
                end_ms: 1_000,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            media(1_000),
        )
        .unwrap();

    // Close part -> PauseStart -> (cannot begin next part before PauseEnd) -> PauseEnd -> begin_segment.
    owner.pause_start(1_000).unwrap();
    assert!(owner.begin_segment(1, 1_500).is_err());
    assert!(owner.pause_start(1_200).is_err());

    // App dying while paused leaves a valid manifest with an open pause.
    let paused_manifest = read_manifest(dir.path()).unwrap();
    assert!(paused_manifest.is_paused());
    assert_eq!(paused_manifest.open_pause_start_ms(), Some(1_000));
    assert!(paused_manifest.pauses.spans().is_empty());

    owner.pause_end(5_000).unwrap();
    publish_part(&mut owner, 1, 5_000, 8_000);
    let resumed = read_manifest(dir.path()).unwrap();
    assert!(!resumed.is_paused());
    assert_eq!(resumed.pauses.spans().len(), 1);
}

#[test]
fn hostile_pause_manifests_are_refused_quickly() {
    let write_lines = |root: &std::path::Path, schema: &str, extra: &[String]| {
        let mut start = CaptureStart::new("hostile", 15_000);
        start.schema = schema.into();
        let mut lines = vec![serde_json::to_string(&crate::journal::Entry::Start(start)).unwrap()];
        lines.extend(extra.iter().cloned());
        fs::write(root.join(MANIFEST_FILE), format!("{}\n", lines.join("\n"))).unwrap();
    };

    // 1. Huge timestamp (10^15 ms) refused immediately with no large work.
    let dir = tempdir().unwrap();
    write_lines(
        dir.path(),
        SCHEMA,
        &[r#"{"kind":"pause_start","at_ms":1000000000000000}"#.into()],
    );
    let started = Instant::now();
    assert!(read_manifest(dir.path()).is_err());
    assert!(started.elapsed().as_millis() < 200);

    // 2. End without start.
    let dir = tempdir().unwrap();
    write_lines(
        dir.path(),
        SCHEMA,
        &[r#"{"kind":"pause_end","at_ms":1000}"#.into()],
    );
    assert!(read_manifest(dir.path()).is_err());

    // 3. Second start without end.
    let dir = tempdir().unwrap();
    write_lines(
        dir.path(),
        SCHEMA,
        &[
            r#"{"kind":"pause_start","at_ms":1000}"#.into(),
            r#"{"kind":"pause_start","at_ms":2000}"#.into(),
        ],
    );
    assert!(read_manifest(dir.path()).is_err());

    // 4. End precedes start.
    let dir = tempdir().unwrap();
    write_lines(
        dir.path(),
        SCHEMA,
        &[
            r#"{"kind":"pause_start","at_ms":2000}"#.into(),
            r#"{"kind":"pause_end","at_ms":1000}"#.into(),
        ],
    );
    assert!(read_manifest(dir.path()).is_err());

    // 5. Overlapping / out-of-order spans.
    let dir = tempdir().unwrap();
    write_lines(
        dir.path(),
        SCHEMA,
        &[
            r#"{"kind":"pause_start","at_ms":1000}"#.into(),
            r#"{"kind":"pause_end","at_ms":3000}"#.into(),
            r#"{"kind":"pause_start","at_ms":2500}"#.into(),
        ],
    );
    assert!(read_manifest(dir.path()).is_err());

    // 6. Unknown /2 or /3 schema (including very long string) is refused with the fixed base error without copying the schema string.
    for schema in [
        "shellx-cut/record-checkpoints/2",
        "shellx-cut/record-checkpoints/3",
        &"x".repeat(4096),
    ] {
        let dir = tempdir().unwrap();
        write_lines(dir.path(), schema, &[]);
        let err = read_manifest(dir.path()).unwrap_err();
        assert!(
            matches!(err, ManifestError::Corrupt(ref detail) if detail == "invalid or duplicate start"),
            "{err}"
        );
    }

    // 7. Unreasonable number of pause spans (> MAX_PAUSE_SPANS) is refused quickly.
    let dir = tempdir().unwrap();
    let mut many = Vec::with_capacity((MAX_PAUSE_SPANS + 1) * 2);
    for i in 0..=MAX_PAUSE_SPANS {
        let t = (i as u64) * 10;
        many.push(format!(r#"{{"kind":"pause_start","at_ms":{t}}}"#));
        many.push(format!(r#"{{"kind":"pause_end","at_ms":{}}}"#, t + 5));
    }
    write_lines(dir.path(), SCHEMA, &many);
    let started = Instant::now();
    assert!(read_manifest(dir.path()).is_err());
    assert!(started.elapsed().as_millis() < 200);
    // 8. PauseSpans::new / with_open reject out-of-bounds, overlapping, or too many spans.
    assert!(PauseSpan::new(200, 100).is_err());
    assert!(PauseSpan::new(0, MAX_TAKE_MS + 1).is_err());
    assert!(PauseSpans::new(vec![PauseSpan {
        start_ms: 0,
        end_ms: MAX_TAKE_MS + 1,
    }])
    .is_err());
    assert!(PauseSpans::new(vec![
        PauseSpan {
            start_ms: 100,
            end_ms: 200,
        },
        PauseSpan {
            start_ms: 150,
            end_ms: 300,
        },
    ])
    .is_err());
    assert!(PauseSpans::with_open(
        vec![PauseSpan {
            start_ms: 100,
            end_ms: 200,
        }],
        Some(199),
    )
    .is_err());
}

#[test]
fn compact_is_exact_at_all_edges_and_total_paused_ms_matches() {
    let empty = PauseSpans::empty();
    assert_eq!(empty.total_paused_ms(), 0);
    assert_eq!(empty.compact(0), 0);
    assert_eq!(empty.compact(15_000), 15_000);

    let spans = PauseSpans::with_open(
        vec![
            PauseSpan::new(1_000, 3_000).unwrap(),
            PauseSpan::new(5_000, 5_000).unwrap(),
            PauseSpan::new(5_000, 7_500).unwrap(),
        ],
        Some(10_000),
    )
    .unwrap();
    assert_eq!(spans.total_paused_ms(), 4_500);
    assert_eq!(spans.total_paused_ms_at(12_000), 6_500);

    // Before first pause
    assert_eq!(spans.compact(0), 0);
    assert_eq!(spans.compact(999), 999);
    // Exact edges of first pause [1_000, 3_000]
    assert_eq!(spans.compact(1_000), 1_000);
    assert_eq!(spans.compact(2_000), 1_000);
    assert_eq!(spans.compact(3_000), 1_000);
    assert_eq!(spans.compact(3_001), 1_001);
    assert_eq!(spans.compact(4_999), 2_999);
    // Zero-length pause at 5_000 touching [5_000, 7_500]
    assert_eq!(spans.compact(5_000), 3_000);
    assert_eq!(spans.compact(6_000), 3_000);
    assert_eq!(spans.compact(7_500), 3_000);
    assert_eq!(spans.compact(7_501), 3_001);
    // Trailing open pause at 10_000 clamps all later timestamps to compact(10_000) = 5_500
    assert_eq!(spans.compact(10_000), 5_500);
    assert_eq!(spans.compact(25_000), 5_500);

    let resolved = spans.resolved_at(12_000).unwrap();
    assert_eq!(resolved.open_start_ms(), None);
    assert_eq!(resolved.total_paused_ms(), 6_500);
    assert_eq!(resolved.compact(12_000), 5_500);
    assert_eq!(resolved.compact(13_000), 6_500);
}

#[test]
fn pause_end_rejects_missing_open_and_hard_link_manifest_is_untouched() {
    let dir = tempdir().unwrap();
    let mut owner = ManifestOwner::begin(dir.path(), CaptureStart::new("err", 15_000)).unwrap();
    assert!(owner.pause_end(100).is_err());
    drop(owner);

    let other = tempdir().unwrap();
    let linked_root = other.path().join("copy");
    fs::create_dir(&linked_root).unwrap();
    fs::hard_link(
        dir.path().join(MANIFEST_FILE),
        linked_root.join(MANIFEST_FILE),
    )
    .unwrap();
    assert!(ManifestOwner::open(&linked_root).is_err());
    // Ensure original manifest wasn't modified by failed attempt.
    let mut f = fs::OpenOptions::new()
        .read(true)
        .open(dir.path().join(MANIFEST_FILE))
        .unwrap();
    let _ = f.flush();
    assert_eq!(read_manifest(dir.path()).unwrap().start.schema, SCHEMA);
}

#[test]
fn failed_pause_append_restores_manifest_length_and_allows_recording_to_continue() {
    for fault in [
        AppendFault::WritePartialPayload,
        AppendFault::WriteNewline,
        AppendFault::SyncFile,
        AppendFault::SyncFileSecondHandle,
        AppendFault::SyncParent,
    ] {
        let dir = tempdir().unwrap();
        let mut owner =
            ManifestOwner::begin(dir.path(), CaptureStart::new("fault-recover", 15_000)).unwrap();
        publish_part(&mut owner, 0, 0, 1_000);
        let manifest_path = dir.path().join(MANIFEST_FILE);
        let bytes_before_start = fs::read(&manifest_path).unwrap();

        // Inject failure during pause_start: length is restored, memory stays unpaused, recording goes on.
        owner.set_next_append_fault(fault);
        assert!(owner.pause_start(1_000).is_err(), "fault {fault:?}");
        assert_eq!(fs::read(&manifest_path).unwrap(), bytes_before_start);
        assert!(!owner.manifest().is_paused());
        assert_eq!(read_manifest(dir.path()).unwrap().checkpoints.len(), 1);
        assert!(!read_manifest(dir.path()).unwrap().is_paused());

        // Retry pause_start cleanly and inject the same failure during pause_end.
        owner.pause_start(1_000).unwrap();
        let bytes_before_end = fs::read(&manifest_path).unwrap();
        owner.set_next_append_fault(fault);
        assert!(owner.pause_end(5_000).is_err(), "fault {fault:?}");
        assert_eq!(fs::read(&manifest_path).unwrap(), bytes_before_end);
        assert!(owner.manifest().is_paused());
        assert!(read_manifest(dir.path()).unwrap().is_paused());

        // Recording continues and completes cleanly.
        owner.pause_end(5_000).unwrap();
        publish_part(&mut owner, 1, 5_000, 7_000);
        owner
            .publish_receipt(RecoveryReceipt {
                state: RecoveryState::Complete,
                recovered_segments: 2,
                lost_tail_ms: Some(0),
                lost_tail_lower_bound_ms: 0,
                lost_tail_upper_bound_ms: Some(0),
                audio_first_packet_offset_ms: None,
                source: Some("source.mp4".into()),
                note: "ok".into(),
            })
            .unwrap();
        let final_manifest = read_manifest(dir.path()).unwrap();
        assert_eq!(final_manifest.checkpoints.len(), 2);
        assert_eq!(
            final_manifest.pauses.spans(),
            &[PauseSpan {
                start_ms: 1_000,
                end_ms: 5_000,
            }]
        );
    }
}

#[test]
fn unrecoverable_pause_write_failure_refuses_all_further_writes() {
    for fault in [
        AppendFault::FailWriteAndRestore,
        AppendFault::FailSyncAndRestore,
    ] {
        let dir = tempdir().unwrap();
        let mut owner =
            ManifestOwner::begin(dir.path(), CaptureStart::new("poison", 15_000)).unwrap();
        publish_part(&mut owner, 0, 0, 1_000);
        let manifest_path = dir.path().join(MANIFEST_FILE);

        owner.set_next_append_fault(fault);
        let err = owner.pause_start(1_000).unwrap_err().to_string();
        assert!(
            err.contains("further writes are refused"),
            "unexpected error for {fault:?}: {err}"
        );
        let damaged_bytes = fs::read(&manifest_path).unwrap();

        // Every subsequent write must be refused without adding anything after the damaged line.
        for err in [
            owner.pause_start(1_100).unwrap_err(),
            owner.pause_end(2_000).unwrap_err(),
            owner.begin_segment(1, 2_000).unwrap_err(),
            owner
                .publish_receipt(RecoveryReceipt {
                    state: RecoveryState::Complete,
                    recovered_segments: 1,
                    lost_tail_ms: Some(0),
                    lost_tail_lower_bound_ms: 0,
                    lost_tail_upper_bound_ms: Some(0),
                    audio_first_packet_offset_ms: None,
                    source: Some("source.mp4".into()),
                    note: "ok".into(),
                })
                .unwrap_err(),
        ] {
            assert!(
                err.to_string().contains("further writes are refused"),
                "expected write-refusal error, got: {err}"
            );
        }
        assert_eq!(fs::read(&manifest_path).unwrap(), damaged_bytes);

        // On restart, read_manifest observes the exact difference between an untorn
        // newline-less partial write (FailWriteAndRestore -> torn_tail = true) and a
        // newline-terminated entry whose sync & restore both failed (FailSyncAndRestore ->
        // committed on disk, torn_tail = false, even though in-memory owner stayed unpaused).
        assert!(!owner.manifest().is_paused());
        let on_disk = read_manifest(dir.path()).unwrap();
        match fault {
            AppendFault::FailWriteAndRestore => {
                assert!(on_disk.has_torn_tail());
                assert!(!on_disk.is_paused());
            }
            AppendFault::FailSyncAndRestore => {
                assert!(!on_disk.has_torn_tail());
                assert!(on_disk.is_paused());
                assert_eq!(on_disk.open_pause_start_ms(), Some(1_000));
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn begin_removes_newly_created_manifest_on_first_line_failure_and_never_touches_existing() {
    for fault in [
        AppendFault::WritePartialPayload,
        AppendFault::SyncFile,
        AppendFault::FailWriteAndRestore,
    ] {
        let dir = tempdir().unwrap();
        let start = CaptureStart::new("retry-begin", 15_000);
        assert!(ManifestOwner::begin_with_fault(dir.path(), start.clone(), Some(fault)).is_err());
        assert!(
            !dir.path().join(MANIFEST_FILE).exists(),
            "failed begin({fault:?}) must clean up the empty file it created"
        );
        // Retry in the same folder succeeds cleanly.
        let owner = ManifestOwner::begin(dir.path(), start.clone()).unwrap();
        let bytes = fs::read(dir.path().join(MANIFEST_FILE)).unwrap();
        drop(owner);

        // Calling begin() when a manifest already existed refuses without removing it.
        assert!(ManifestOwner::begin(dir.path(), start).is_err());
        assert_eq!(fs::read(dir.path().join(MANIFEST_FILE)).unwrap(), bytes);
    }
}

#[test]
fn restore_via_second_handle_refuses_renamed_and_replaced_manifest_without_mutating() {
    for fault in [AppendFault::SyncFileSecondHandle, AppendFault::SyncFile] {
        let dir = tempdir().unwrap();
        let mut owner =
            ManifestOwner::begin(dir.path(), CaptureStart::new("swap-restore", 15_000)).unwrap();
        publish_part(&mut owner, 0, 0, 1_000);
        drop(owner);

        // Reopen with ManifestOwner::open (append-only handle, matching Windows FILE_APPEND_DATA).
        let mut owner = ManifestOwner::open(dir.path()).unwrap();
        let manifest_path = dir.path().join(MANIFEST_FILE);
        let renamed_path = dir.path().join("capture.manifest.jsonl.renamed");
        fs::rename(&manifest_path, &renamed_path).unwrap();
        let replacement_bytes = b"{\"replacement\":\"must-not-be-truncated\"}\n";
        fs::write(&manifest_path, replacement_bytes).unwrap();

        owner.set_next_append_fault(fault);
        let err = owner.pause_start(1_000).unwrap_err().to_string();
        // On Unix, SyncFile uses file.set_len directly on the open handle; SyncFileSecondHandle
        // exercises the second-handle path (which Windows also hits naturally on SyncFile).
        if matches!(fault, AppendFault::SyncFileSecondHandle) || cfg!(windows) {
            assert!(err.contains("further writes are refused"), "{err}");
            assert!(err.contains("renamed or replaced"), "{err}");
            assert_eq!(
                fs::read(&manifest_path).unwrap(),
                replacement_bytes,
                "replacement manifest must never be truncated or modified"
            );
            assert!(owner
                .pause_start(1_100)
                .unwrap_err()
                .to_string()
                .contains("further writes are refused"));
            assert!(owner
                .pause_end(2_000)
                .unwrap_err()
                .to_string()
                .contains("further writes are refused"));
            assert!(owner
                .begin_segment(1, 2_000)
                .unwrap_err()
                .to_string()
                .contains("further writes are refused"));
        } else {
            assert_eq!(fs::read(&manifest_path).unwrap(), replacement_bytes);
        }
    }
}

#[test]
fn pause_drops_empty_first_or_later_part_and_pause_straight_after_resume() {
    // 1. Empty first part (staging never written yet): dropped, then sequence 0 is reused after Resume.
    let dir = tempdir().unwrap();
    let mut owner = ManifestOwner::begin(dir.path(), CaptureStart::new("empty-0", 15_000)).unwrap();
    let staging0 = owner.begin_segment(0, 0).unwrap();
    let staging0_dir = staging0.parent().unwrap().to_path_buf();
    owner
        .pause_start_dropping_empty(
            500,
            0,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &staging0,
            },
        )
        .unwrap();
    assert!(!staging0_dir.exists(), "empty staging dir cleaned up");
    assert!(!owner.manifest().has_open_segment());
    assert_eq!(owner.manifest().open_pause_start_ms(), Some(500));

    owner.pause_end(5_000).unwrap();
    publish_part(&mut owner, 0, 5_000, 7_000);

    // 2. Empty later part (0-byte staging file created by encoder before first frame): dropped, seq 1 reused.
    let staging1 = owner.begin_segment(1, 7_000).unwrap();
    let staging1_dir = staging1.parent().unwrap().to_path_buf();
    fs::write(&staging1, b"").unwrap();
    owner
        .pause_start_dropping_empty(
            7_200,
            1,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &staging1,
            },
        )
        .unwrap();
    assert!(!staging1.exists() && !staging1_dir.exists());

    // 3. Pause straight after Resume before any picture arrives, with encoder writing to a separate
    // private stage (macOS / Windows k>0 pattern): header-only file unlinked after close & count 0.
    owner.pause_end(12_000).unwrap();
    let staging1_retry = owner.begin_segment(1, 12_000).unwrap();
    let staging1_retry_dir = staging1_retry.parent().unwrap().to_path_buf();
    let separate_stage = dir.path().join("writer-stage-1.mp4");
    // Before unlinking a leftover header-only file, drop MUST refuse.
    fs::write(&separate_stage, b"ftypmp42-header-only").unwrap();
    assert!(owner
        .pause_start_dropping_empty(
            12_000,
            1,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &separate_stage,
            },
        )
        .is_err());
    // Recorder closed writer, verified 0 frames, and unlinked its own header-only file -> drop succeeds.
    fs::remove_file(&separate_stage).unwrap();
    owner
        .pause_start_dropping_empty(
            12_000,
            1,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &separate_stage,
            },
        )
        .unwrap();
    assert!(!staging1_retry_dir.exists());

    owner.pause_end(15_000).unwrap();
    publish_part(&mut owner, 1, 15_000, 18_000);

    let manifest = read_manifest(dir.path()).unwrap();
    assert_eq!(manifest.checkpoints.len(), 2);
    assert_eq!(manifest.checkpoints[0].sequence, 0);
    assert_eq!(manifest.checkpoints[1].sequence, 1);
    assert_eq!(
        manifest.pauses.spans(),
        &[
            PauseSpan {
                start_ms: 500,
                end_ms: 5_000,
            },
            PauseSpan {
                start_ms: 7_200,
                end_ms: 12_000,
            },
            PauseSpan {
                start_ms: 12_000,
                end_ms: 15_000,
            },
        ]
    );
}

#[test]
fn pause_refuses_wrong_or_non_empty_open_part_in_writer_and_reader() {
    // 1. No open part -> pause_start_dropping_empty refused.
    let dir = tempdir().unwrap();
    let mut owner = ManifestOwner::begin(dir.path(), CaptureStart::new("refuse", 15_000)).unwrap();
    let absent_stage = dir.path().join("absent.mp4");
    assert!(owner
        .pause_start_dropping_empty(
            100,
            0,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &absent_stage,
            },
        )
        .is_err());

    // 2. Wrong sequence, timestamp preceding open.start_ms, open writer, or accepted_frames > 0 -> refused.
    let staging0 = owner.begin_segment(0, 1_000).unwrap();
    assert!(owner
        .pause_start_dropping_empty(
            1_200,
            1,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &staging0,
            },
        )
        .is_err());
    assert!(owner
        .pause_start_dropping_empty(
            999,
            0,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &staging0,
            },
        )
        .is_err());
    let open_err = owner
        .pause_start_dropping_empty(
            1_200,
            0,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: false,
                encoder_path: &staging0,
            },
        )
        .unwrap_err()
        .to_string();
    assert!(open_err.contains("still open"), "{open_err}");
    let count_err = owner
        .pause_start_dropping_empty(
            1_200,
            0,
            EmptyOpenPart {
                accepted_frames: 3,
                writer_closed: true,
                encoder_path: &staging0,
            },
        )
        .unwrap_err()
        .to_string();
    assert!(count_err.contains("accepted 3 frames"), "{count_err}");
    assert!(owner.manifest().has_open_segment());

    // 3a. Non-empty separate encoder stage while ManifestOwner.staging is absent -> MUST NEVER drop!
    let separate_stage = dir.path().join("writer-stage.mp4");
    fs::write(&separate_stage, b"captured-in-separate-stage").unwrap();
    let sep_err = owner
        .pause_start_dropping_empty(
            1_400,
            0,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &separate_stage,
            },
        )
        .unwrap_err()
        .to_string();
    assert!(sep_err.contains("non-empty"), "{sep_err}");
    assert!(separate_stage.is_file());
    assert!(owner.manifest().has_open_segment());

    // 3b. Non-empty ManifestOwner.staging file -> MUST NEVER be dropped, and stays publishable.
    fs::write(&staging0, b"captured-picture-bytes").unwrap();
    let err = owner
        .pause_start_dropping_empty(
            1_500,
            0,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &staging0,
            },
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("non-empty"), "{err}");
    assert!(staging0.is_file());
    assert!(owner.manifest().has_open_segment());

    // Hard-linked 0-byte encoder_path -> refused on all OSes.
    let link_dir = tempdir().unwrap();
    let mut link_owner =
        ManifestOwner::begin(link_dir.path(), CaptureStart::new("hardlink", 15_000)).unwrap();
    let _link_staging = link_owner.begin_segment(0, 0).unwrap();
    let real_empty = link_dir.path().join("real-empty.mp4");
    let hard_empty = link_dir.path().join("hard-empty.mp4");
    fs::write(&real_empty, b"").unwrap();
    fs::hard_link(&real_empty, &hard_empty).unwrap();
    assert!(link_owner
        .pause_start_dropping_empty(
            100,
            0,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &hard_empty,
            },
        )
        .is_err());

    // Symlink staging path -> refused.
    #[cfg(unix)]
    {
        let other = tempdir().unwrap();
        let target = other.path().join("target.mp4");
        fs::write(&target, b"").unwrap();
        let mut sym_owner =
            ManifestOwner::begin(other.path(), CaptureStart::new("sym", 15_000)).unwrap();
        let sym_staging = sym_owner.begin_segment(0, 0).unwrap();
        std::os::unix::fs::symlink(&target, &sym_staging).unwrap();
        assert!(sym_owner
            .pause_start_dropping_empty(
                100,
                0,
                EmptyOpenPart {
                    accepted_frames: 0,
                    writer_closed: true,
                    encoder_path: &sym_staging,
                },
            )
            .is_err());
    }

    // 4. Reader refusals for dropped_open_sequence:
    // - dropped_open_sequence when nothing is open
    // - dropped_open_sequence naming wrong sequence
    // - pause_start preceding open.start_ms
    // - checkpoint published using dropped open without re-opening
    let write_raw = |root: &std::path::Path, lines: &[&str]| {
        let start = serde_json::to_string(&crate::journal::Entry::Start(CaptureStart::new(
            "hostile-drop",
            15_000,
        )))
        .unwrap();
        let mut all = vec![start];
        all.extend(lines.iter().map(|s| s.to_string()));
        fs::write(root.join(MANIFEST_FILE), format!("{}\n", all.join("\n"))).unwrap();
    };
    let d1 = tempdir().unwrap();
    write_raw(
        d1.path(),
        &[r#"{"kind":"pause_start","at_ms":100,"dropped_open_sequence":0}"#],
    );
    assert!(read_manifest(d1.path()).is_err());

    let d2 = tempdir().unwrap();
    write_raw(
        d2.path(),
        &[
            r#"{"kind":"open","sequence":0,"staging":".checkpoint-000000.open.mp4","start_ms":500}"#,
            r#"{"kind":"pause_start","at_ms":600,"dropped_open_sequence":1}"#,
        ],
    );
    assert!(read_manifest(d2.path()).is_err());

    let d3 = tempdir().unwrap();
    write_raw(
        d3.path(),
        &[
            r#"{"kind":"open","sequence":0,"staging":".checkpoint-000000.open.mp4","start_ms":500}"#,
            r#"{"kind":"pause_start","at_ms":400,"dropped_open_sequence":0}"#,
        ],
    );
    assert!(read_manifest(d3.path()).is_err());

    let d4 = tempdir().unwrap();
    write_raw(
        d4.path(),
        &[
            r#"{"kind":"open","sequence":0,"staging":".checkpoint-000000.open.mp4","start_ms":500}"#,
            r#"{"kind":"pause_start","at_ms":600,"dropped_open_sequence":0}"#,
            r#"{"kind":"pause_end","at_ms":900}"#,
            r#"{"kind":"checkpoint","sequence":0,"file":"checkpoints/segment-000000.mp4","bytes":1,"sha256":"abc","start_ms":900,"end_ms":1200,"event_offset_ms":900}"#,
        ],
    );
    assert!(read_manifest(d4.path()).is_err());
}

#[test]
fn resume_reservation_and_pause_end_have_one_durable_commit() {
    let cut = crate::SettingsCut {
        generation: 1,
        recorded_ms: u64::MAX,
        screen_source: Some(crate::RecordedScreenChoice::Window),
        screen_end: None,
        camera_presentation: None,
        camera_layout: None,
        camera_ended: false,
        microphone_enabled: Some(false),
        system_audio_enabled: None,
    };
    for fault in [
        AppendFault::WritePartialPayload,
        AppendFault::WriteNewline,
        AppendFault::SyncFile,
        AppendFault::SyncFileSecondHandle,
        AppendFault::SyncParent,
    ] {
        let dir = tempdir().unwrap();
        let mut owner =
            ManifestOwner::begin(dir.path(), CaptureStart::new("resume-atomic", 15_000)).unwrap();
        publish_part(&mut owner, 0, 0, 1_000);
        owner.pause_start(1_000).unwrap();
        let journal = dir.path().join(MANIFEST_FILE);
        let paused_bytes = fs::read(&journal).unwrap();
        owner.set_next_append_fault(fault);
        assert!(
            owner
                .resume_segment_with_settings(1, 5_000, false, Some(cut.clone()))
                .is_err(),
            "{fault:?}"
        );
        assert_eq!(fs::read(&journal).unwrap(), paused_bytes);
        for manifest in [owner.manifest().clone(), read_manifest(dir.path()).unwrap()] {
            assert_eq!(manifest.pause_spans().open_start_ms(), Some(1_000));
            assert!(!manifest.has_open_segment());
            assert!(manifest.settings_cuts().is_empty());
        }
        let staging = owner
            .resume_segment_with_settings(1, 5_000, false, Some(cut.clone()))
            .unwrap();
        assert!(!staging.exists(), "reserve an absent native writer output");
        let resumed = read_manifest(dir.path()).unwrap();
        assert_eq!(resumed.pause_spans().last_end_ms(), Some(5_000));
        assert_eq!(resumed.openings[0].start_ms, 5_000);
        assert_eq!(resumed.settings_cuts()[0].recorded_ms, 1_000);
        assert_eq!(resumed.settings_cuts()[0].screen_source, cut.screen_source);
        let bytes = fs::read(journal).unwrap();
        assert!(bytes.starts_with(&paused_bytes));
        assert_eq!(
            bytes[paused_bytes.len()..].split(|b| *b == b'\n').count(),
            2
        );
    }
}

#[test]
fn recovered_settings_cuts_use_the_sealed_pause_clock_and_one_capture() {
    use crate::{RecordedScreenChoice, SettingsCut};

    let dir = tempdir().unwrap();
    let mut owner = ManifestOwner::begin(dir.path(), CaptureStart::new("cap-cut", 15_000)).unwrap();
    publish_part(&mut owner, 0, 0, 1_000);
    for (generation, from, until, source, camera_ended) in [
        (2, 1_000, 3_000, RecordedScreenChoice::Window, false),
        (4, 4_000, 8_000, RecordedScreenChoice::Region, true),
    ] {
        owner.pause_start(from).unwrap();
        owner
            .pause_end_with_settings(
                until,
                Some(SettingsCut {
                    generation,
                    recorded_ms: u64::MAX,
                    screen_source: Some(source),
                    screen_end: None,
                    camera_presentation: None,
                    camera_layout: None,
                    camera_ended,
                    microphone_enabled: Some(false),
                    system_audio_enabled: None,
                }),
            )
            .unwrap();
        publish_part(&mut owner, generation / 2, until, until + 1_000);
    }
    drop(owner); // Interrupted before normal Stop or a recovery receipt.

    let reopened = read_manifest(dir.path()).unwrap();
    assert_eq!(reopened.checkpoints.len(), 3);
    assert_eq!(
        reopened
            .settings_cuts()
            .iter()
            .map(|cut| cut.recorded_ms)
            .collect::<Vec<_>>(),
        [1_000, 2_000]
    );
    assert!(reopened.settings_cuts()[1].camera_ended);
    assert_eq!(reopened.pause_spans().compact(9_000), 3_000);
}

#[test]
fn camera_only_reservation_shares_the_durable_pause_end() {
    let dir = tempdir().unwrap();
    let mut owner =
        ManifestOwner::begin(dir.path(), CaptureStart::new("camera-only", 15_000)).unwrap();
    publish_part(&mut owner, 0, 0, 1_000);
    owner.pause_start(1_000).unwrap();
    let cut = crate::SettingsCut {
        generation: 2,
        recorded_ms: 0,
        screen_source: None,
        screen_end: Some(crate::ScreenEndCause::ChoseCameraOnly),
        camera_presentation: Some(crate::RecordedCameraPresentation::Separate),
        camera_layout: None,
        camera_ended: false,
        microphone_enabled: None,
        system_audio_enabled: None,
    };
    let journal = dir.path().join(MANIFEST_FILE);
    let paused = fs::read(&journal).unwrap();
    assert!(owner
        .resume_camera_segment(3_000, 3, Some(cut.clone()))
        .is_err());
    owner.set_next_append_fault(AppendFault::SyncFile);
    assert!(owner
        .resume_camera_segment(3_000, 2, Some(cut.clone()))
        .is_err());
    assert_eq!(fs::read(&journal).unwrap(), paused);
    assert_eq!(owner.manifest().pause_spans().open_start_ms(), Some(1_000));

    owner.resume_camera_segment(3_000, 2, Some(cut)).unwrap();
    let bytes = fs::read(&journal).unwrap();
    let line = bytes.strip_prefix(paused.as_slice()).unwrap();
    let edge: serde_json::Value = serde_json::from_slice(line).unwrap();
    assert_eq!(edge["kind"], "pause_end");
    assert_eq!(edge["resumed_camera_generation"], 2);
    assert!(edge.get("resumed_sequence").is_none());
    let recovered = read_manifest(dir.path()).unwrap();
    assert!(!recovered.has_open_segment());
    assert_eq!(recovered.settings_cuts()[0].recorded_ms, 1_000);
    assert_eq!(recovered.pause_spans().last_end_ms(), Some(3_000));
}
