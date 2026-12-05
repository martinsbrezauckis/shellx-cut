use super::source_verdicts::{
    install_before_io_lock_hook, windows_plain_path, MemoryVerdict, VerdictKey, VerdictKind,
};
use super::verified_asset::{remember_if_stable, verified_asset_info};
use crate::dispatch::dispatch;
use crate::state::AppState;
use cut_core::{Actor, Asset, ProjectStore};
use cut_media::source_verdict::{load_project_index, LocalSourceVerdict, LocalVerdictKind};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

#[test]
fn handcrafted_windows_verbatim_and_plain_project_paths() {
    assert_eq!(
        windows_plain_path(r"\\?\C:\Projects\film.cutproj"),
        windows_plain_path(r"C:\Projects\film.cutproj")
    );
    assert_eq!(
        windows_plain_path(r"\\?\UNC\server\share\film.cutproj"),
        windows_plain_path(r"\\server\share\film.cutproj")
    );
    assert_ne!(
        windows_plain_path(r"C:\Projects\film.cutproj"),
        windows_plain_path(r"C:\Projects\other.cutproj")
    );
    // Do not fold case on case-sensitive Windows directories.
    assert_ne!(
        windows_plain_path(r"C:\Projects\film.cutproj"),
        windows_plain_path(r"C:\Projects\Film.cutproj")
    );
    // Win32 strips trailing dots and spaces, and resolves device names;
    // the corresponding verbatim paths can name different directories.
    for (verbatim, plain) in [
        (r"\\?\C:\Projects\film.", r"C:\Projects\film."),
        (r"\\?\C:\Projects\film ", r"C:\Projects\film "),
        (r"\\?\C:\Projects\CON", r"C:\Projects\CON"),
        (r"\\?\C:\Projects\NUL.txt", r"C:\Projects\NUL.txt"),
        (r"\\?\C:\Projects\COM1", r"C:\Projects\COM1"),
        (r"\\?\C:\Projects\LPT9", r"C:\Projects\LPT9"),
        (r"\\?\C:\Projects\café", r"C:\Projects\café"),
    ] {
        assert_ne!(windows_plain_path(verbatim), windows_plain_path(plain));
    }
    let long_plain = format!(r"C:\Projects\{}", "a".repeat(240));
    let long_verbatim = format!(r"\\?\{long_plain}");
    assert_ne!(
        windows_plain_path(&long_verbatim),
        windows_plain_path(&long_plain)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switch_and_new_project_mutation_preserve_the_verdict() {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("a.cutproj");
    let b = root.path().join("b.cutproj");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let file_a = a.join("a.mp4");
    let file_b = b.join("b.mp4");
    fs::write(&file_a, b"old project").unwrap();
    fs::write(&file_b, b"new project").unwrap();
    let file_a = file_a.canonicalize().unwrap();
    let file_b = file_b.canonicalize().unwrap();
    let hash_a = cut_core::hash_file(&file_a).unwrap();
    let hash_b = cut_core::hash_file(&file_b).unwrap();
    let state = AppState::new();
    let verdicts = &state.source_verdicts;
    verdicts.switch_project_async(&a).await;
    let record = |dir: &Path, id: &str, file: &Path, hash: &str| {
        let stat = verdicts.capture_regular_file_stat(file).unwrap();
        verdicts.record_entry(
            dir,
            Some(VerdictKey {
                asset_id: id.into(),
                recorded_path: file.display().to_string(),
                recorded_hash: hash.into(),
            }),
            hash,
            MemoryVerdict {
                kind: VerdictKind::Unchanged,
                stat: Some(stat),
                canonical_path: Some(file.to_path_buf()),
            },
            Some((
                file.to_path_buf(),
                LocalSourceVerdict {
                    stat,
                    verdict: LocalVerdictKind::Unchanged,
                },
            )),
            false,
        );
    };
    record(&a, "old", &file_a, &hash_a);

    // Pause the switch after it has removed A but before it loads B.
    let switch_reached = Arc::new(tokio::sync::Notify::new());
    let signal = switch_reached.clone();
    let (resume_switch, switch_gate) = std::sync::mpsc::channel();
    verdicts.install_before_write_hook(Box::new(move || {
        signal.notify_one();
        let _ = switch_gate.recv();
    }));
    let worker_reached = Arc::new(tokio::sync::Notify::new());
    let signal = worker_reached.clone();
    let (resume_worker, worker_gate) = std::sync::mpsc::channel();
    verdicts.install_inactive_record_hook(Box::new(move || {
        signal.notify_one();
        let _ = worker_gate.recv();
    }));
    let switching = {
        let state = state.clone();
        let b = b.clone();
        tokio::spawn(async move { state.source_verdicts.switch_project_async(&b).await })
    };
    tokio::time::timeout(Duration::from_secs(20), switch_reached.notified())
        .await
        .unwrap();
    record(&b, "new", &file_b, &hash_b);
    tokio::time::timeout(Duration::from_secs(20), worker_reached.notified())
        .await
        .unwrap();
    resume_switch.send(()).unwrap();
    switching.await.unwrap();
    resume_worker.send(()).unwrap();
    verdicts.flush_async().await;
    assert!(
        verdicts.get_by_asset_id("old").is_none(),
        "old project leaked into new project"
    );
    assert!(
        verdicts.get_by_asset_id("new").is_some(),
        "new project mutation was lost during switch"
    );
    assert!(load_project_index(&b).get(&file_b, &hash_b).is_some());
    assert!(load_project_index(&a).get(&file_b, &hash_b).is_none());

    // Invalidate B after a switch away has cleared its in-memory table.
    record(&b, "new", &file_b, &hash_b);
    let switch_reached = Arc::new(tokio::sync::Notify::new());
    let signal = switch_reached.clone();
    let (resume_switch, switch_gate) = std::sync::mpsc::channel();
    verdicts.install_before_write_hook(Box::new(move || {
        signal.notify_one();
        let _ = switch_gate.recv();
    }));
    let worker_reached = Arc::new(tokio::sync::Notify::new());
    let signal = worker_reached.clone();
    let (resume_worker, worker_gate) = std::sync::mpsc::channel();
    verdicts.install_inactive_forget_hook(Box::new(move || {
        signal.notify_one();
        let _ = worker_gate.recv();
    }));
    let switching = {
        let state = state.clone();
        let a = a.clone();
        tokio::spawn(async move { state.source_verdicts.switch_project_async(&a).await })
    };
    tokio::time::timeout(Duration::from_secs(20), switch_reached.notified())
        .await
        .unwrap();
    verdicts.forget_asset_ids(&b, &["new"]);
    tokio::time::timeout(Duration::from_secs(20), worker_reached.notified())
        .await
        .unwrap();
    resume_switch.send(()).unwrap();
    switching.await.unwrap();
    resume_worker.send(()).unwrap();
    verdicts.flush_async().await;
    assert!(
        load_project_index(&b).get(&file_b, &hash_b).is_none(),
        "outgoing project invalidation was lost"
    );
    assert!(
        load_project_index(&a).get(&file_a, &hash_a).is_some(),
        "other project was invalidated"
    );

    // A nonpersistent record arriving during close must survive in B's index,
    // without becoming an in-memory verdict for the closed project.
    record(&a, "old", &file_a, &hash_a);
    let close_reached = Arc::new(tokio::sync::Notify::new());
    let signal = close_reached.clone();
    let (resume_close, close_gate) = std::sync::mpsc::channel();
    verdicts.install_before_write_hook(Box::new(move || {
        signal.notify_one();
        let _ = close_gate.recv();
    }));
    let worker_reached = Arc::new(tokio::sync::Notify::new());
    let signal = worker_reached.clone();
    let (resume_worker, worker_gate) = std::sync::mpsc::channel();
    verdicts.install_inactive_record_hook(Box::new(move || {
        signal.notify_one();
        let _ = worker_gate.recv();
    }));
    let closing = {
        let state = state.clone();
        tokio::spawn(async move { state.source_verdicts.flush_and_clear_async().await })
    };
    tokio::time::timeout(Duration::from_secs(20), close_reached.notified())
        .await
        .unwrap();
    record(&b, "new", &file_b, &hash_b);
    tokio::time::timeout(Duration::from_secs(20), worker_reached.notified())
        .await
        .unwrap();
    resume_close.send(()).unwrap();
    closing.await.unwrap();
    resume_worker.send(()).unwrap();
    verdicts.flush_async().await;
    assert!(verdicts.get_by_asset_id("new").is_none());
    assert!(
        load_project_index(&b).get(&file_b, &hash_b).is_some(),
        "mutation during close was lost"
    );
    assert!(load_project_index(&a).get(&file_b, &hash_b).is_none());
    verdicts.record_entry(
        &b,
        Some(VerdictKey {
            asset_id: "missing".into(),
            recorded_path: "missing.mp4".into(),
            recorded_hash: hash_b.clone(),
        }),
        &hash_b,
        MemoryVerdict {
            kind: VerdictKind::Missing,
            stat: None,
            canonical_path: None,
        },
        None,
        false,
    );
    verdicts.switch_project_async(&b).await;
    assert!(verdicts.get_by_asset_id("new").is_some());
    assert_eq!(
        verdicts.get_by_asset_id("missing").unwrap().1.kind,
        VerdictKind::Missing
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn flush_keeps_mutation_admitted_during_write() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("flush.cutproj");
    fs::create_dir_all(&project).unwrap();
    let state = AppState::new();
    let verdicts = &state.source_verdicts;
    verdicts.switch_project_async(&project).await;
    let file_a = project.join("a.mp4");
    let file_b = project.join("b.mp4");
    fs::write(&file_a, b"first").unwrap();
    fs::write(&file_b, b"second").unwrap();
    let file_a = file_a.canonicalize().unwrap();
    let file_b = file_b.canonicalize().unwrap();
    let hash_a = cut_core::hash_file(&file_a).unwrap();
    let hash_b = cut_core::hash_file(&file_b).unwrap();
    let record = |id: &str, file: &Path, hash: &str| {
        let stat = verdicts.capture_regular_file_stat(file).unwrap();
        verdicts.record_entry(
            &project,
            Some(VerdictKey {
                asset_id: id.into(),
                recorded_path: file.display().to_string(),
                recorded_hash: hash.into(),
            }),
            hash,
            MemoryVerdict {
                kind: VerdictKind::Unchanged,
                stat: Some(stat),
                canonical_path: Some(file.to_path_buf()),
            },
            Some((
                file.to_path_buf(),
                LocalSourceVerdict {
                    stat,
                    verdict: LocalVerdictKind::Unchanged,
                },
            )),
            false,
        );
    };
    record("a", &file_a, &hash_a);
    let reached = Arc::new(tokio::sync::Notify::new());
    let signal = reached.clone();
    let (resume, gate) = std::sync::mpsc::channel();
    verdicts.install_before_write_hook(Box::new(move || {
        signal.notify_one();
        let _ = gate.recv();
    }));
    let flushing = {
        let state = state.clone();
        tokio::spawn(async move { state.source_verdicts.flush_async().await })
    };
    tokio::time::timeout(Duration::from_secs(20), reached.notified())
        .await
        .unwrap();
    record("b", &file_b, &hash_b);
    resume.send(()).unwrap();
    flushing.await.unwrap();
    let index = load_project_index(&project);
    assert!(index.get(&file_a, &hash_a).is_some());
    assert!(
        index.get(&file_b, &hash_b).is_some(),
        "flush lost the concurrent mutation"
    );
}

fn nanos_for_test(time: SystemTime) -> i128 {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
        Err(err) => -(i128::try_from(err.duration().as_nanos()).unwrap_or(i128::MAX)),
    }
}

fn write_old_file(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    let old = SystemTime::now() - Duration::from_secs(60);
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(old)
        .unwrap();
}

fn create_project_with_files(
    root: &Path,
    count: usize,
) -> (PathBuf, Vec<(String, PathBuf, String)>) {
    let media_dir = root.join("media");
    fs::create_dir_all(&media_dir).unwrap();
    let mut store = ProjectStore::create(root, "batch", None).unwrap();
    let project_dir = store.dir.clone();
    let mut items = Vec::with_capacity(count);
    for i in 0..count {
        let p = media_dir.join(format!("clip-{i:03}.mp4"));
        write_old_file(&p, format!("fixture-bytes-{i:04}").as_bytes());
        let hash = cut_core::hash_file(&p).unwrap();
        let asset_id = format!("a{i:03}");
        store
            .record_import_with(
                Some(asset_id.clone()),
                Asset {
                    full_file_digest: None,
                    path: p.to_string_lossy().into_owned(),
                    hash: hash.clone(),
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
        items.push((asset_id, p, hash));
    }
    store.save().unwrap();
    (project_dir, items)
}

#[cfg(unix)]
#[tokio::test]
async fn async_linked_project_records_are_flushed_with_the_active_index() {
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("alias.cutproj");
    let alias = root.path().join("linked-project");
    let state = AppState::new();
    assert!(
        dispatch(
            &state,
            "project.create",
            json!({"name": "alias", "dir": project_dir}),
            Actor::system()
        )
        .await
        .ok
    );
    std::os::unix::fs::symlink(&project_dir, &alias).unwrap();
    let file = root.path().join("clip.mp4");
    write_old_file(&file, b"alias-record");
    let canonical = file.canonicalize().unwrap();
    let hash = cut_core::hash_file(&canonical).unwrap();
    let stat = state
        .source_verdicts
        .capture_regular_file_stat(&canonical)
        .unwrap();
    state.source_verdicts.force_recent_save_for_test();
    state.source_verdicts.record_entry(
        &alias,
        Some(VerdictKey {
            asset_id: "a1".into(),
            recorded_path: canonical.display().to_string(),
            recorded_hash: hash.clone(),
        }),
        &hash,
        MemoryVerdict {
            kind: VerdictKind::Unchanged,
            stat: Some(stat),
            canonical_path: Some(canonical.clone()),
        },
        Some((
            canonical.clone(),
            LocalSourceVerdict {
                stat,
                verdict: LocalVerdictKind::Unchanged,
            },
        )),
        false,
    );
    state.source_verdicts.flush_async().await;
    assert!(state.source_verdicts.get_by_asset_id("a1").is_some());
    assert!(load_project_index(&project_dir)
        .get(&canonical, &hash)
        .is_some());
    state.source_verdicts.forget_asset_ids(&alias, &["a1"]);
    state.source_verdicts.flush_async().await;
    assert!(state.source_verdicts.get_by_asset_id("a1").is_none());
    assert!(load_project_index(&project_dir)
        .get(&canonical, &hash)
        .is_none());
    state.source_verdicts.remember_unchanged(
        &alias,
        "a1",
        &canonical.display().to_string(),
        &canonical,
        &hash,
        stat,
    );
    state.source_verdicts.flush_and_clear_async().await;
    assert!(
        load_project_index(&project_dir)
            .get(&canonical, &hash)
            .is_some(),
        "a pending active verdict through a symlink must be flushed"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn failed_project_alias_worker_drops_cached_verdicts() {
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("worker.cutproj");
    let alias = root.path().join("linked-worker");
    let state = AppState::new();
    assert!(
        dispatch(
            &state,
            "project.create",
            json!({"name": "worker", "dir": project_dir}),
            Actor::system()
        )
        .await
        .ok
    );
    let active = { state.project.read().await.as_ref().unwrap().dir.clone() };
    std::os::unix::fs::symlink(&project_dir, &alias).unwrap();
    let file = root.path().join("clip.mp4");
    write_old_file(&file, b"worker-failure");
    let canonical = file.canonicalize().unwrap();
    let hash = cut_core::hash_file(&canonical).unwrap();
    let stat = state
        .source_verdicts
        .capture_regular_file_stat(&canonical)
        .unwrap();
    state.source_verdicts.force_recent_save_for_test();
    state.source_verdicts.remember_unchanged(
        &active,
        "a1",
        &canonical.display().to_string(),
        &canonical,
        &hash,
        stat,
    );
    assert!(state.source_verdicts.get_by_asset_id("a1").is_some());
    state.source_verdicts.flush_async().await;
    assert!(load_project_index(&project_dir)
        .get(&canonical, &hash)
        .is_some());
    state.source_verdicts.fail_next_path_worker_for_test();
    state.source_verdicts.forget_asset_ids(&alias, &["a1"]);
    assert!(
        state.source_verdicts.get_by_asset_id("a1").is_none(),
        "failed invalidation must not keep the old in-memory verdict"
    );
    state.source_verdicts.flush_async().await;
    assert!(load_project_index(&project_dir)
        .get(&canonical, &hash)
        .is_none());
}

#[tokio::test]
async fn five_hundred_on_demand_checks_coalesce_saves_off_runtime_thread() {
    let root = tempfile::tempdir().unwrap();
    let (project_dir, _) = create_project_with_files(root.path(), 500);
    let runtime_thread = std::thread::current().id();

    let old_ctime = nanos_for_test(SystemTime::now() - Duration::from_secs(60));
    let state = AppState::new();
    for i in 0..500usize {
        let p = root.path().join("media").join(format!("clip-{i:03}.mp4"));
        state.source_verdicts.age_test_ctime_to(&p, old_ctime);
    }
    {
        let store = ProjectStore::open(&project_dir).unwrap();
        let _ = state.source_verdicts.switch_project_async(&store.dir).await;
        *state.project.write().await = Some(store);
    }

    for i in 0..500usize {
        verified_asset_info(&state, &format!("a{i:03}"))
            .await
            .unwrap();
    }
    assert_eq!(state.source_verdicts.hash_reads(), 500);
    state.source_verdicts.flush_and_clear_async().await;

    let saves = state.source_verdicts.save_count();
    assert!(
        (1..=6).contains(&saves),
        "500 on-demand checks should coalesce into a small number of saves (<= 6), got {saves}"
    );
    let records = state.source_verdicts.save_records();
    assert!(!records.is_empty());
    assert!(
        records.iter().all(|r| r.thread_id != runtime_thread),
        "no save may run on the async runtime thread: {records:?}"
    );

    // Reopen on a fresh AppState: all 500 verdicts are on disk (0 hash reads).
    let warm = AppState::new();
    for i in 0..500usize {
        let p = root.path().join("media").join(format!("clip-{i:03}.mp4"));
        warm.source_verdicts.age_test_ctime_to(&p, old_ctime);
    }
    let opened = dispatch(
        &warm,
        "project.open",
        json!({"path": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(opened.ok, "{:?}", opened.error);
    warm.source_verdicts.wait_for_open_pass().await;
    assert_eq!(warm.source_verdicts.hash_reads(), 0);
}

#[tokio::test]
async fn five_hundred_imports_coalesce_saves_off_runtime_thread() {
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("imports.cutproj");
    let media_dir = root.path().join("media");
    fs::create_dir_all(&media_dir).unwrap();
    let runtime_thread = std::thread::current().id();

    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "imports", "dir": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    let mut prepared = Vec::with_capacity(500);
    let old_ctime = nanos_for_test(SystemTime::now() - Duration::from_secs(60));
    for i in 0..500usize {
        let p = media_dir.join(format!("imp-{i:03}.mp4"));
        write_old_file(&p, format!("import-bytes-{i:04}").as_bytes());
        let canonical = p.canonicalize().unwrap();
        state
            .source_verdicts
            .age_test_ctime_to(&canonical, old_ctime);
        let stat = state.source_verdicts.capture_regular_file_stat(&canonical);
        let hash = cut_core::hash_file(&canonical).unwrap();
        prepared.push((format!("i{i:03}"), canonical, hash, stat));
    }

    // Call remember_if_stable (the media_import_admitted hook) directly on the async runtime thread.
    for (id, canonical, hash, stat) in &prepared {
        remember_if_stable(&state, &project_dir, id, canonical, hash, *stat, *stat);
    }

    let closed = dispatch(&state, "project.close", json!({}), Actor::system()).await;
    assert!(closed.ok, "{:?}", closed.error);

    let saves = state.source_verdicts.save_count();
    assert!(
        (1..=6).contains(&saves),
        "500 imports should coalesce into a small number of saves (<= 6), got {saves}"
    );
    let records = state.source_verdicts.save_records();
    assert!(
        records.iter().all(|r| r.thread_id != runtime_thread),
        "no save may run on the async runtime thread: {records:?}"
    );

    // Every imported entry is present in the persisted index on disk.
    let loaded = load_project_index(&project_dir);
    assert_eq!(loaded.len(), 500);
    for (_, canonical, hash, _) in &prepared {
        assert!(loaded.get(canonical, hash).is_some());
    }
}

#[tokio::test]
async fn pending_changes_are_saved_on_switch_close_and_shutdown_and_real_verbs_stay_off_runtime() {
    let root = tempfile::tempdir().unwrap();
    let proj_a = root.path().join("proj-a.cutproj");
    let proj_b = root.path().join("proj-b.cutproj");
    let runtime_thread = std::thread::current().id();

    let clip1 = root.path().join("clip1.mp4");
    let clip2 = root.path().join("clip2.mp4");
    let clip3 = root.path().join("clip3.mp4");
    let sample = include_bytes!("../../../assets/first-edit-sample.mp4");
    write_old_file(&clip1, sample);
    write_old_file(&clip2, b"clip-two-bytes");
    write_old_file(&clip3, b"clip-three-bytes");

    let old_ctime = nanos_for_test(SystemTime::now() - Duration::from_secs(60));
    let state = AppState::new();
    for p in [&clip1, &clip2, &clip3] {
        state.source_verdicts.age_test_ctime_to(p, old_ctime);
    }
    assert!(
        dispatch(
            &state,
            "project.create",
            json!({"name": "proj-a", "dir": proj_a}),
            Actor::system(),
        )
        .await
        .ok
    );

    // Real media.import + media.relink + media.remove must never save on the runtime thread.
    let imported = dispatch(
        &state,
        "media.import",
        json!({"path": clip1, "proxy": false}),
        Actor::system(),
    )
    .await;
    assert!(imported.ok, "{:?}", imported.error);
    let asset_id = imported.result.unwrap()["asset_id"]
        .as_str()
        .unwrap()
        .to_string();
    while state.jobs.list().iter().any(|j| {
        matches!(
            j.state,
            crate::jobs::JobState::Queued | crate::jobs::JobState::Running
        )
    }) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let relink_copy = root.path().join("clip1-relinked.mp4");
    write_old_file(&relink_copy, sample);
    state
        .source_verdicts
        .age_test_ctime_to(&relink_copy, old_ctime);
    let relinked = dispatch(
        &state,
        "media.relink",
        json!({"asset": asset_id, "path": relink_copy}),
        Actor::system(),
    )
    .await;
    assert!(relinked.ok, "{:?}", relinked.error);
    while state.jobs.list().iter().any(|j| {
        matches!(
            j.state,
            crate::jobs::JobState::Queued | crate::jobs::JobState::Running
        )
    }) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Put the background saver into its 1s cooldown, then record clip2 and immediately switch to proj_b.
    state.source_verdicts.force_recent_save_for_test();
    let can2 = clip2.canonicalize().unwrap();
    let stat2 = state.source_verdicts.capture_regular_file_stat(&can2);
    let hash2 = cut_core::hash_file(&can2).unwrap();
    remember_if_stable(&state, &proj_a, "c2", &can2, &hash2, stat2, stat2);

    assert!(
        dispatch(
            &state,
            "project.create",
            json!({"name": "proj-b", "dir": proj_b}),
            Actor::system(),
        )
        .await
        .ok
    );
    assert!(
        load_project_index(&proj_a).get(&can2, &hash2).is_some(),
        "pending change must be flushed on project switch"
    );

    // Now on proj_b, put into 1s cooldown, record clip3, and immediately close.
    state.source_verdicts.force_recent_save_for_test();
    let can3 = clip3.canonicalize().unwrap();
    let stat3 = state.source_verdicts.capture_regular_file_stat(&can3);
    let hash3 = cut_core::hash_file(&can3).unwrap();
    remember_if_stable(&state, &proj_b, "c3", &can3, &hash3, stat3, stat3);
    assert!(
        dispatch(&state, "project.close", json!({}), Actor::system())
            .await
            .ok
    );
    assert!(
        load_project_index(&proj_b).get(&can3, &hash3).is_some(),
        "pending change must be flushed on project.close"
    );

    // Reopen proj_a, put into 1s cooldown, remove asset_id via media.remove (dirty forget), then flush_async (shutdown path).
    assert!(
        dispatch(
            &state,
            "project.open",
            json!({"path": proj_a}),
            Actor::system(),
        )
        .await
        .ok
    );
    state.source_verdicts.wait_for_open_pass().await;
    assert!(
        dispatch(
            &state,
            "edit.ripple_delete",
            json!({"range_ms": [0, 100_000]}),
            Actor::system(),
        )
        .await
        .ok
    );
    state.source_verdicts.force_recent_save_for_test();
    let removed = dispatch(
        &state,
        "media.remove",
        json!({"asset": asset_id}),
        Actor::system(),
    )
    .await;
    assert!(removed.ok, "{:?}", removed.error);
    state.source_verdicts.flush_async().await;

    let can1 = relink_copy.canonicalize().unwrap();
    let hash1 = cut_core::hash_file(&can1).unwrap();
    assert!(
        load_project_index(&proj_a).get(&can1, &hash1).is_none(),
        "pending removal must be flushed on shutdown"
    );

    let records = state.source_verdicts.save_records();
    assert!(!records.is_empty());
    assert!(
        records.iter().all(|r| r.thread_id != runtime_thread),
        "no save may run on the async runtime thread: {records:?}"
    );
}

#[tokio::test]
async fn older_snapshot_can_never_overwrite_newer_state() {
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("race.cutproj");
    let state = AppState::new();
    assert!(
        dispatch(
            &state,
            "project.create",
            json!({"name": "race", "dir": project_dir}),
            Actor::system(),
        )
        .await
        .ok
    );

    let f1 = root.path().join("f1.mp4");
    let f2 = root.path().join("f2.mp4");
    write_old_file(&f1, b"file-one-bytes");
    write_old_file(&f2, b"file-two-bytes");
    let c1 = f1.canonicalize().unwrap();
    let c2 = f2.canonicalize().unwrap();
    let s1 = state
        .source_verdicts
        .capture_regular_file_stat(&c1)
        .unwrap();
    let s2 = state
        .source_verdicts
        .capture_regular_file_stat(&c2)
        .unwrap();
    let h1 = cut_core::hash_file(&c1).unwrap();
    let h2 = cut_core::hash_file(&c2).unwrap();

    // Put f1 into memory without saving yet (persist_now = false).
    state.source_verdicts.record_entry(
        &project_dir,
        Some(VerdictKey {
            asset_id: "a1".into(),
            recorded_path: c1.display().to_string(),
            recorded_hash: h1.clone(),
        }),
        &h1,
        MemoryVerdict {
            kind: VerdictKind::Unchanged,
            stat: Some(s1),
            canonical_path: Some(c1.clone()),
        },
        Some((
            c1.clone(),
            LocalSourceVerdict {
                stat: s1,
                verdict: LocalVerdictKind::Unchanged,
            },
        )),
        false,
    );

    // Pause Saver 1 right BEFORE acquiring io_lock.
    let reached = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let reached_c = reached.clone();
    let release_c = release.clone();
    install_before_io_lock_hook(Box::new(move || {
        {
            let (lock, cv) = &*reached_c;
            *lock.lock().unwrap() = true;
            cv.notify_all();
        }
        let (lock, cv) = &*release_c;
        let mut go = lock.lock().unwrap();
        while !*go {
            go = cv.wait(go).unwrap();
        }
    }));

    let verdicts_1 = state.source_verdicts.clone();
    let dir_1 = project_dir.clone();
    let saver_1 = tokio::task::spawn_blocking(move || {
        verdicts_1.flush_local_index(&dir_1);
    });

    // Wait until Saver 1 is paused before io_lock.
    {
        let (lock, cv) = &*reached;
        let mut hit = lock.lock().unwrap();
        while !*hit {
            hit = cv.wait(hit).unwrap();
        }
    }

    // While Saver 1 is paused, add f2 and flush Saver 2 ahead of Saver 1.
    state.source_verdicts.record_entry(
        &project_dir,
        Some(VerdictKey {
            asset_id: "a2".into(),
            recorded_path: c2.display().to_string(),
            recorded_hash: h2.clone(),
        }),
        &h2,
        MemoryVerdict {
            kind: VerdictKind::Unchanged,
            stat: Some(s2),
            canonical_path: Some(c2.clone()),
        },
        Some((
            c2.clone(),
            LocalSourceVerdict {
                stat: s2,
                verdict: LocalVerdictKind::Unchanged,
            },
        )),
        false,
    );
    let verdicts_2 = state.source_verdicts.clone();
    let dir_2 = project_dir.clone();
    tokio::task::spawn_blocking(move || {
        verdicts_2.flush_local_index(&dir_2);
    })
    .await
    .unwrap();

    // Release Saver 1: because Saver 1 takes its snapshot inside io_lock, it cannot overwrite f2.
    {
        let (lock, cv) = &*release;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    saver_1.await.unwrap();

    let on_disk = load_project_index(&project_dir);
    assert!(on_disk.get(&c1, &h1).is_some());
    assert!(
        on_disk.get(&c2, &h2).is_some(),
        "older paused saver must never overwrite newer f2 entry"
    );
}
