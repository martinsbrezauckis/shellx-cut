use std::path::Path;
use std::process::Command;

use crate::integrity::{verified_recovery_prefix, PrefixIssue};
use crate::{
    probe_media_without_decode, read_manifest, recover_interrupted, verify_media, CaptureStart,
    CheckpointFacts, ManifestOwner, OwnerState, RecoveryState,
};

const MAC: &str =
    "{ sec = 1797447446, usec = 156938 } Wed Dec 16 20:57:26 2026:Wed Dec 16 21:14:08 2026";

#[test]
fn only_a_mac_capture_owner_matches() {
    assert!(super::macos_owner(MAC));
    for other in [
        "unavailable",
        "10017",
        "linux-boot:10017",
        "macos",
        &MAC[..60],
    ] {
        assert!(!super::macos_owner(other));
    }
    #[cfg(target_os = "macos")]
    assert!(super::macos_owner(
        &CaptureStart::new("probe", 15_000).owner_identity
    ));
}

// A copy edit at 10 fps leaves one discard-marked preroll packet per 100 ms.
// Publish using the old packet probe as the affected writer did.
fn old_take(root: &Path, seek: &str) {
    let source = root.join("source.mp4");
    assert!(Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=64x36:r=10:d=1"
        ])
        .args(["-c:v", "libx264", "-threads", "1", "-g", "10", "-bf", "0"])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    let mut start = CaptureStart::new("legacy", 15_000);
    start.owner_identity = MAC.into();
    start.output_cadence = Some(record_core::FrameRate::new(10, 1).unwrap());
    let mut owner = ManifestOwner::begin(root, start).unwrap();
    let staging = owner.begin_segment(0, 0).unwrap();
    assert!(Command::new("ffmpeg")
        .args(["-v", "error", "-ss", seek, "-i"])
        .arg(&source)
        .args(["-t", "0.6", "-map", "0:v:0", "-c", "copy"])
        .arg(&staging)
        .status()
        .unwrap()
        .success());
    let indexed = probe_media_without_decode("ffprobe", &staging).unwrap();
    let facts = CheckpointFacts {
        start_ms: 0,
        end_ms: 600,
        event_offset_ms: 0,
        audio_offset_ms: None,
    };
    owner.publish(0, &staging, facts, indexed).unwrap();
}

#[test]
fn one_discard_recovers_from_a_snapshot_without_changing_the_journal_count() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    old_take(root, "0.1");
    let manifest = read_manifest(root).unwrap();
    let original = &manifest.checkpoints[0];
    assert_eq!(original.media.as_ref().unwrap().decoded_video_frames, 7);
    assert_eq!(
        crate::probe_macos_checkpoint("ffprobe", &root.join(&original.file))
            .unwrap()
            .decoded_video_frames,
        6
    );
    // No exception for Stop.
    assert!(
        crate::stitch_complete(root, &manifest.checkpoints, "ffmpeg", "ffprobe", "stop.mp4")
            .is_err()
    );
    let (verified, issue) = verified_recovery_prefix(root, &manifest, "ffmpeg", "ffprobe").unwrap();
    assert_eq!(issue, None);
    assert_eq!(
        verified[0]
            .checkpoint
            .media
            .as_ref()
            .unwrap()
            .decoded_video_frames,
        6
    );
    assert!(!verified[0].snapshot_path().unwrap().starts_with(root));
    drop(verified);
    let result = recover_interrupted(root, "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(result.receipt.state, RecoveryState::Recovered);
    assert_eq!(result.receipt.recovered_segments, 1);
    assert!(result.quarantined.is_none());
    assert!(result.journal_problem.is_none());
    assert_eq!(
        read_manifest(root).unwrap().checkpoints,
        manifest.checkpoints
    );
    let output = verify_media("ffmpeg", "ffprobe", &root.join("recovered.mp4")).unwrap();
    assert_eq!(output.decoded_video_frames, 6);
    assert_eq!(output.duration_ms, 600);
}

