use super::*;

fn begin_fixture(capture: &Path, capture_id: &str) {
    let cadence = record_core::CaptureCadence::from_server_fps(30.0).unwrap();
    begin(capture, capture_id, &cadence).unwrap();
}

#[tokio::test]
async fn status_ignores_render_cache_but_reports_damaged_captures() {
    let (_temp, state, fixture_capture) = crate::screen_record::take_edit::tests::fixture().await;
    let guard = state.project.read().await;
    let store = guard.as_ref().unwrap();
    let cache = crate::screen_record::screen_record_cache_dir(&store.dir).unwrap();
    for id in ["cap_status_one", "cap_status_two"] {
        let capture = cache.join(id);
        begin_fixture(&capture, id);
        let source = capture.join("source.mp4");
        std::fs::write(&source, b"complete recording").unwrap();
        complete(&capture, &source).unwrap();
    }
    let take = &store.project.recordings[0];
    let render = crate::screen_record::render_cleanup::destination(
        &store.dir,
        take,
        std::ffi::OsStr::new("render.mp4"),
    )
    .unwrap();
    std::fs::write(&render, b"verified render").unwrap();
    crate::screen_record::render_cleanup::remember(&store.dir, take, &render).unwrap();
    std::fs::remove_dir_all(fixture_capture).unwrap();
    let page = status_page(&cache, None, 100).unwrap();
    let rows: Vec<_> = page
        .captures
        .iter()
        .map(|item| (item.capture_id.as_str(), item.status.state.clone()))
        .collect();
    assert_eq!(
        rows,
        [
            (
                "cap_status_one",
                record_recovery::CaptureRecoveryState::Complete
            ),
            (
                "cap_status_two",
                record_recovery::CaptureRecoveryState::Complete
            )
        ]
    );
    let damaged = cache.join("cap_damaged");
    std::fs::create_dir(&damaged).unwrap();
    std::fs::write(damaged.join(MANIFEST_FILE), b"invalid journal\n").unwrap();
    let page = status_page(&cache, None, 100).unwrap();
    let damaged = page
        .captures
        .iter()
        .find(|item| item.capture_id == "cap_damaged")
        .unwrap();
    assert_eq!(
        serde_json::to_value(&damaged.status).unwrap()["state"],
        "corrupt"
    );
}

#[cfg(unix)]
#[test]
fn status_treats_manifest_links_the_same_for_existing_and_missing_outside_targets() {
    use std::os::unix::fs::symlink;

    let cache = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_capture = outside.path().join("outside_capture");
    begin_fixture(&outside_capture, "outside_capture");
    let existing = outside_capture.join(MANIFEST_FILE);
    let missing = outside.path().join("missing-manifest");
    let contents = std::fs::read(&existing).unwrap();
    for (id, target) in [("legacy_existing", &existing), ("legacy_missing", &missing)] {
        let capture = cache.path().join(id);
        std::fs::create_dir(&capture).unwrap();
        symlink(target, capture.join(MANIFEST_FILE)).unwrap();
    }
    std::fs::create_dir(cache.path().join("cap_damaged")).unwrap();
    std::fs::create_dir(cache.path().join("renders")).unwrap();

    // Directory entries must also be independent of whether an outside target exists.
    symlink(outside.path(), cache.path().join("cap_link_existing")).unwrap();
    symlink(
        outside.path().join("missing-dir"),
        cache.path().join("cap_link_missing"),
    )
    .unwrap();
    symlink(outside.path(), cache.path().join("legacy_link_existing")).unwrap();
    symlink(
        outside.path().join("missing-dir"),
        cache.path().join("legacy_link_missing"),
    )
    .unwrap();

    let page = status_page(cache.path(), None, 100).unwrap();
    let rows: Vec<_> = page
        .captures
        .iter()
        .map(|item| {
            (
                item.capture_id.as_str(),
                serde_json::to_value(&item.status).unwrap()["state"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("cap_damaged", "corrupt".to_owned()),
            ("legacy_existing", "corrupt".to_owned()),
            ("legacy_missing", "corrupt".to_owned()),
        ]
    );
    assert_eq!(std::fs::read(&existing).unwrap(), contents);
    assert!(!missing.exists());
}
