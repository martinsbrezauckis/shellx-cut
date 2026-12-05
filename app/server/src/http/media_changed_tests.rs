use super::*;

fn asset(path: &std::path::Path, hash: String) -> cut_core::Asset {
    cut_core::Asset {
        full_file_digest: None,
        path: path.display().to_string(),
        hash,
        probe: None,
        transcript: None,
        perception: None,
        proxy: Some("proxies/a1.mp4".into()),
        filmstrip: Some("filmstrip/a1.jpg".into()),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_source_refuses_original_proxy_and_filmstrip_bytes() {
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("edit.cutproj");
    let source = root.path().join("clip.mp4");
    std::fs::write(
        &source,
        include_bytes!("../../assets/first-edit-sample.mp4"),
    )
    .unwrap();
    let expected_hash = cut_core::hash_file(&source).unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        serde_json::json!({"name":"edit","dir":project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    std::fs::create_dir_all(project_dir.join("proxies")).unwrap();
    std::fs::create_dir_all(project_dir.join("filmstrip")).unwrap();
    std::fs::write(project_dir.join("proxies/a1.mp4"), b"old proxy bytes").unwrap();
    std::fs::write(project_dir.join("filmstrip/a1.jpg"), b"old strip bytes").unwrap();
    {
        let mut guard = state.project.write().await;
        guard
            .as_mut()
            .unwrap()
            .project
            .assets
            .insert("a1".into(), asset(&source, expected_hash));
    }
    std::fs::write(&source, b"").unwrap();
    let zero = serve_source(State(state.clone()), Path("a1".into()), HeaderMap::new()).await;
    assert_eq!(zero.status(), axum::http::StatusCode::CONFLICT);
    let zero_body = axum::body::to_bytes(zero.into_body(), 4096).await.unwrap();
    let zero_error: serde_json::Value = serde_json::from_slice(&zero_body).unwrap();
    assert_eq!(zero_error["error"]["code"], "conflict");
    assert!(zero_error["error"]["cause"]
        .as_str()
        .unwrap()
        .contains("clip.mp4"));
    assert!(zero_error["error"]["suggested_action"]
        .as_str()
        .unwrap()
        .contains("Relink"));
    // A replacement may retain the file's kind. The old proxy/strip must not
    // mask a changed source, and the original must not stream new bytes.
    std::fs::write(&source, b"different media bytes with a different length").unwrap();
    for (name, response) in [
        (
            "source",
            serve_source(State(state.clone()), Path("a1".into()), HeaderMap::new()).await,
        ),
        (
            "proxy",
            serve_proxy(
                State(state.clone()),
                Path("a1.mp4".into()),
                HeaderMap::new(),
            )
            .await,
        ),
        (
            "filmstrip",
            serve_filmstrip(
                State(state.clone()),
                Path("a1.jpg".into()),
                HeaderMap::new(),
            )
            .await,
        ),
    ] {
        assert_eq!(
            response.status(),
            axum::http::StatusCode::CONFLICT,
            "{name}"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let body = String::from_utf8_lossy(&bytes);
        assert!(
            body.contains("changed since it was added"),
            "{name}: {body}"
        );
        assert!(body.contains("Relink"), "{name}: {body}");
        assert!(!body.contains("old proxy bytes"));
        assert!(!body.contains("old strip bytes"));
    }
}
