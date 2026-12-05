use super::*;
use crate::dispatch::dispatch;
use crate::state::AppState;
use cut_core::{error_codes, Actor};
use serde_json::json;

fn sample_mp4_bytes() -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/first-edit-sample.mp4"),
    )
    .expect("first-edit-sample.mp4 exists")
}

async fn create_test_project(root: &Path, name: &str) -> (AppState, PathBuf) {
    let dir = root.join(format!("{name}.cutproj"));
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": name, "dir": dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    (state, dir)
}

fn asset_record(path: &Path, hash: String) -> cut_core::Asset {
    cut_core::Asset {
        full_file_digest: None,
        path: path.display().to_string(),
        hash,
        probe: None,
        transcript: None,
        perception: None,
        proxy: None,
        filmstrip: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verify_scopes_refuses_forged_title_movie_before_decoding() {
    let root = tempfile::tempdir().unwrap();
    let (state, dir) = create_test_project(root.path(), "forged-title").await;
    let titles_dir = dir.join("titles");
    std::fs::create_dir_all(&titles_dir).unwrap();
    let title_path = titles_dir.join("title_x.mov");
    std::fs::write(&title_path, sample_mp4_bytes()).unwrap();
    let wrong_hash = format!("sha256:{}", "a".repeat(64));
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .project
            .assets
            .insert("t1".into(), asset_record(&title_path, wrong_hash));
        let v1 = store
            .project
            .tracks
            .iter_mut()
            .find(|t| t.kind == cut_core::TrackKind::Video)
            .unwrap();
        v1.clips.push(
            serde_json::from_value(json!({
                "id": "c1", "asset": "t1", "src_in_ms": 0, "src_out_ms": 1000
            }))
            .unwrap(),
        );
        store.save().unwrap();
    }

    let response = dispatch(
        &state,
        "verify.scopes",
        json!({"at_ms": 0}),
        Actor::system(),
    )
    .await;
    assert!(
        !response.ok,
        "forged titles/title_x.mov must be refused before decoding: {:?}",
        response.result
    );
    let err = response.error.expect("refusal error");
    assert_eq!(err.code, error_codes::CONFLICT, "{err:?}");
    assert!(
        err.message.contains("changed since it was added"),
        "{err:?}"
    );
    assert!(err.cause.contains("title_x.mov"), "{err:?}");
    assert!(
        err.suggested_action
            .as_deref()
            .is_some_and(|s| s.contains("media.relink")),
        "{err:?}"
    );
    assert!(
        !dir.join("exports/scopes/frame_0ms.jpg").exists(),
        "decoder must not write scope frame on admission failure"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verify_scopes_refuses_changed_replace_matte_background_before_decoding() {
    let root = tempfile::tempdir().unwrap();
    let (state, dir) = create_test_project(root.path(), "matte-bg").await;
    let subject = root.path().join("subject.mp4");
    let background = root.path().join("background.mp4");
    let sample = sample_mp4_bytes();
    std::fs::write(&subject, &sample).unwrap();
    std::fs::write(&background, &sample).unwrap();
    let subject_hash = cut_core::hash_file(&subject).unwrap();
    let old_bg_hash = cut_core::hash_file(&background).unwrap();
    let matte: cut_core::ClipMatte = serde_json::from_value(json!({
        "mode": "replace",
        "bg": {"type": "asset", "asset": "background"}
    }))
    .unwrap();
    let alpha_path = cut_core::matte_cache::alpha_path(&dir, &subject_hash, &matte).unwrap();
    std::fs::create_dir_all(alpha_path.parent().unwrap()).unwrap();
    std::fs::write(&alpha_path, &sample).unwrap();
    cut_media::cache_trust::remember(&alpha_path);

    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .project
            .assets
            .insert("subject".into(), asset_record(&subject, subject_hash));
        store
            .project
            .assets
            .insert("background".into(), asset_record(&background, old_bg_hash));
        let v1 = store
            .project
            .tracks
            .iter_mut()
            .find(|t| t.kind == cut_core::TrackKind::Video)
            .unwrap();
        v1.clips.push(
            serde_json::from_value(json!({
                "id": "c1",
                "asset": "subject",
                "src_in_ms": 0,
                "src_out_ms": 1000,
                "matte": matte
            }))
            .unwrap(),
        );
        store.save().unwrap();
    }

    let mut tampered = sample;
    tampered.extend_from_slice(b"tampered-matte-background");
    std::fs::write(&background, tampered).unwrap();

    let response = dispatch(
        &state,
        "verify.scopes",
        json!({"at_ms": 0}),
        Actor::system(),
    )
    .await;
    assert!(
        !response.ok,
        "changed replace-matte background must be refused before decoding: {:?}",
        response.result
    );
    let err = response.error.expect("refusal error");
    assert_eq!(err.code, error_codes::CONFLICT, "{err:?}");
    assert!(
        err.message.contains("changed since it was added"),
        "{err:?}"
    );
    assert!(err.cause.contains("background.mp4"), "{err:?}");
    assert!(
        err.suggested_action
            .as_deref()
            .is_some_and(|s| s.contains("media.relink")),
        "{err:?}"
    );
    assert!(
        !dir.join("exports/scopes/frame_0ms.jpg").exists(),
        "decoder must not write scope frame on admission failure"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verify_scopes_produces_scopes_for_admitted_timeline() {
    let root = tempfile::tempdir().unwrap();
    let (state, dir) = create_test_project(root.path(), "admitted-timeline").await;
    let clip_path = root.path().join("clip.mp4");
    std::fs::write(&clip_path, sample_mp4_bytes()).unwrap();
    let hash = cut_core::hash_file(&clip_path).unwrap();
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .project
            .assets
            .insert("a1".into(), asset_record(&clip_path, hash));
        let v1 = store
            .project
            .tracks
            .iter_mut()
            .find(|t| t.kind == cut_core::TrackKind::Video)
            .unwrap();
        v1.clips.push(
            serde_json::from_value(json!({
                "id": "c1", "asset": "a1", "src_in_ms": 0, "src_out_ms": 1000
            }))
            .unwrap(),
        );
        store.save().unwrap();
    }

    let response = dispatch(
        &state,
        "verify.scopes",
        json!({"at_ms": 0}),
        Actor::system(),
    )
    .await;
    assert!(response.ok, "{:?}", response.error);
    let result = response.result.unwrap();
    assert_eq!(result["source"], "timeline");
    assert!(result["luma"].is_object(), "{result:?}");
    assert!(dir.join("exports/scopes/frame_0ms.jpg").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verify_scopes_asset_branch_refuses_forged_title_before_decoding() {
    let root = tempfile::tempdir().unwrap();
    let (state, dir) = create_test_project(root.path(), "asset-forged-title").await;
    let titles_dir = dir.join("titles");
    std::fs::create_dir_all(&titles_dir).unwrap();
    let title_path = titles_dir.join("title_x.mov");
    std::fs::write(&title_path, sample_mp4_bytes()).unwrap();
    let wrong_hash = format!("sha256:{}", "b".repeat(64));
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .project
            .assets
            .insert("t1".into(), asset_record(&title_path, wrong_hash));
        store.save().unwrap();
    }

    let response = dispatch(
        &state,
        "verify.scopes",
        json!({"asset": "t1", "at_ms": 0}),
        Actor::system(),
    )
    .await;
    assert!(!response.ok, "forged title via asset param must be refused");
    let err = response.error.expect("refusal error");
    assert_eq!(err.code, error_codes::CONFLICT, "{err:?}");
    assert!(
        err.message.contains("changed since it was added"),
        "{err:?}"
    );
    assert!(!dir.join("exports/scopes/frame_0ms.jpg").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verify_scopes_handles_nested_project_and_refuses_changed_nest_source() {
    let root = tempfile::tempdir().unwrap();
    let (state, dir) = create_test_project(root.path(), "nested-scopes").await;
    let clip_path = root.path().join("nest_clip.mp4");
    let sample = sample_mp4_bytes();
    std::fs::write(&clip_path, &sample).unwrap();
    let hash = cut_core::hash_file(&clip_path).unwrap();
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        let mut asset = asset_record(&clip_path, hash);
        asset.probe = Some(json!({
            "kind": "video", "duration_ms": 1000, "width": 320, "height": 180,
            "fps": 30.0, "has_audio": false
        }));
        store
            .record_import(Some("a1".into()), asset, Actor::system(), None)
            .unwrap();
    }
    let inserted = dispatch(
        &state,
        "edit.insert",
        json!({"asset": "a1", "track": "v1", "at_ms": 0, "src_range_ms": [0, 800]}),
        Actor::system(),
    )
    .await;
    assert!(inserted.ok, "{:?}", inserted.error);
    let clip_id = inserted.result.unwrap()["clip_id"]
        .as_str()
        .unwrap()
        .to_string();
    let nested = dispatch(
        &state,
        "edit.nest",
        json!({"clips": [clip_id], "name": "sub"}),
        Actor::system(),
    )
    .await;
    assert!(nested.ok, "{:?}", nested.error);

    let ok_scopes = dispatch(
        &state,
        "verify.scopes",
        json!({"at_ms": 0}),
        Actor::system(),
    )
    .await;
    assert!(ok_scopes.ok, "{:?}", ok_scopes.error);
    assert!(dir.join("exports/scopes/frame_0ms.jpg").exists());

    std::fs::remove_file(dir.join("exports/scopes/frame_0ms.jpg")).unwrap();
    let mut tampered = sample;
    tampered.extend_from_slice(b"tampered-nested-source");
    std::fs::write(&clip_path, tampered).unwrap();

    let refused = dispatch(
        &state,
        "verify.scopes",
        json!({"at_ms": 0}),
        Actor::system(),
    )
    .await;
    assert!(
        !refused.ok,
        "changed source inside nest must be refused before decoding"
    );
    let err = refused.error.expect("refusal error");
    assert_eq!(err.code, error_codes::CONFLICT, "{err:?}");
    assert!(err.cause.contains("nest_clip.mp4"), "{err:?}");
    assert!(!dir.join("exports/scopes/frame_0ms.jpg").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verify_scopes_empty_timeline_refuses_without_writing_frame() {
    let root = tempfile::tempdir().unwrap();
    let (state, dir) = create_test_project(root.path(), "empty-scopes").await;
    let response = dispatch(
        &state,
        "verify.scopes",
        json!({"at_ms": 0}),
        Actor::system(),
    )
    .await;
    assert!(!response.ok);
    assert_eq!(response.error.unwrap().code, error_codes::INVALID_ARGS);
    assert!(!dir.join("exports/scopes/frame_0ms.jpg").exists());
}
