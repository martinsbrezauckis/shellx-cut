//! Capture admission and bounded directory enumeration.
use super::*;

#[test]
fn recovery_scan_bounds_total_directory_entries_even_when_none_are_captures() {
    let temp = tempfile::tempdir().unwrap();
    for index in 0..=MAX_RECOVERY_CAPTURE_ENTRIES {
        std::fs::create_dir(temp.path().join(format!("render_{index}"))).unwrap();
    }
    let result = scan(temp.path(), "missing-ffmpeg", "missing-ffprobe");
    assert_eq!(result.failed_closed, ["capture-scan-limit: exceeded"]);
}

// macOS rejects non-text names; Windows uses a different name encoding.
#[cfg(target_os = "linux")]
#[test]
fn recovery_scan_reports_nontext_manifest_folder_without_following_its_link() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::fs::symlink;

    let cache = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let name = OsString::from_vec(b"legacy_\xff".to_vec());
    let capture = cache.path().join(name);
    std::fs::create_dir(&capture).unwrap();
    let empty = scan(cache.path(), "missing-ffmpeg", "missing-ffprobe");
    assert!(empty.failed_closed.is_empty());

    let target = outside.path().join("missing-manifest");
    symlink(&target, capture.join(MANIFEST_FILE)).unwrap();
    let planted = scan(cache.path(), "missing-ffmpeg", "missing-ffprobe");
    assert_eq!(
        planted.failed_closed,
        ["capture-id-unavailable: invalid_capture_id"]
    );
    assert!(!target.exists());
}
