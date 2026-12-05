use super::*;
use crate::dispatch::dispatch;
use cut_core::{Actor, Asset, ProjectStore};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

fn nanos_for_test(time: std::time::SystemTime) -> i128 {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
        Err(err) => -(i128::try_from(err.duration().as_nanos()).unwrap_or(i128::MAX)),
    }
}

fn create_500_file_project(root: &Path) -> (PathBuf, Vec<PathBuf>) {
    let media_dir = root.join("media");
    fs::create_dir_all(&media_dir).unwrap();
    let mut store = ProjectStore::create(root, "five-hundred", None).unwrap();
    let project_dir = store.dir.clone();
    let mut paths = Vec::with_capacity(500);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    for i in 0..500usize {
        let p = media_dir.join(format!("clip-{i:03}.mp4"));
        let content = format!("fixture-source-bytes-{i:04}");
        fs::write(&p, content.as_bytes()).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let hash = cut_core::hash_file(&p).unwrap();
        let asset_id = format!("a{i:03}");
        store
            .record_import_with(
                Some(asset_id.clone()),
                Asset {
                    full_file_digest: None,
                    path: p.to_string_lossy().into_owned(),
                    hash,
                    probe: Some(json!({"kind": "video", "duration_ms": 1000})),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
                json!({"proxy": false}),
            )
            .unwrap();
        if i % 10 == 0 {
            store
                .apply(
                    "edit.insert",
                    json!({"asset": asset_id, "track": "v1", "at_ms": (i as u64) * 100, "src_range_ms": [0, 100], "ripple": false}),
                    Actor::system(),
                    None,
                )
                .unwrap();
        }
        paths.push(p);
    }
    store.save().unwrap();
    (project_dir, paths)
}

#[tokio::test]
async fn proxy_check_terminal_waits_for_the_pinned_cold_source_pass() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("changed.mp4");
    fs::write(&source, b"original bytes").unwrap();
    let recorded_hash = cut_core::hash_file(&source).unwrap();
    let mut store = ProjectStore::create(root.path(), "refresh", None).unwrap();
    let dir = store.dir.clone();
    store
        .record_import_with(
            Some("a1".into()),
            Asset {
                full_file_digest: None,
                path: source.display().to_string(),
                hash: recorded_hash,
                probe: Some(json!({"kind":"video", "duration_ms":1000})),
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
            Actor::system(),
            None,
            json!({"proxy":false}),
        )
        .unwrap();
    store.save().unwrap();
    fs::write(&source, b"replacement bytes").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
    fs::OpenOptions::new()
        .write(true)
        .open(&source)
        .unwrap()
        .set_modified(old)
        .unwrap();

    let state = AppState::new();
    state
        .source_verdicts
        .age_test_ctime_to(&source, nanos_for_test(old));
    let (reached, resume) = state.source_verdicts.install_open_pass_gate("a1".into());
    let opened = dispatch(&state, "project.open", json!({"path":dir}), Actor::system()).await;
    assert!(opened.ok, "{:?}", opened.error);
    tokio::time::timeout(std::time::Duration::from_secs(30), reached.notified())
        .await
        .expect("cold source pass reached its pinned asset");
    let job_id = state
        .jobs
        .list()
        .into_iter()
        .find(|job| job.kind == "proxy_check")
        .expect("open proxy check job")
        .job_id;

    // The source pass has not verified the replacement yet. No terminal job
    // refresh may tell the UI to stop listening before it does.
    let prematurely_done = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if state
                .jobs
                .get(&job_id)
                .is_some_and(|job| job.state == crate::jobs::JobState::Done)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    {
        let (lock, condvar) = &*resume;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
    }
    state.source_verdicts.wait_for_open_pass().await;
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if state
                .jobs
                .get(&job_id)
                .is_some_and(|job| job.state == crate::jobs::JobState::Done)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("proxy_check should finish after source verdict");
    let checked = dispatch(
        &state,
        "media.check",
        json!({"asset":"a1"}),
        Actor::system(),
    )
    .await;
    assert_eq!(checked.result.unwrap()["changed_count"], 1);
    assert!(
        prematurely_done.is_err(),
        "proxy_check finished before source verdict"
    );
}

#[tokio::test]
async fn old_open_pass_wait_releases_on_project_switch_without_finishing_new_pass() {
    let root = tempfile::tempdir().unwrap();
    // A real project switch passes ProjectStore::dir, even when TEMP uses 8.3 names.
    let old_dir = ProjectStore::create(root.path(), "old", None).unwrap().dir;
    let new_dir = ProjectStore::create(root.path(), "new", None).unwrap().dir;
    let state = AppState::new();
    let old_generation = state.source_verdicts.switch_project_async(&old_dir).await;
    let _old_cancel = state
        .source_verdicts
        .mark_open_pass_started(&old_dir, old_generation)
        .unwrap();
    let old_waiter = state
        .source_verdicts
        .wait_for_pinned_open_pass(&old_dir, old_generation);
    tokio::pin!(old_waiter);
    // Poll once so the wait is armed before the switch, independent of scheduling.
    tokio::select! {
        biased;
        () = &mut old_waiter => panic!("old pass should still be running"),
        () = std::future::ready(()) => {}
    }
    let new_generation = state.source_verdicts.switch_project_async(&new_dir).await;
    let _new_cancel = state
        .source_verdicts
        .mark_open_pass_started(&new_dir, new_generation)
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), old_waiter)
        .await
        .expect("old generation wait must release on switch");
    state
        .source_verdicts
        .mark_open_pass_finished(&old_dir, old_generation);
    assert!(state.source_verdicts.open_pass_running());
    state
        .source_verdicts
        .mark_open_pass_finished(&new_dir, new_generation);
}

