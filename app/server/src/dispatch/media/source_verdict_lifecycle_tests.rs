use super::*;
use crate::dispatch::dispatch;
use cut_core::Actor;
use serde_json::json;
use std::fs;

fn nanos_for_test(time: std::time::SystemTime) -> i128 {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
        Err(err) => -(i128::try_from(err.duration().as_nanos()).unwrap_or(i128::MAX)),
    }
}

#[tokio::test]
async fn media_import_and_relink_keep_verdict_current_and_project_switch_clears() {
    let root = tempfile::tempdir().unwrap();
    let proj_a = root.path().join("proj-a.cutproj");
    let proj_b = root.path().join("proj-b.cutproj");
    let media_path = root.path().join("sample.mp4");
    fs::write(
        &media_path,
        include_bytes!("../../../assets/first-edit-sample.mp4"),
    )
    .unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(old)
        .unwrap();

    let state = AppState::new();
    state
        .source_verdicts
        .age_test_ctime_to(&media_path, nanos_for_test(old));
    let created_a = dispatch(
        &state,
        "project.create",
        json!({"name": "proj-a", "dir": proj_a}),
        Actor::system(),
    )
    .await;
    assert!(created_a.ok, "{:?}", created_a.error);

    let imported = dispatch(
        &state,
        "media.import",
        json!({"path": media_path, "proxy": false}),
        Actor::system(),
    )
    .await;
    assert!(imported.ok, "{:?}", imported.error);
    let asset_id = imported.result.unwrap()["asset_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Wait for import chain jobs so project switch/relink don't race test assertions.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while state.jobs.list().iter().any(|j| {
        matches!(
            j.state,
            crate::jobs::JobState::Queued | crate::jobs::JobState::Running
        )
    }) {
        assert!(std::time::Instant::now() < deadline, "import job timed out");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // media.import already recorded Unchanged: verified_asset_info costs 0 full reads.
    assert_eq!(state.source_verdicts.hash_reads(), 0);
    verified_asset_info(&state, &asset_id).await.unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), 0);

    // Replace the file on disk (valid mp4 bytes, different length/mtime so probe succeeds on relink).
    let replacement = root.path().join("replacement.mp4");
    let mut updated_bytes = include_bytes!("../../../assets/first-edit-sample.mp4").to_vec();
    updated_bytes.extend_from_slice(&[0u8; 64]);
    fs::write(&replacement, &updated_bytes).unwrap();
    let later = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    fs::write(&media_path, &updated_bytes).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(later)
        .unwrap();
    state
        .source_verdicts
        .age_test_ctime_to(&media_path, nanos_for_test(later));

    let err = verified_asset_info(&state, &asset_id).await.unwrap_err();
    assert_eq!(err.code, error_codes::CONFLICT);
    assert_eq!(state.source_verdicts.hash_reads(), 1);

    // media.relink ("Use the new file" at the same path) updates the verdict immediately.
    let relink_ctime = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
    state
        .source_verdicts
        .age_test_ctime_to(&media_path, nanos_for_test(relink_ctime));
    let relinked = dispatch(
        &state,
        "media.relink",
        json!({"asset": asset_id, "path": media_path}),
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
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let (_, relinked_hash) = verified_asset_info(&state, &asset_id).await.unwrap();
    assert_eq!(relinked_hash, cut_core::hash_file(&media_path).unwrap());
    assert_eq!(
        state.source_verdicts.hash_reads(),
        1,
        "media.relink remembers the new file stat so verified_asset_info costs 0 extra reads"
    );
    assert!(state.source_verdicts.entry_count() >= 1);

    // Switching projects clears the in-memory table (`activate_project_locked`).
    let created_b = dispatch(
        &state,
        "project.create",
        json!({"name": "proj-b", "dir": proj_b}),
        Actor::system(),
    )
    .await;
    assert!(created_b.ok, "{:?}", created_b.error);
    assert_eq!(state.source_verdicts.entry_count(), 0);

    // Reopening project A (still warm) and then closing clears the table too.
    let opened_a = dispatch(
        &state,
        "project.open",
        json!({"path": proj_a}),
        Actor::system(),
    )
    .await;
    assert!(opened_a.ok, "{:?}", opened_a.error);
    verified_asset_info(&state, &asset_id).await.unwrap();
    assert!(state.source_verdicts.entry_count() >= 1);

    let closed = dispatch(&state, "project.close", json!({}), Actor::system()).await;
    assert!(closed.ok, "{:?}", closed.error);
    assert_eq!(state.source_verdicts.entry_count(), 0);
}

#[tokio::test]
async fn media_relink_apply_clears_stale_missing_or_changed_verdicts() {
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("bulk.cutproj");
    let recovery_dir = root.path().join("recovery");
    fs::create_dir_all(&recovery_dir).unwrap();
    let original = root.path().join("clip.mp4");
    fs::write(
        &original,
        include_bytes!("../../../assets/first-edit-sample.mp4"),
    )
    .unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    fs::OpenOptions::new()
        .write(true)
        .open(&original)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let moved = recovery_dir.join("clip.mp4");
    fs::copy(&original, &moved).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&moved)
        .unwrap()
        .set_modified(old)
        .unwrap();

    let state = AppState::new();
    state
        .source_verdicts
        .age_test_ctime_to(&original, nanos_for_test(old));
    state
        .source_verdicts
        .age_test_ctime_to(&moved, nanos_for_test(old));
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "bulk", "dir": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    let imported = dispatch(
        &state,
        "media.import",
        json!({"path": original, "proxy": false}),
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
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    // Delete original so asset becomes Missing in source_verdicts.
    fs::remove_file(&original).unwrap();
    let err = verified_asset_info(&state, &asset_id).await.unwrap_err();
    assert_eq!(err.code, error_codes::CONFLICT);
    assert_eq!(
        state
            .source_verdicts
            .get_by_asset_id(&asset_id)
            .unwrap()
            .1
            .kind,
        super::source_verdicts::VerdictKind::Missing
    );

    // Bulk relink to recovery/clip.mp4 drops the stale Missing verdict.
    let preview = dispatch(
        &state,
        "media.relink_preview",
        json!({"root": recovery_dir}),
        Actor::system(),
    )
    .await;
    assert!(preview.ok, "{:?}", preview.error);
    let preview_val = preview.result.unwrap();
    let plan_hash = preview_val["plan_hash"].as_str().unwrap().to_string();
    let expected_revision = preview_val["project_revision"]
        .as_str()
        .unwrap()
        .to_string();

    let applied = dispatch(
        &state,
        "media.relink_apply",
        json!({
            "root": recovery_dir,
            "plan_hash": plan_hash,
            "accept": [asset_id],
            "request_id": "req-relink-1",
            "expected_revision": expected_revision,
        }),
        Actor::system(),
    )
    .await;
    assert!(applied.ok, "{:?}", applied.error);
    assert!(
        state.source_verdicts.get_by_asset_id(&asset_id).is_none(),
        "media.relink_apply must clear stale verdicts for relinked assets"
    );

    let (resolved, _) = verified_asset_info(&state, &asset_id).await.unwrap();
    assert_eq!(resolved, moved.canonicalize().unwrap());
}
