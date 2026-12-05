//! Real-ffmpeg recovery tests for captures interrupted during a run, while
//! paused, or in a later run after resuming.

use std::fs;
use std::io::Write;
use std::process::Command;

use record_core::FrameRate;
use tempfile::tempdir;

use crate::status::{recovery_status, CaptureRecoveryState};
use crate::{
    read_manifest, recover_interrupted, verify_media, CaptureStart, CheckpointFacts, EmptyOpenPart,
    ManifestOwner, OwnerState, RecoveryState, MANIFEST_FILE,
};

fn publish_sparse(
    owner: &mut ManifestOwner,
    sequence: u64,
    color: &str,
    start_ms: u64,
    end_ms: u64,
) {
    let staging = owner.begin_segment(sequence, start_ms).unwrap();
    let times_ms = [0u64, 500, 1_500];
    let expr: Vec<String> = times_ms
        .iter()
        .enumerate()
        .map(|(index, time)| format!("eq(N\\,{index})*{:.3}", *time as f64 / 1000.0))
        .collect();
    assert!(Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            &format!("color=c={color}:s=64x36:r=60"),
        ])
        .args(["-frames:v", "3"])
        .args(["-vf", &format!("setpts=({})/TB", expr.join("+"))])
        .args([
            "-fps_mode",
            "vfr",
            "-video_track_timescale",
            "600",
            "-c:v",
            "libx264",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&staging)
        .status()
        .unwrap()
        .success());
    let media = verify_media("ffmpeg", "ffprobe", &staging).unwrap();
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
            media,
        )
        .unwrap();
}

