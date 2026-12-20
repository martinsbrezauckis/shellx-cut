use std::process::Command;

use record_core::FrameRate;
use record_recovery::{verify_media, CheckpointFacts};

use super::{frames_through_stop, trim_gst_final_tail};

#[test]
fn stop_frame_count_respects_exact_and_fractional_cadence_boundaries() {
    let cfr = FrameRate::new(30, 1).unwrap();
    assert_eq!(frames_through_stop(4, cfr).unwrap(), 1);
    assert_eq!(frames_through_stop(33, cfr).unwrap(), 1);
    assert_eq!(frames_through_stop(34, cfr).unwrap(), 2);
    assert_eq!(frames_through_stop(1_000, cfr).unwrap(), 30);

    let fractional = FrameRate::new(30_000, 1_001).unwrap();
    assert_eq!(frames_through_stop(1_000, fractional).unwrap(), 30);
    assert_eq!(frames_through_stop(1_001, fractional).unwrap(), 30);
    assert_eq!(frames_through_stop(1_002, fractional).unwrap(), 31);

    assert!(frames_through_stop(4, FrameRate { num: 0, den: 1 }).is_err());
    assert!(frames_through_stop(4, FrameRate { num: 30, den: 0 }).is_err());
}

#[test]
fn four_millisecond_stop_keeps_one_sparse_picture_in_the_published_file() {
    let dir = tempfile::tempdir().unwrap();
    let staging = dir.path().join("sparse.open.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x48:rate=1/3",
            "-frames:v",
            "1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&staging)
        .status()
        .unwrap();
    assert!(status.success(), "ffmpeg could not create the sparse input");
    let original = verify_media("ffmpeg", "ffprobe", &staging).unwrap();
    assert_eq!(original.decoded_video_frames, 1);
    assert_eq!(original.duration_ms, 3_000);

    let facts = CheckpointFacts {
        start_ms: 0,
        end_ms: 4,
        event_offset_ms: 0,
        audio_offset_ms: None,
    };
    let corrected = trim_gst_final_tail(
        &staging,
        &facts,
        original,
        "ffmpeg",
        "ffprobe",
        FrameRate::new(30, 1).unwrap(),
    )
    .unwrap();
    assert_eq!(corrected.decoded_video_frames, 1);
    assert_eq!(corrected.duration_ms, 33);
    assert_eq!((corrected.width, corrected.height), (Some(64), Some(48)));
    assert_eq!(corrected.codec_name.as_deref(), Some("h264"));
    let on_disk = verify_media("ffmpeg", "ffprobe", &staging).unwrap();
    assert_eq!(on_disk, corrected);
}
