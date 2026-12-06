use super::tests::begin_fixture;
use super::*;

#[cfg(unix)]
#[test]
fn scan_and_status_never_follow_a_manifest_symlink() {
    use std::os::unix::fs::symlink;

    let cache = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_capture = outside.path().join("outside");
    begin_fixture(&outside_capture, "outside");
    let outside_manifest = outside_capture.join(MANIFEST_FILE);
    let before = std::fs::read(&outside_manifest).unwrap();
    let capture = cache.path().join("capture");
    std::fs::create_dir(&capture).unwrap();
    symlink(&outside_manifest, capture.join(MANIFEST_FILE)).unwrap();
    std::fs::create_dir(cache.path().join("cap_missing")).unwrap();

    let scan = scan(cache.path(), "missing-ffmpeg", "missing-ffprobe");
    assert!(scan
        .failed_closed
        .contains(&"capture: manifest_invalid".into()));
    assert!(scan
        .failed_closed
        .contains(&"cap_missing: manifest_invalid".into()));
    let page = status_page(cache.path(), None, 10).unwrap();
    assert_eq!(page.captures.len(), 2);
    assert!(page.captures.iter().all(|item| {
        matches!(
            serde_json::to_value(item).unwrap()["state"].as_str(),
            Some("corrupt")
        )
    }));
    assert_eq!(std::fs::read(&outside_manifest).unwrap(), before);
}

#[test]
fn an_unreadable_journal_is_reported_with_its_typed_fact_and_set_aside_inside_its_folder() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("screen_record");
    let capture = cache.join("cap");
    begin_fixture(&capture, "cap");
    std::fs::OpenOptions::new()
        .append(true)
        .open(capture.join(record_recovery::MANIFEST_FILE))
        .unwrap()
        .write_all(b"not a journal entry\n")
        .unwrap();
    let outside = temp.path().join("outside.txt");
    std::fs::write(&outside, b"untouched").unwrap();

    let result = scan(&cache, "missing-ffmpeg", "missing-ffprobe");
    assert_eq!(result.failed_closed, ["cap: manifest_invalid"]);
    assert_eq!(result.journal_problems.len(), 1);
    let (id, problem) = &result.journal_problems[0];
    assert_eq!(id, "cap");
    assert_eq!(problem.kind, record_recovery::JournalProblemKind::Order);
    assert!(problem
        .notice
        .starts_with("This recording's log is damaged or was changed."));
    // The unreadable journal moved only inside its own folder.
    assert!(capture
        .join("quarantine/capture.manifest.invalid.jsonl")
        .is_file());
    assert_eq!(std::fs::read(&outside).unwrap(), b"untouched");
}

#[test]
fn a_cut_off_journal_is_recovered_and_reported_with_its_typed_fact() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("screen_record");
    let capture = cache.join("cap");
    begin_fixture(&capture, "cap");
    std::fs::OpenOptions::new()
        .append(true)
        .open(capture.join(record_recovery::MANIFEST_FILE))
        .unwrap()
        .write_all(b"{\"kind\":\"checkpoint\",\"seq")
        .unwrap();
    // Owned by a process that no longer exists: begin_fixture records this one.
    let manifest_path = capture.join(record_recovery::MANIFEST_FILE);
    let text = std::fs::read_to_string(&manifest_path).unwrap();
    let identity = record_recovery::read_manifest(&capture)
        .unwrap()
        .start
        .owner_identity;
    std::fs::write(
        &manifest_path,
        text.replace(&identity, "no-such-process-identity"),
    )
    .unwrap();
    let result = scan(&cache, "missing-ffmpeg", "missing-ffprobe");
    assert!(
        result.failed_closed.is_empty(),
        "{:?}",
        result.failed_closed
    );
    assert_eq!(result.recovered, ["cap"]);
    assert_eq!(result.journal_problems.len(), 1);
    assert_eq!(
        result.journal_problems[0].1.kind,
        record_recovery::JournalProblemKind::TornTail
    );
}
