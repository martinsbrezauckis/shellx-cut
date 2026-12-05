use super::camera_timing::{CameraTimingPin, CAMERA_TIMING_SCHEMA};
use std::fs;

const LEAF: &str = "camera_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.mp4";

#[test]
fn first_accepted_camera_frame_has_bound_durable_timing() {
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("cap-one");
    let camera = capture.join("camera");
    fs::create_dir_all(&camera).unwrap();
    let media = camera.join(LEAF);
    fs::write(&media, b"accepted frame output").unwrap();
    let pin = CameraTimingPin::publish_first(
        &capture,
        "cap-one",
        LEAF,
        &media,
        123_000_000,
        0,
        2_500_000_000,
    )
    .unwrap();
    assert_eq!(pin.schema, CAMERA_TIMING_SCHEMA);
    assert_eq!(pin.first_compact_ns, 123_000_000);
    assert_eq!(
        CameraTimingPin::read_trusted(&capture, "cap-one", LEAF, &media).unwrap(),
        Some(pin.clone())
    );
    assert!(CameraTimingPin::publish_first(&capture, "cap-one", LEAF, &media, 999, 0, 0).is_err());
    fs::write(pin.journal_path(&capture), b"forged timing\n").unwrap();
    assert_eq!(
        CameraTimingPin::read_trusted(&capture, "cap-one", LEAF, &media).unwrap(),
        None
    );
}

#[test]
fn staged_camera_pin_follows_only_the_same_file_into_published_run() {
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("cap-two");
    let staging = capture.join(".camera-staging");
    let camera = capture.join("camera");
    fs::create_dir_all(&staging).unwrap();
    fs::create_dir(&camera).unwrap();
    let stage = staging.join(LEAF);
    fs::write(&stage, b"accepted first frame").unwrap();
    let pin = CameraTimingPin::publish_first(
        &capture,
        "cap-two",
        LEAF,
        &stage,
        210_000_000,
        0,
        3_000_000_000,
    )
    .unwrap();
    let published = camera.join(LEAF);
    fs::rename(&stage, &published).unwrap();
    assert_eq!(
        CameraTimingPin::read_trusted(&capture, "cap-two", LEAF, &published).unwrap(),
        Some(pin)
    );
    let replacement = camera.join("replacement.mp4");
    fs::write(&replacement, b"replacement file with plausible media").unwrap();
    fs::remove_file(&published).unwrap();
    fs::rename(&replacement, &published).unwrap();
    assert_eq!(
        CameraTimingPin::read_trusted(&capture, "cap-two", LEAF, &published).unwrap(),
        None
    );
}

#[test]
fn same_folder_timing_claim_without_external_producer_origin_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let capture = temp.path().join("cap-three");
    let camera = capture.join("camera");
    fs::create_dir_all(&camera).unwrap();
    let media = camera.join(LEAF);
    fs::write(&media, b"accepted frame output").unwrap();
    let pin = CameraTimingPin::publish_first(
        &capture,
        "cap-three",
        LEAF,
        &media,
        123_000_000,
        0,
        2_500_000_000,
    )
    .unwrap();
    let journal = pin.journal_path(&capture);
    assert!(
        CameraTimingPin::read_trusted(&capture, "cap-three", LEAF, &media)
            .unwrap()
            .is_some()
    );
    cut_media::cache_trust::forget(&journal);
    assert!(
        CameraTimingPin::read_trusted(&capture, "cap-three", LEAF, &media)
            .unwrap()
            .is_none()
    );
}