#[test]
fn multiple_discards_or_a_wrong_packet_total_cannot_recover() {
    for seek in ["0.0", "0.2"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        old_take(root, seek);
        let mut manifest = read_manifest(root).unwrap();
        if seek == "0.2" {
            assert_eq!(
                manifest.checkpoints[0]
                    .media
                    .as_ref()
                    .unwrap()
                    .decoded_video_frames,
                8
            );
            assert_corrupt(root, &manifest);
        }
        // Exactly one more than decoded, but not the indexed count.
        manifest.checkpoints[0]
            .media
            .as_mut()
            .unwrap()
            .decoded_video_frames = 7;
        assert_corrupt(root, &manifest);
    }
}

fn assert_corrupt(root: &Path, manifest: &crate::CaptureManifest) {
    let (usable, issue) = verified_recovery_prefix(root, manifest, "ffmpeg", "ffprobe").unwrap();
    assert!(usable.is_empty());
    assert_eq!(issue, Some(PrefixIssue::Corrupt(0)));
}

#[test]
fn one_discard_does_not_excuse_other_mismatches() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    old_take(root, "0.1");
    let mut manifest = read_manifest(root).unwrap();
    let original = manifest.checkpoints[0].clone();
    manifest.start.owner_identity = "linux-boot:10017".into();
    assert_corrupt(root, &manifest);
    manifest.start.owner_identity = MAC.into();
    let mutations: &[fn(&mut crate::Checkpoint)] = &[
        |c| c.sha256 = "0".repeat(64),
        |c| c.bytes += 1,
        |c| c.media.as_mut().unwrap().duration_ms += 1,
        |c| c.media.as_mut().unwrap().avg_frame_rate = None,
        |c| c.media.as_mut().unwrap().height = None,
        |c| c.held_last_frame_ms = Some(600),
        |c| c.media.as_mut().unwrap().width = Some(999),
        |c| c.media.as_mut().unwrap().color = Some(Box::default()),
        |c| c.media.as_mut().unwrap().codec_name = None,
        |c| c.media.as_mut().unwrap().decoded_video_frames -= 2,
    ];
    for mutate in mutations {
        manifest.checkpoints[0] = original.clone();
        mutate(&mut manifest.checkpoints[0]);
        assert_corrupt(root, &manifest);
    }
}

#[cfg(unix)]
#[test]
fn unavailable_packet_flags_leave_the_checkpoint_for_retry() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    old_take(root, "0.1");
    let script = root.join("ffprobe-wrapper");
    std::fs::write(
        &script,
        r#"#!/bin/sh
set -e
base=$(dirname "$0")
for arg do last=$arg; done
case "$*" in
    *packet=flags*)
        echo "$last" > "$base/packet-input"
        printf 'packet|flags=KD_\n'
        exit 0 ;;
esac
echo "$last" > "$base/media-input"
exec ffprobe "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let before = std::fs::read(root.join(crate::MANIFEST_FILE)).unwrap();
    assert!(
        recover_interrupted(root, "ffmpeg", script.to_str().unwrap(), OwnerState::Dead).is_err()
    );
    let snapshot = std::fs::read_to_string(root.join("packet-input")).unwrap();
    assert_eq!(
        snapshot,
        std::fs::read_to_string(root.join("media-input")).unwrap()
    );
    assert!(!Path::new(snapshot.trim()).starts_with(root));
    assert!(!Path::new(snapshot.trim()).exists());
    assert_eq!(
        before,
        std::fs::read(root.join(crate::MANIFEST_FILE)).unwrap()
    );
    assert!(!root.join("quarantine").exists());
    assert!(!root.join("recovered.mp4").exists());
    let result = recover_interrupted(root, "ffmpeg", "ffprobe", OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(result.receipt.state, RecoveryState::Recovered);
}
