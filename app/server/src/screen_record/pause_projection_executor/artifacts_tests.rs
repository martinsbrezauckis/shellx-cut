use super::*;

#[cfg(unix)]
#[test]
fn opened_projection_artifact_rejects_a_leaf_swapped_to_a_link_after_preflight() {
    use std::os::unix::fs::symlink;

    let capture = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let source = capture.path().join("run.mp4");
    let target = outside.path().join("replacement.mp4");
    std::fs::write(&source, b"sealed projection source").unwrap();
    std::fs::write(&target, b"outside replacement").unwrap();

    assert!(is_plain_regular_file(&source).unwrap());
    std::fs::remove_file(&source).unwrap();
    symlink(&target, &source).unwrap();

    // This is the exact post-preflight branch: Unix refuses the no-follow
    // open, while Windows obtains a reparse-point handle and rejects its
    // metadata before any projection reader can consume bytes.
    assert!(open_checked_nofollow(&source).is_err());
    let error = sha256(&source).unwrap_err();
    assert!(error
        .suggested_action
        .unwrap()
        .contains("Keep the recording folder"));
    assert!(read_nofollow(&source).is_err());
}

/// A journal can name `NUL.mp4` or `CON`: on Windows that opens a device, so
/// the name is refused on every system even when such a file exists here.
#[cfg(not(windows))]
#[test]
fn a_journal_naming_a_windows_device_name_is_refused() {
    let capture = tempfile::tempdir().unwrap();
    for name in ["NUL.mp4", "CON", "com1.mp4"] {
        std::fs::write(capture.path().join(name), b"video").unwrap();
        assert!(contained_artifact(capture.path(), name).is_err(), "{name}");
    }
    std::fs::create_dir(capture.path().join("AUX")).unwrap();
    std::fs::write(capture.path().join("AUX/part.mp4"), b"video").unwrap();
    assert!(contained_artifact(capture.path(), "AUX/part.mp4").is_err());
    std::fs::write(capture.path().join("part.mp4"), b"video").unwrap();
    assert!(contained_artifact(capture.path(), "part.mp4").is_ok());
}
