use super::*;

fn begin_fixture(capture: &Path, capture_id: &str) {
    let cadence = record_core::CaptureCadence::from_server_fps(30.0).unwrap();
    begin(capture, capture_id, &cadence).unwrap();
}

#[test]
fn status_page_lists_readable_and_unreadable_unsealed_camera_files() {
    let temp = tempfile::tempdir().unwrap();
    let readable_cap = temp.path().join("cap_cam_ok");
    begin_fixture(&readable_cap, "cap_cam_ok");
    std::fs::create_dir(readable_cap.join("camera")).unwrap();
    let ffmpeg = cut_media::toolpath::ffmpeg();
    let status = std::process::Command::new(&ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=1:size=64x64:rate=10",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(readable_cap.join("camera/camera_ok.mp4"))
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());

    let unreadable_cap = temp.path().join("cap_cam_bad");
    begin_fixture(&unreadable_cap, "cap_cam_bad");
    std::fs::create_dir(unreadable_cap.join("camera")).unwrap();
    std::fs::write(unreadable_cap.join("camera/camera_bad.mp4"), b"not an mp4").unwrap();

    let page = status_page(temp.path(), None, 10).unwrap();
    let ok_json = serde_json::to_value(
        page.captures
            .iter()
            .find(|item| item.capture_id == "cap_cam_ok")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(ok_json["recoverable"], serde_json::json!(true));
    assert_eq!(
        ok_json["camera_files"],
        serde_json::json!([{
            "name": "camera_ok.mp4",
            "kind": "camera (not finalized)",
            "readable": true,
        }])
    );

    let bad_json = serde_json::to_value(
        page.captures
            .iter()
            .find(|item| item.capture_id == "cap_cam_bad")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bad_json["recoverable"], serde_json::json!(false));
    assert_eq!(
        bad_json["camera_files"],
        serde_json::json!([{
            "name": "camera_bad.mp4",
            "kind": "unreadable",
            "readable": false,
        }])
    );
}

#[cfg(unix)]
#[test]
fn status_page_never_follows_camera_symlinks() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_mp4 = outside.path().join("outside.mp4");
    let status = std::process::Command::new(cut_media::toolpath::ffmpeg())
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=1:size=64x64:rate=10",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&outside_mp4)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());

    let cap = temp.path().join("cap_cam_link");
    begin_fixture(&cap, "cap_cam_link");
    std::fs::create_dir(cap.join("camera")).unwrap();
    symlink(&outside_mp4, cap.join("camera/camera_link.mp4")).unwrap();

    let page = status_page(temp.path(), None, 10).unwrap();
    let link_json = serde_json::to_value(
        page.captures
            .iter()
            .find(|item| item.capture_id == "cap_cam_link")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(link_json["recoverable"], serde_json::json!(false));
    assert_eq!(
        link_json["camera_files"],
        serde_json::json!([{
            "name": "camera_link.mp4",
            "kind": "unreadable",
            "readable": false,
        }])
    );
}

#[test]
fn sealed_camera_artifact_is_not_listed_as_unsealed() {
    let temp = tempfile::tempdir().unwrap();
    let cap = temp.path().join("cap_cam_sealed");
    begin_fixture(&cap, "cap_cam_sealed");
    std::fs::create_dir(cap.join("camera")).unwrap();
    let sealed_path = cap.join("camera/camera_sealed.mp4");
    let status = std::process::Command::new(cut_media::toolpath::ffmpeg())
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=1:size=64x64:rate=10",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&sealed_path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success());
    std::fs::write(
        cap.join("project.json"),
        serde_json::json!({
            "camera_artifact": { "video": "camera/camera_sealed.mp4" }
        })
        .to_string(),
    )
    .unwrap();

    let page = status_page(temp.path(), None, 10).unwrap();
    let item = serde_json::to_value(
        page.captures
            .iter()
            .find(|item| item.capture_id == "cap_cam_sealed")
            .unwrap(),
    )
    .unwrap();
    assert!(item.get("camera_files").is_none());
}

#[cfg(unix)]
#[test]
fn status_page_replaces_crafted_unix_camera_filename_with_neutral_label() {
    let temp = tempfile::tempdir().unwrap();
    let cap = temp.path().join("cap_cam_crafted");
    begin_fixture(&cap, "cap_cam_crafted");
    std::fs::create_dir(cap.join("camera")).unwrap();
    std::fs::write(cap.join("camera/1_camera_bad.mp4"), b"not an mp4").unwrap();
    std::fs::write(cap.join(r"camera/C:\private\camera.mp4"), b"not an mp4").unwrap();

    let page = status_page(temp.path(), None, 10).unwrap();
    let item = serde_json::to_value(
        page.captures
            .iter()
            .find(|item| item.capture_id == "cap_cam_crafted")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        item["camera_files"],
        serde_json::json!([
            {"name": "1_camera_bad.mp4", "kind": "unreadable", "readable": false},
            {"name": "camera file 2", "kind": "unreadable", "readable": false},
        ])
    );
}
