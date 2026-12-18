//! Exercise the actual Library → timeline → reopened playback and export path.
use super::*;
use crate::jobs::JobState;
use crate::private_home;
use axum::http::StatusCode;
use serde_json::json;
use std::fs;

async fn call(state: &AppState, verb: &str, args: Value) -> Value {
    let reply = dispatch(state, verb, args, Actor::system()).await;
    assert!(reply.ok, "{verb}: {:?}", reply.error);
    reply.result.unwrap_or(Value::Null)
}

async fn finish(state: &AppState, started: &Value) -> Value {
    let id = started["job_id"].as_str().unwrap();
    for _ in 0..2400 {
        if let Some(job) = state.jobs.get(id) {
            if matches!(job.state, JobState::Done | JobState::Failed) {
                assert_eq!(job.state, JobState::Done, "{job:?}");
                return job.result.unwrap_or(Value::Null);
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("job {id} did not finish");
}

async fn frame(state: &AppState, compose: bool) -> Response {
    get_frame(
        State(state.clone()),
        Query(HashMap::from([
            ("at_ms".into(), "250".into()),
            ("compose".into(), compose.to_string()),
        ])),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copied_clip_plays_and_exports_after_reopen() {
    if private_home::run_with_private_home(
        "http::library_copy_reopen::copied_clip_plays_and_exports_after_reopen",
    ) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("blue.cutproj");
    let original = root.path().join("blue.mp4");
    assert!(std::process::Command::new(cut_media::toolpath::ffmpeg())
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=320x180:r=25:d=1",
            "-an",
            "-c:v",
            "libx264"
        ])
        .arg(&original)
        .status()
        .unwrap()
        .success());
    let state = AppState::new();
    call(&state, "project.create", json!({"name":"blue","dir":dir})).await;
    let added = call(&state, "library.add", json!({"path":original,"copy":true})).await;
    let original_bytes = fs::read(&original).unwrap();
    fs::remove_file(original).unwrap();
    let placement = call(
        &state,
        "library.add_to_project",
        json!({"id":added["item"]["id"]}),
    )
    .await;
    finish(&state, &placement).await;
    let asset = placement["asset_id"].as_str().unwrap().to_owned();
    call(&state, "project.close", json!({})).await;

    let state = AppState::new();
    call(&state, "project.open", json!({"path":dir})).await;
    let (path, hash) = crate::dispatch::verified_asset_info(&state, &asset)
        .await
        .unwrap();
    assert_eq!(
        path,
        crate::library::blob_path(added["item"]["blob"].as_str().unwrap())
            .unwrap()
            .canonicalize()
            .unwrap()
    );
    assert_eq!(
        state
            .project
            .read()
            .await
            .as_ref()
            .unwrap()
            .project
            .tracks
            .iter()
            .map(|t| t.clips.len())
            .sum::<usize>(),
        1
    );
    for compose in [false, true] {
        let response = frame(&state, compose).await;
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        assert!(bytes.starts_with(&[0xff, 0xd8]));
    }
    let response = serve_source(State(state.clone()), Path(asset.clone()), HeaderMap::new()).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    assert_eq!(bytes.as_ref(), original_bytes.as_slice());
    let started = call(&state, "render.final", json!({"hardware":"off"})).await;
    let exported = finish(&state, &started).await;
    assert!(
        fs::metadata(exported["path"].as_str().unwrap())
            .unwrap()
            .len()
            > 0
    );

    // Recheck identity even after a successful frame, stream and render.
    let bad_hash = format!("sha256:{}", "0".repeat(64));
    let refused =
        crate::dispatch::verified_asset_record(&state, &dir, path.to_str().unwrap(), &bad_hash)
            .await
            .unwrap_err();
    assert_eq!(refused.code, error_codes::CONFLICT);
    let alias = root.path().join("shared.mp4");
    fs::hard_link(&path, &alias).unwrap();
    assert!(crate::dispatch::verified_asset_info(&state, &asset)
        .await
        .is_err());
    fs::remove_file(&alias).unwrap();
    #[cfg(unix)]
    {
        fs::rename(&path, &alias).unwrap();
        std::os::unix::fs::symlink(&alias, &path).unwrap();
        assert!(crate::dispatch::verified_asset_info(&state, &asset)
            .await
            .is_err());
        fs::remove_file(&path).unwrap();
        fs::rename(&alias, &path).unwrap();
    }
    fs::write(&path, b"other bytes").unwrap();
    assert_eq!(
        frame(&state, true).await.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let refusal = dispatch(
        &state,
        "render.final",
        json!({"dry_run":true}),
        Actor::system(),
    )
    .await;
    assert_eq!(refusal.error.unwrap().code, error_codes::CONFLICT);
    fs::write(&path, original_bytes).unwrap();
    assert_eq!(cut_core::hash_file(&path).unwrap(), hash);
    crate::dispatch::verified_asset_info(&state, &asset)
        .await
        .unwrap();

    // An index entry linking to this same path cannot authorize private data.
    crate::library::mutate_manifest(|m| {
        let item = &mut m.items[0];
        item.blob = None;
        item.src_path = Some(path.display().to_string());
        Ok(())
    })
    .unwrap();
    let response = serve_source(State(state), Path(asset), HeaderMap::new()).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
}