#[tokio::test]
async fn five_hundred_files_cold_warm_and_one_changed_counts() {
    let root = tempfile::tempdir().unwrap();
    let (project_dir, media_paths) = create_500_file_project(root.path());
    let old_ctime =
        nanos_for_test(std::time::SystemTime::now() - std::time::Duration::from_secs(120));

    // 1) Cold open: returns without waiting, background pass hashes all 500 unique files once.
    let cold_state = AppState::new();
    for p in &media_paths {
        cold_state.source_verdicts.age_test_ctime_to(p, old_ctime);
    }
    let cold_open = dispatch(
        &cold_state,
        "project.open",
        json!({"path": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(cold_open.ok, "{:?}", cold_open.error);
    cold_state.source_verdicts.wait_for_open_pass().await;
    assert_eq!(
        cold_state.source_verdicts.hash_reads(),
        500,
        "cold open must hash each of the 500 unique files exactly once"
    );
    for i in 0..500usize {
        verified_asset_info(&cold_state, &format!("a{i:03}"))
            .await
            .unwrap();
    }
    assert_eq!(cold_state.source_verdicts.hash_reads(), 500);
    let _ = dispatch(&cold_state, "project.close", json!({}), Actor::system()).await;

    // 2) Warm open + 500 calls: 0 full hash reads on a fresh AppState.
    let warm_state = AppState::new();
    for p in &media_paths {
        warm_state.source_verdicts.age_test_ctime_to(p, old_ctime);
    }
    let warm_open = dispatch(
        &warm_state,
        "project.open",
        json!({"path": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(warm_open.ok, "{:?}", warm_open.error);
    warm_state.source_verdicts.wait_for_open_pass().await;
    assert_eq!(
        warm_state.source_verdicts.hash_reads(),
        0,
        "warm open must perform 0 full hash reads"
    );
    for i in 0..500usize {
        verified_asset_info(&warm_state, &format!("a{i:03}"))
            .await
            .unwrap();
    }
    assert_eq!(
        warm_state.source_verdicts.hash_reads(),
        0,
        "warm open + 500 verified_asset_info calls must perform 0 full hash reads"
    );
    let _ = dispatch(&warm_state, "project.close", json!({}), Actor::system()).await;

    // 3) One changed among 500: exactly 1 full hash read.
    let changed_path = &media_paths[250];
    let later = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    fs::write(changed_path, b"changed-bytes-for-clip-250").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(changed_path)
        .unwrap()
        .set_modified(later)
        .unwrap();

    let changed_state = AppState::new();
    for (idx, p) in media_paths.iter().enumerate() {
        let target_ctime = if idx == 250 {
            nanos_for_test(later)
        } else {
            old_ctime
        };
        changed_state
            .source_verdicts
            .age_test_ctime_to(p, target_ctime);
    }
    let changed_open = dispatch(
        &changed_state,
        "project.open",
        json!({"path": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(changed_open.ok, "{:?}", changed_open.error);
    changed_state.source_verdicts.wait_for_open_pass().await;
    assert_eq!(
        changed_state.source_verdicts.hash_reads(),
        1,
        "one changed among 500 must perform exactly 1 full hash read"
    );
    for i in 0..500usize {
        let id = format!("a{i:03}");
        let res = verified_asset_info(&changed_state, &id).await;
        if i == 250 {
            let err = res.expect_err("changed clip 250 must refuse");
            assert_eq!(err.code, error_codes::CONFLICT);
            assert!(err.cause.contains("clip-250.mp4"));
        } else {
            res.unwrap();
        }
    }
    assert_eq!(changed_state.source_verdicts.hash_reads(), 1);
}

#[tokio::test]
async fn cold_open_checks_timeline_first_and_skips_files_checked_on_demand() {
    let root = tempfile::tempdir().unwrap();
    let unused_file = root.path().join("unused.mp4");
    let timeline_file = root.path().join("timeline.mp4");
    let duplicate_file = timeline_file.clone();
    fs::write(&unused_file, b"unused-bytes").unwrap();
    fs::write(&timeline_file, b"timeline-bytes").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    for p in [&unused_file, &timeline_file] {
        fs::OpenOptions::new()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    let mut store = ProjectStore::create(root.path(), "priority", None).unwrap();
    let project_dir = store.dir.clone();
    for (id, path) in [
        ("a_unused", &unused_file),
        ("z_timeline", &timeline_file),
        ("z_duplicate", &duplicate_file),
    ] {
        store
            .record_import_with(
                Some(id.into()),
                Asset {
                    full_file_digest: None,
                    path: path.to_string_lossy().into_owned(),
                    hash: cut_core::hash_file(path).unwrap(),
                    probe: Some(json!({"kind": "video", "duration_ms": 1000})),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
                json!({"proxy": false}),
            )
            .unwrap();
    }
    store
        .apply(
            "edit.insert",
            json!({"asset": "z_timeline", "track": "v1", "at_ms": 0, "src_range_ms": [0, 100], "ripple": false}),
            Actor::system(),
            None,
        )
        .unwrap();
    store.save().unwrap();

    // Verify candidate ordering places timeline-referenced asset before alphabetically earlier unused asset.
    let ordered: Vec<String> = super::source_verdicts_open::collect_open_verdict_candidates(&store)
        .into_iter()
        .map(|c| c.asset_id)
        .collect();
    assert_eq!(ordered[0], "z_timeline");
    assert_eq!(ordered[1], "a_unused");

    // Pause the background worker right before checking `a_unused`, check it on demand, then resume.
    let state = AppState::new();
    state
        .source_verdicts
        .age_test_ctime_to(&unused_file, nanos_for_test(old));
    state
        .source_verdicts
        .age_test_ctime_to(&timeline_file, nanos_for_test(old));
    let (reached, resume) = state
        .source_verdicts
        .install_open_pass_gate("a_unused".into());
    let opened = dispatch(
        &state,
        "project.open",
        json!({"path": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(opened.ok, "{:?}", opened.error);

    tokio::time::timeout(std::time::Duration::from_secs(5), reached.notified())
        .await
        .expect("open pass must reach timeline asset first and pause before unused asset");
    assert_eq!(state.source_verdicts.hash_reads(), 1);

    // On-demand check of `a_unused` before the pass reaches it:
    verified_asset_info(&state, "a_unused").await.unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), 2);

    // Release the background pass and wait for completion.
    {
        let (lock, condvar) = &*resume;
        let mut go = lock.lock().unwrap();
        *go = true;
        condvar.notify_all();
    }
    state.source_verdicts.wait_for_open_pass().await;

    // Total unique files = 2 (`timeline.mp4` shared by z_timeline + z_duplicate, and `unused.mp4`).
    // Background pass must skip both `a_unused` (checked on demand) and `z_duplicate` (same file).
    assert_eq!(state.source_verdicts.hash_reads(), 2);
}

#[tokio::test]
async fn inspect_cached_reports_not_checked_before_and_during_first_open_and_unchanged_after() {
    let root = tempfile::tempdir().unwrap();
    let timeline_file = root.path().join("timeline.mp4");
    let unused_file = root.path().join("unused.mp4");
    let uncheckable_file = root.path().join("uncheckable.mp4");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    for (p, bytes) in [
        (&timeline_file, b"timeline-bytes" as &[u8]),
        (&unused_file, b"unused-bytes"),
        (&uncheckable_file, b"uncheckable-bytes"),
    ] {
        fs::write(p, bytes).unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    let mut store = ProjectStore::create(root.path(), "first-open", None).unwrap();
    let project_dir = store.dir.clone();
    for (id, path, hash) in [
        (
            "a_timeline",
            &timeline_file,
            cut_core::hash_file(&timeline_file).unwrap(),
        ),
        (
            "b_unused",
            &unused_file,
            cut_core::hash_file(&unused_file).unwrap(),
        ),
        ("c_no_hash", &uncheckable_file, String::new()),
    ] {
        store
            .record_import_with(
                Some(id.into()),
                Asset {
                    full_file_digest: None,
                    path: path.to_string_lossy().into_owned(),
                    hash,
                    probe: Some(json!({"kind": "video", "duration_ms": 1000})),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
                json!({"proxy": false}),
            )
            .unwrap();
    }
    store
        .apply(
            "edit.insert",
            json!({"asset": "a_timeline", "track": "v1", "at_ms": 0, "src_range_ms": [0, 100], "ripple": false}),
            Actor::system(),
            None,
        )
        .unwrap();
    store.save().unwrap();

    // 1) Before open pass starts: healthy files are NotChecked with own cause and no suggested_action;
    //    unusable record is UnverifiedRecord with a suggested_action.
    let pre_state = AppState::new();
    let pre_store = ProjectStore::open(&project_dir).unwrap();
    let prepared =
        super::source_verdicts_open::prepare_open_source_verdicts(&pre_state, &pre_store).await;
    *pre_state.project.write().await = Some(pre_store);

    let pre_tl = super::verified_asset::inspect_asset_verdict_cached(&pre_state, "a_timeline")
        .await
        .unwrap();
    assert_eq!(pre_tl.kind, super::source_verdicts::VerdictKind::NotChecked);
    assert!(
        pre_tl
            .cause
            .as_deref()
            .is_some_and(|c| c.contains("not been checked on this computer yet")),
        "{pre_tl:?}"
    );
    assert_eq!(pre_tl.suggested_action, None);

    let pre_bad = super::verified_asset::inspect_asset_verdict_cached(&pre_state, "c_no_hash")
        .await
        .unwrap();
    assert_eq!(
        pre_bad.kind,
        super::source_verdicts::VerdictKind::UnverifiedRecord
    );
    assert!(pre_bad.suggested_action.is_some());
    drop(prepared);

    // 2) During first open: pause background worker before `b_unused`, after `a_timeline` was checked.
    let open_state = AppState::new();
    open_state
        .source_verdicts
        .age_test_ctime_to(&timeline_file, nanos_for_test(old));
    open_state
        .source_verdicts
        .age_test_ctime_to(&unused_file, nanos_for_test(old));
    let (reached, resume) = open_state
        .source_verdicts
        .install_open_pass_gate("b_unused".into());
    let opened = dispatch(
        &open_state,
        "project.open",
        json!({"path": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(opened.ok, "{:?}", opened.error);
    tokio::time::timeout(std::time::Duration::from_secs(5), reached.notified())
        .await
        .expect("open pass should reach b_unused gate");

    let mid_tl = super::verified_asset::inspect_asset_verdict_cached(&open_state, "a_timeline")
        .await
        .unwrap();
    assert_eq!(mid_tl.kind, super::source_verdicts::VerdictKind::Unchanged);
    assert_eq!(mid_tl.cause, None);
    assert_eq!(mid_tl.suggested_action, None);

    let mid_unused = super::verified_asset::inspect_asset_verdict_cached(&open_state, "b_unused")
        .await
        .unwrap();
    assert_eq!(
        mid_unused.kind,
        super::source_verdicts::VerdictKind::NotChecked
    );
    assert!(
        mid_unused
            .cause
            .as_deref()
            .is_some_and(|c| c.contains("not been checked on this computer yet")),
        "{mid_unused:?}"
    );
    assert_eq!(mid_unused.suggested_action, None);

    let mid_bad = super::verified_asset::inspect_asset_verdict_cached(&open_state, "c_no_hash")
        .await
        .unwrap();
    assert_eq!(
        mid_bad.kind,
        super::source_verdicts::VerdictKind::UnverifiedRecord
    );

    // 3) After first open completes: both healthy files are Unchanged.
    {
        let (lock, cv) = &*resume;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    open_state.source_verdicts.wait_for_open_pass().await;

    let post_unused = super::verified_asset::inspect_asset_verdict_cached(&open_state, "b_unused")
        .await
        .unwrap();
    assert_eq!(
        post_unused.kind,
        super::source_verdicts::VerdictKind::Unchanged
    );
    assert_eq!(post_unused.cause, None);
    assert_eq!(post_unused.suggested_action, None);
}