#[test]
fn real_ffmpeg_recovery_when_died_in_run_with_prior_pause() {
    let dir = tempdir().unwrap();
    let mut start = CaptureStart::new("died-in-run", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner = ManifestOwner::begin(dir.path(), start).unwrap();
    publish_sparse(&mut owner, 0, "red", 0, 2_000);
    owner.pause_start(2_000).unwrap();
    owner.pause_end(12_000).unwrap();
    publish_sparse(&mut owner, 1, "lime", 12_000, 14_000);
    // Open segment 2 and die mid-run.
    let _open = owner.begin_segment(2, 14_000).unwrap();
    drop(owner);

    let result = recover_interrupted(dir.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(result.receipt.state, RecoveryState::Recovered);
    assert_eq!(result.receipt.recovered_segments, 2);
    assert_eq!(result.receipt.source.as_deref(), Some("recovered.mp4"));

    let media = verify_media("ffmpeg", "ffprobe", &dir.path().join("recovered.mp4")).unwrap();
    assert_eq!(media.decoded_video_frames, 120);
    assert!(media.duration_ms.abs_diff(4_000) <= 34);
    assert_eq!(
        recovery_status(dir.path()).state,
        CaptureRecoveryState::Recovered
    );
}

#[test]
fn real_ffmpeg_recovery_when_died_while_paused_with_and_without_torn_tail() {
    // 1. Cleanly flushed PauseStart as last event (app died while paused).
    let dir = tempdir().unwrap();
    let mut start = CaptureStart::new("died-paused", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner = ManifestOwner::begin(dir.path(), start).unwrap();
    publish_sparse(&mut owner, 0, "red", 0, 2_000);
    owner.pause_start(2_000).unwrap();
    owner.pause_end(12_000).unwrap();
    publish_sparse(&mut owner, 1, "lime", 12_000, 14_000);
    owner.pause_start(14_000).unwrap();
    drop(owner);

    assert_eq!(
        recovery_status(dir.path()).state,
        CaptureRecoveryState::OwnerAmbiguous
    );
    let result = recover_interrupted(dir.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(result.receipt.state, RecoveryState::Recovered);
    assert_eq!(result.receipt.recovered_segments, 2);
    let media = verify_media("ffmpeg", "ffprobe", &dir.path().join("recovered.mp4")).unwrap();
    assert_eq!(media.decoded_video_frames, 120);
    assert!(media.duration_ms.abs_diff(4_000) <= 34);

    // 2. Torn PauseEnd while dying while paused: torn tail quarantined, pause still cut out.
    let dir_torn = tempdir().unwrap();
    let mut start2 = CaptureStart::new("died-paused-torn", 15_000);
    start2.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner2 = ManifestOwner::begin(dir_torn.path(), start2).unwrap();
    publish_sparse(&mut owner2, 0, "red", 0, 2_000);
    owner2.pause_start(2_000).unwrap();
    drop(owner2);

    fs::OpenOptions::new()
        .append(true)
        .open(dir_torn.path().join(MANIFEST_FILE))
        .unwrap()
        .write_all(br#"{"kind":"pause_end""#)
        .unwrap();

    assert_eq!(
        recovery_status(dir_torn.path()).state,
        CaptureRecoveryState::TornJournal
    );
    let result2 = recover_interrupted(dir_torn.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(result2.receipt.state, RecoveryState::Recovered);
    assert_eq!(result2.receipt.recovered_segments, 1);
    assert!(result2.quarantined.is_some());
    let media2 = verify_media("ffmpeg", "ffprobe", &dir_torn.path().join("recovered.mp4")).unwrap();
    assert_eq!(media2.decoded_video_frames, 60);
    assert!(media2.duration_ms.abs_diff(2_000) <= 34);
    assert!(!read_manifest(dir_torn.path()).unwrap().has_torn_tail());
}

#[test]
fn real_ffmpeg_recovery_in_second_run_cuts_pauses_and_measures_recorded_lost_tail() {
    let dir = tempdir().unwrap();
    let mut start = CaptureStart::new("second-run", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner = ManifestOwner::begin(dir.path(), start).unwrap();
    publish_sparse(&mut owner, 0, "red", 0, 2_000);
    owner.pause_start(2_000).unwrap();
    drop(owner);

    // Re-open in a second run, resume, publish segment 1, pause, resume, publish segment 2.
    let mut owner2 = ManifestOwner::open(dir.path()).unwrap();
    owner2.pause_end(12_000).unwrap();
    publish_sparse(&mut owner2, 1, "lime", 12_000, 14_000);
    owner2.pause_start(14_000).unwrap();
    owner2.pause_end(24_000).unwrap();
    publish_sparse(&mut owner2, 2, "blue", 24_000, 26_000);
    drop(owner2);

    // Replace segment 2 with a different valid MP4 (hash mismatch -> Corrupt -> Quarantined)
    // so recovery keeps [0, 1] with Pause 1 cut out.
    fs::copy(
        dir.path().join("checkpoints/segment-000000.mp4"),
        dir.path().join("checkpoints/segment-000002.mp4"),
    )
    .unwrap();

    let result = recover_interrupted(dir.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(result.receipt.state, RecoveryState::Quarantined);
    assert_eq!(result.receipt.recovered_segments, 2);
    // Lost tail excludes the 10s pause between segment 1 and segment 2: only segment 2 (2000 ms).
    assert_eq!(result.receipt.lost_tail_ms, Some(2_000));
    assert_eq!(result.receipt.lost_tail_lower_bound_ms, 2_000);
    assert_eq!(result.receipt.lost_tail_upper_bound_ms, Some(2_000));

    let media = verify_media("ffmpeg", "ffprobe", &dir.path().join("recovered.mp4")).unwrap();
    assert_eq!(media.decoded_video_frames, 120);
    assert!(media.duration_ms.abs_diff(4_000) <= 34);
}

#[test]
fn real_ffmpeg_crash_right_after_dropping_empty_open_part_recovers_and_resumes_cleanly() {
    // 1. Crash right after PauseStart(dropped_open_sequence: 0) before staging dir cleanup:
    let dir0 = tempdir().unwrap();
    let mut start0 = CaptureStart::new("crash-empty-0", 15_000);
    start0.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner0 = ManifestOwner::begin(dir0.path(), start0).unwrap();
    let staging0 = owner0.begin_segment(0, 0).unwrap();
    owner0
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
    // Recreate the orphan staging dir/0-byte leaf to model a crash between entry sync and cleanup.
    let orphan_dir0 = staging0.parent().unwrap().to_path_buf();
    fs::create_dir_all(&orphan_dir0).unwrap();
    fs::write(&staging0, b"").unwrap();
    drop(owner0);

    let res0 = recover_interrupted(dir0.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(res0.receipt.state, RecoveryState::Interrupted);
    assert_eq!(res0.receipt.recovered_segments, 0);
    assert_eq!(res0.receipt.lost_tail_ms, None);

    // 2. Crash right after PauseStart(dropped_open_sequence: 1) before staging dir cleanup:
    let dir1 = tempdir().unwrap();
    let mut start1 = CaptureStart::new("crash-empty-1", 15_000);
    start1.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner1 = ManifestOwner::begin(dir1.path(), start1).unwrap();
    publish_sparse(&mut owner1, 0, "red", 0, 2_000);
    let staging1 = owner1.begin_segment(1, 2_000).unwrap();
    owner1
        .pause_start_dropping_empty(
            2_500,
            1,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &staging1,
            },
        )
        .unwrap();
    let orphan_dir1 = staging1.parent().unwrap().to_path_buf();
    fs::create_dir_all(&orphan_dir1).unwrap();
    fs::write(&staging1, b"").unwrap();
    drop(owner1);

    let res1 = recover_interrupted(dir1.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(res1.receipt.state, RecoveryState::Recovered);
    assert_eq!(res1.receipt.recovered_segments, 1);
    assert_eq!(res1.receipt.lost_tail_ms, None);
    let media1 = verify_media("ffmpeg", "ffprobe", &dir1.path().join("recovered.mp4")).unwrap();
    assert_eq!(media1.decoded_video_frames, 60);
    assert!(media1.duration_ms.abs_diff(2_000) <= 34);

    // 3. Re-opening in a second run with an orphaned staging dir still reuses sequence 1 cleanly.
    let dir2 = tempdir().unwrap();
    let mut start2 = CaptureStart::new("resume-empty-1", 15_000);
    start2.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner2 = ManifestOwner::begin(dir2.path(), start2).unwrap();
    publish_sparse(&mut owner2, 0, "red", 0, 2_000);
    let orphan_stage = owner2.begin_segment(1, 2_000).unwrap();
    owner2
        .pause_start_dropping_empty(
            2_200,
            1,
            EmptyOpenPart {
                accepted_frames: 0,
                writer_closed: true,
                encoder_path: &orphan_stage,
            },
        )
        .unwrap();
    fs::create_dir_all(orphan_stage.parent().unwrap()).unwrap();
    fs::write(&orphan_stage, b"").unwrap();
    drop(owner2);

    let mut resumed = ManifestOwner::open(dir2.path()).unwrap();
    resumed.pause_end(12_200).unwrap();
    publish_sparse(&mut resumed, 1, "lime", 12_200, 14_200);
    let manifest2 = read_manifest(dir2.path()).unwrap();
    assert_eq!(manifest2.checkpoints.len(), 2);
    let stitched = crate::stitch_complete_with_media(
        dir2.path(),
        &manifest2.checkpoints,
        "ffmpeg",
        "ffprobe",
        "source.mp4",
    )
    .unwrap();
    assert!(stitched.notes.is_empty(), "{:?}", stitched.notes);
    assert_eq!(stitched.media.decoded_video_frames, 126);
    assert!(stitched.media.duration_ms.abs_diff(4_200) <= 34);
}

#[test]
fn real_ffmpeg_recover_interrupted_handles_fail_sync_and_restore_for_every_entry_kind() {
    use crate::manifest::AppendFault;

    // 1. FailSyncAndRestore on PauseStart -> committed unclosed pause on disk -> recovers prior parts cleanly.
    let dir_ps = tempdir().unwrap();
    let mut start = CaptureStart::new("sync-fail-pause-start", 15_000);
    start.output_cadence = Some(FrameRate::new(30, 1).unwrap());
    let mut owner_ps = ManifestOwner::begin(dir_ps.path(), start.clone()).unwrap();
    publish_sparse(&mut owner_ps, 0, "red", 0, 2_000);
    owner_ps.set_next_append_fault(AppendFault::FailSyncAndRestore);
    assert!(owner_ps.pause_start(2_000).is_err());
    assert!(!owner_ps.manifest().is_paused());
    drop(owner_ps);

    let on_disk_ps = read_manifest(dir_ps.path()).unwrap();
    assert!(!on_disk_ps.has_torn_tail());
    assert!(on_disk_ps.is_paused());
    let res_ps = recover_interrupted(dir_ps.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(res_ps.receipt.state, RecoveryState::Recovered);
    assert_eq!(res_ps.receipt.recovered_segments, 1);
    assert_eq!(res_ps.receipt.lost_tail_ms, None);

    // 2. FailSyncAndRestore on PauseEnd -> committed closed pause on disk -> recovers prior parts cleanly.
    let dir_pe = tempdir().unwrap();
    let mut owner_pe = ManifestOwner::begin(dir_pe.path(), start.clone()).unwrap();
    publish_sparse(&mut owner_pe, 0, "red", 0, 2_000);
    owner_pe.pause_start(2_000).unwrap();
    owner_pe.set_next_append_fault(AppendFault::FailSyncAndRestore);
    assert!(owner_pe.pause_end(12_000).is_err());
    assert!(owner_pe.manifest().is_paused());
    drop(owner_pe);

    let on_disk_pe = read_manifest(dir_pe.path()).unwrap();
    assert!(!on_disk_pe.has_torn_tail());
    assert!(!on_disk_pe.is_paused());
    assert_eq!(on_disk_pe.pause_spans().spans().len(), 1);
    let res_pe = recover_interrupted(dir_pe.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(res_pe.receipt.state, RecoveryState::Recovered);
    assert_eq!(res_pe.receipt.recovered_segments, 1);
    assert_eq!(res_pe.receipt.lost_tail_ms, None);

    // 3. FailSyncAndRestore on Open -> committed Open on disk -> recovery ignores unclosed staging & reports unknown tail.
    let dir_open = tempdir().unwrap();
    let mut owner_open = ManifestOwner::begin(dir_open.path(), start.clone()).unwrap();
    publish_sparse(&mut owner_open, 0, "red", 0, 2_000);
    owner_open.pause_start(2_000).unwrap();
    owner_open.pause_end(12_000).unwrap();
    owner_open.set_next_append_fault(AppendFault::FailSyncAndRestore);
    assert!(owner_open.begin_segment(1, 12_000).is_err());
    assert!(!owner_open.manifest().has_open_segment());
    drop(owner_open);

    let on_disk_open = read_manifest(dir_open.path()).unwrap();
    assert!(!on_disk_open.has_torn_tail());
    assert!(on_disk_open.has_open_segment());
    let res_open = recover_interrupted(dir_open.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(res_open.receipt.state, RecoveryState::Recovered);
    assert_eq!(res_open.receipt.recovered_segments, 1);
    assert_eq!(res_open.receipt.lost_tail_ms, None);

    // 4. FailSyncAndRestore on Checkpoint -> segment file was already moved before append -> recovery keeps all segments.
    let dir_cp = tempdir().unwrap();
    let mut owner_cp = ManifestOwner::begin(dir_cp.path(), start).unwrap();
    publish_sparse(&mut owner_cp, 0, "red", 0, 2_000);
    owner_cp.pause_start(2_000).unwrap();
    owner_cp.pause_end(12_000).unwrap();
    let st1 = owner_cp.begin_segment(1, 12_000).unwrap();
    assert!(Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=lime:s=64x36:r=30",
            "-frames:v",
            "60",
            "-c:v",
            "libx264",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&st1)
        .status()
        .unwrap()
        .success());
    let media1 = verify_media("ffmpeg", "ffprobe", &st1).unwrap();
    owner_cp.set_next_append_fault(AppendFault::FailSyncAndRestore);
    assert!(owner_cp
        .publish(
            1,
            &st1,
            CheckpointFacts {
                start_ms: 12_000,
                end_ms: 14_000,
                event_offset_ms: 12_000,
                audio_offset_ms: None,
            },
            media1,
        )
        .is_err());
    assert_eq!(owner_cp.manifest().checkpoints.len(), 1);
    drop(owner_cp);

    let on_disk_cp = read_manifest(dir_cp.path()).unwrap();
    assert!(!on_disk_cp.has_torn_tail());
    assert_eq!(on_disk_cp.checkpoints.len(), 2);
    let res_cp = recover_interrupted(dir_cp.path(), "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(res_cp.receipt.state, RecoveryState::Recovered);
    assert_eq!(res_cp.receipt.recovered_segments, 2);
    let media_cp = verify_media("ffmpeg", "ffprobe", &dir_cp.path().join("recovered.mp4")).unwrap();
    assert_eq!(media_cp.decoded_video_frames, 120);
    assert!(media_cp.duration_ms.abs_diff(4_000) <= 34);
}
