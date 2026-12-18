use super::*;

#[test]
fn draft_preview_preserves_cache_inventory_across_reopen() {
    let root = tempfile::tempdir().unwrap();
    let store = cut_core::ProjectStore::create(root.path(), "cache", None).unwrap();
    let dir = store.dir.clone();
    for (kind, name) in [
        (CacheKind::Proxies, "a1.mp4"),
        (CacheKind::Thumbnails, "a1.jpg"),
    ] {
        std::fs::write(dir.join(kind.directory()).join(name), b"owned").unwrap();
        record_generated(&dir, kind, "a1", OsStr::new(name)).unwrap();
    }
    let preview = |store: &cut_core::ProjectStore| {
        inventory::build_preview(store, "test".into())
            .unwrap()
            .public
    };
    let before = preview(&store);
    assert_eq!(before["inventory"], json!({"files": 2, "bytes": 10}));
    let draft = dir.join("proxies/preview-cache");
    std::fs::create_dir(&draft).unwrap();
    std::fs::write(draft.join("preview.mp4"), b"draft").unwrap();
    assert_eq!(preview(&store), before);
    drop(store);
    assert_eq!(
        preview(&cut_core::ProjectStore::open(&dir).unwrap()),
        before
    );
}

#[test]
fn draft_preview_exception_refuses_files_links_and_other_roots() {
    let root = tempfile::tempdir().unwrap();
    let store = cut_core::ProjectStore::create(root.path(), "cache", None).unwrap();
    let dir = &store.dir;
    inventory::build_preview(&store, "test".into()).unwrap();
    let assert_conflict = || {
        let Err(error) = inventory::build_preview(&store, "test".into()) else {
            panic!("an unexpected cache entry must block preview");
        };
        assert_eq!(error.code, cut_core::error_codes::CONFLICT);
    };
    let wrong_root = dir.join("filmstrip/preview-cache");
    std::fs::create_dir(&wrong_root).unwrap();
    assert_conflict();
    std::fs::remove_dir(wrong_root).unwrap();
    let draft = dir.join("proxies/preview-cache");
    std::fs::write(&draft, b"foreign").unwrap();
    assert_conflict();
    assert_eq!(std::fs::read(&draft).unwrap(), b"foreign");
    #[cfg(any(unix, windows))]
    {
        std::fs::remove_file(&draft).unwrap();
        let outside = root.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &draft).unwrap();
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_dir(&outside, &draft) {
            // Windows can require Developer Mode or elevated link privileges.
            if error.raw_os_error() == Some(1314) {
                return;
            }
            panic!("creating a test directory link failed: {error}");
        }
        assert_conflict();
    }
}

#[tokio::test]
async fn preview_and_confirmed_job_only_remove_aged_owned_unreferenced_cache() {
    let (_root, state) = state_with_project().await;
    let (project_dir, path, source, export, capture, receipt) = {
        let project = state.project.read().await;
        let store = project.as_ref().unwrap();
        let path = store.proxies_dir().join("a1.mp4");
        let source = store.dir.join("source.mp4");
        let export = store.dir.join("exports/final.mp4");
        let capture = store.dir.join("captures/cap-001/source.mp4");
        let receipt = store.dir.join("receipts/a1.words.json");
        std::fs::write(&path, b"proxy").unwrap();
        std::fs::create_dir_all(export.parent().unwrap()).unwrap();
        std::fs::create_dir_all(capture.parent().unwrap()).unwrap();
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&export, b"export").unwrap();
        std::fs::write(&capture, b"capture").unwrap();
        std::fs::write(&receipt, b"receipt").unwrap();
        (store.dir.clone(), path, source, export, capture, receipt)
    };
    age(&path);
    record_generated(&project_dir, CacheKind::Proxies, "a1", OsStr::new("a1.mp4")).unwrap();
    let draft = project_dir.join("proxies/preview-cache");
    std::fs::create_dir(&draft).unwrap();
    let segment = draft.join("draft2_test.mp4");
    std::fs::write(&segment, b"segment").unwrap();
    age(&segment);
    std::fs::write(draft.join("notes.txt"), b"foreign").unwrap();
    let preview = crate::dispatch::dispatch(
        &state,
        "project.cache_preview",
        json!({}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(preview.ok, "preview: {:?}", preview.error);
    let preview = preview.result.unwrap();
    assert_eq!(preview["status"], "ready");
    assert_eq!(preview["purgeable"]["files"], 1);
    let started = crate::dispatch::dispatch(
        &state,
        "project.cache_purge",
        json!({"plan_id": preview["plan_id"], "confirm": true}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(started.ok, "start: {:?}", started.error);
    let job_id = started.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    for _ in 0..50 {
        if state.jobs.get(&job_id).is_some_and(|job| {
            matches!(
                job.state,
                crate::jobs::JobState::Done | crate::jobs::JobState::Failed
            )
        }) {
            break;
        }
        tokio::task::yield_now().await;
    }
    let job = state.jobs.get(&job_id).unwrap();
    assert!(
        matches!(job.state, crate::jobs::JobState::Done),
        "job: {job:?}"
    );
    let reconciliation = &job.result.as_ref().unwrap()["reconciliation"];
    assert_eq!(reconciliation["before"]["files"], 1);
    assert_eq!(reconciliation["before"]["bytes"], 5);
    assert_eq!(reconciliation["removed"]["files"], 1);
    assert_eq!(reconciliation["removed"]["bytes"], 5);
    assert_eq!(reconciliation["after"]["files"], 0);
    assert_eq!(reconciliation["after"]["bytes"], 0);
    assert_eq!(reconciliation["balanced"], true);
    assert!(!path.exists());
    assert_eq!(std::fs::read(segment).unwrap(), b"segment");
    assert_eq!(std::fs::read(draft.join("notes.txt")).unwrap(), b"foreign");
    assert!(source.exists());
    assert!(export.exists());
    assert!(capture.exists());
    assert!(receipt.exists());
    let remeasured = crate::dispatch::dispatch(
        &state,
        "project.cache_preview",
        json!({}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(
        remeasured.ok,
        "post-purge remeasure: {:?}",
        remeasured.error
    );
    assert_eq!(remeasured.result.unwrap()["inventory"]["files"], 0);
}
