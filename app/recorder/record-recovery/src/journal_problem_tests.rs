//! A journal that fails its checks is shown to the person: one fixed Cut
//! sentence plus how many parts were kept. A received folder is handled the
//! same way as an own one, and nothing the journal names can reach outside
//! its own folder.

use std::fs;
use std::path::Path;

use tempfile::tempdir;

use crate::recovery_tests::{segment, tools};
use crate::{
    read_manifest, recover_interrupted, recovery_status, CaptureStart, ManifestOwner, OwnerState,
    MANIFEST_FILE,
};

const DAMAGED: &str = "This recording's log is damaged or was changed.";

fn status_json(root: &Path) -> serde_json::Value {
    serde_json::to_value(recovery_status(root)).unwrap()
}

fn notice(root: &Path) -> Option<String> {
    status_json(root)["journal_problem"]["notice"]
        .as_str()
        .map(str::to_string)
}

fn two_segments(root: &Path) {
    let mut owner = ManifestOwner::begin(root, CaptureStart::new("cap", 100)).unwrap();
    segment(&mut owner, 0);
    segment(&mut owner, 1);
}

fn lines(root: &Path) -> Vec<String> {
    fs::read_to_string(root.join(MANIFEST_FILE))
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

fn write_lines(root: &Path, lines: &[String]) {
    fs::write(root.join(MANIFEST_FILE), lines.join("\n") + "\n").unwrap();
}

#[test]
fn an_intact_recording_shows_no_notice() {
    let root = tempdir().unwrap();
    two_segments(root.path());
    assert_eq!(notice(root.path()), None);
    assert!(status_json(root.path()).get("journal_problem").is_none());
    let (ffmpeg, ffprobe) = tools(root.path());
    let result = recover_interrupted(root.path(), &ffmpeg, &ffprobe, OwnerState::Dead)
        .unwrap()
        .unwrap();
    assert_eq!(result.journal_problem, None);
    assert_eq!(notice(root.path()), None);
}

#[test]
fn a_broken_entry_order_says_so_and_keeps_nothing_it_cannot_read() {
    let root = tempdir().unwrap();
    two_segments(root.path());
    let mut all = lines(root.path());
    // Swap the two checkpoint entries: sequence 1 now comes before 0.
    let last = all.len() - 1;
    all.swap(last, last - 2);
    write_lines(root.path(), &all);
    assert!(read_manifest(root.path()).is_err());
    let sentence = notice(root.path()).expect("a broken order is shown");
    assert!(sentence.starts_with(DAMAGED), "{sentence}");
    assert_eq!(status_json(root.path())["journal_problem"]["parts_kept"], 0);
}

#[test]
fn a_checkpoint_whose_hash_does_not_match_is_shown_with_the_kept_length() {
    let root = tempdir().unwrap();
    two_segments(root.path());
    fs::write(
        root.path().join("checkpoints/segment-000001.mp4"),
        b"changed",
    )
    .unwrap();
    let (ffmpeg, ffprobe) = tools(root.path());
    let result = recover_interrupted(root.path(), &ffmpeg, &ffprobe, OwnerState::Dead)
        .unwrap()
        .unwrap();
    // The typed fact is carried on the recovery result itself.
    let carried = result.journal_problem.expect("carried to the result");
    assert_eq!((carried.parts_kept, carried.parts_dropped), (1, 1));
    assert_eq!(
        serde_json::to_value(&carried).unwrap(),
        status_json(root.path())["journal_problem"]
    );
    let problem = status_json(root.path())["journal_problem"].clone();
    assert_eq!(problem["parts_kept"], 1);
    assert_eq!(problem["parts_dropped"], 1);
    assert_eq!(problem["kept_ms"], 100);
    assert_eq!(
        problem["notice"],
        "This recording's log is damaged or was changed. Cut kept the parts that still match what was recorded about them (up to 0:00)."
    );
}

#[test]
fn a_torn_tail_is_shown_before_and_after_it_is_repaired() {
    let root = tempdir().unwrap();
    two_segments(root.path());
    let mut bytes = fs::read(root.path().join(MANIFEST_FILE)).unwrap();
    bytes.extend_from_slice(b"{\"kind\":\"checkpoint\",\"seq");
    fs::write(root.path().join(MANIFEST_FILE), bytes).unwrap();
    let before = notice(root.path()).expect("torn tail is shown");
    assert!(before.starts_with(DAMAGED), "{before}");
    let (ffmpeg, ffprobe) = tools(root.path());
    recover_interrupted(root.path(), &ffmpeg, &ffprobe, OwnerState::Dead)
        .unwrap()
        .unwrap();
    let problem = status_json(root.path())["journal_problem"].clone();
    assert_eq!(
        (
            problem["parts_kept"].as_u64(),
            problem["parts_dropped"].as_u64()
        ),
        (Some(2), Some(0))
    );
    assert_eq!(notice(root.path()), Some(before));
}

/// A journal that names a part outside its own recording folder is refused as
/// a journal problem and nothing outside the folder is read, moved or removed.
#[test]
fn a_part_named_outside_the_folder_is_refused_and_touches_nothing() {
    for named in [
        "../other/part.mp4",
        "/tmp/cut-journal-notice-abs.mp4",
        "checkpoints/../../other/part.mp4",
    ] {
        let parent = tempdir().unwrap();
        let root = parent.path().join("cap");
        let other = parent.path().join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("part.mp4"), b"outside").unwrap();
        fs::create_dir_all(&root).unwrap();
        two_segments(&root);
        let mut all = lines(&root);
        let last = all.len() - 1;
        all[last] = all[last].replace("checkpoints/segment-000001.mp4", named);
        assert!(
            all[last].contains(named) || named.starts_with('/'),
            "{named}"
        );
        write_lines(&root, &all);
        let sentence = notice(&root).unwrap_or_else(|| panic!("{named}: not shown"));
        assert!(sentence.starts_with(DAMAGED), "{sentence}");
        assert_eq!(
            status_json(&root)["journal_problem"]["kind"],
            "outside_folder"
        );
        let (ffmpeg, ffprobe) = tools(&root);
        assert!(recover_interrupted(&root, &ffmpeg, &ffprobe, OwnerState::Dead).is_err());
        assert_eq!(fs::read(other.join("part.mp4")).unwrap(), b"outside");
        assert!(!Path::new("/tmp/cut-journal-notice-abs.mp4").exists());
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
    }
}

