use super::*;

fn asset(path: &Path) -> cut_core::Asset {
    cut_core::Asset {
        full_file_digest: None,
        path: path.display().to_string(),
        hash: cut_core::hash_file(path).unwrap(),
        probe: None,
        transcript: None,
        perception: None,
        proxy: None,
        filmstrip: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_matte_background_is_refused_even_when_subject_is_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let subject = root.path().join("subject.mp4");
    let background = root.path().join("background.png");
    std::fs::write(&subject, b"subject bytes").unwrap();
    std::fs::write(&background, b"old background").unwrap();
    let mut project = cut_core::Project::new("edit", Default::default());
    project.assets.insert("subject".into(), asset(&subject));
    project
        .assets
        .insert("background".into(), asset(&background));
    let segment: cut_core::EdlSegment = serde_json::from_value(serde_json::json!({
        "track": "v1", "track_kind": "video", "asset": "subject",
        "timeline_in_ms": 0, "timeline_out_ms": 1000,
        "matte": {"mode":"replace", "bg":{"type":"asset", "asset":"background"}}
    }))
    .unwrap();
    let edl = cut_core::Edl {
        segments: vec![segment],
        duration_ms: 1000,
        adjustments: vec![],
    };
    let state = AppState::new();
    assert!(admit_snapshot_sources(&state, &project, &edl, root.path())
        .await
        .is_ok());
    std::fs::write(&background, b"new background longer than before").unwrap();
    let error = admit_snapshot_sources(&state, &project, &edl, root.path())
        .await
        .unwrap_err();
    assert_eq!(error.code, error_codes::CONFLICT);
    assert!(error.cause.contains("background"));
    assert!(error.suggested_action.unwrap().contains("Relink"));

    let mut without_matte = edl;
    without_matte.segments[0].matte = None;
    assert!(
        admit_snapshot_sources(&state, &project, &without_matte, root.path())
            .await
            .is_ok(),
        "unused changed assets do not block an unrelated render"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn baked_nest_requires_engine_origin_and_current_bytes() {
    let root = tempfile::tempdir().unwrap();
    let tag = "a".repeat(64);
    let dir = root.path().join("cache/nest");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{tag}.mp4"));
    std::fs::write(&path, b"baked movie").unwrap();
    let path_text = path.to_string_lossy().into_owned();
    let baked = cut_core::Asset {
        full_file_digest: None,
        path: path_text.clone(),
        hash: format!("sha256:{tag}"),
        probe: None,
        transcript: None,
        perception: None,
        proxy: Some(path_text),
        filmstrip: None,
    };
    assert_eq!(
        admit_baked_nest(root.path(), &baked, &tag)
            .await
            .unwrap_err()
            .code,
        error_codes::CONFLICT,
        "a filename matching the nest key is not enough"
    );
    cut_media::cache_trust::remember(&path);
    admit_baked_nest(root.path(), &baked, &tag).await.unwrap();
    assert_eq!(
        admit_baked_nest(root.path(), &baked, &"b".repeat(64))
            .await
            .unwrap_err()
            .code,
        error_codes::CONFLICT,
        "a trusted movie for another nest key cannot be decoded"
    );
    std::fs::write(&path, b"different baked movie").unwrap();
    assert_eq!(
        admit_baked_nest(root.path(), &baked, &tag)
            .await
            .unwrap_err()
            .code,
        error_codes::CONFLICT,
        "a changed cache movie cannot be decoded"
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn baked_nest_refuses_a_linked_cache_folder_even_with_origin_proof() {
    let root = tempfile::tempdir().unwrap();
    let tag = "c".repeat(64);
    let cache = root.path().join("cache");
    let elsewhere = cache.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, cache.join("nest")).unwrap();
    let path = cache.join("nest").join(format!("{tag}.mp4"));
    std::fs::write(&path, b"baked movie").unwrap();
    cut_media::cache_trust::remember(&path);
    let path_text = path.to_string_lossy().into_owned();
    let baked = cut_core::Asset {
        full_file_digest: None,
        path: path_text.clone(),
        hash: format!("sha256:{tag}"),
        probe: None,
        transcript: None,
        perception: None,
        proxy: Some(path_text),
        filmstrip: None,
    };
    assert_eq!(
        admit_baked_nest(root.path(), &baked, &tag)
            .await
            .unwrap_err()
            .code,
        error_codes::CONFLICT
    );
}