#[cfg(unix)]
#[test]
fn a_checkpoint_that_is_a_link_out_of_the_folder_is_refused_and_left_alone() {
    let parent = tempdir().unwrap();
    let root = parent.path().join("cap");
    let other = parent.path().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::create_dir_all(&root).unwrap();
    fs::write(other.join("part.mp4"), b"outside").unwrap();
    two_segments(&root);
    let part = root.join("checkpoints/segment-000001.mp4");
    fs::remove_file(&part).unwrap();
    std::os::unix::fs::symlink(other.join("part.mp4"), &part).unwrap();
    let (ffmpeg, ffprobe) = tools(&root);
    recover_interrupted(&root, &ffmpeg, &ffprobe, OwnerState::Dead)
        .unwrap()
        .unwrap();
    let problem = status_json(&root)["journal_problem"].clone();
    assert_eq!(
        (
            problem["parts_kept"].as_u64(),
            problem["parts_dropped"].as_u64()
        ),
        (Some(1), Some(1))
    );
    assert_eq!(fs::read(other.join("part.mp4")).unwrap(), b"outside");
    assert!(fs::symlink_metadata(&part)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(!root
        .join("quarantine")
        .join("segment-000001.mp4.corrupt")
        .exists());
    assert!(notice(&root).is_some());
}
