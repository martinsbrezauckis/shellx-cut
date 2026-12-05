use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_timeline_source_refuses_export_plan_and_preview() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("edit.cutproj");
    let source = root.path().join("clip.mp4");
    let original = include_bytes!("../../../assets/first-edit-sample.mp4");
    std::fs::write(&source, original).unwrap();
    let hash = cut_core::hash_file(&source).unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"edit","dir":dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    {
        let mut guard = state.project.write().await;
        let project = &mut guard.as_mut().unwrap().project;
        project.assets.insert(
            "a1".into(),
            cut_core::Asset {
                full_file_digest: None,
                path: source.display().to_string(),
                hash,
                probe: None,
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
        );
        project.tracks[0].clips.push(
            serde_json::from_value(json!({
                "id":"c1", "asset":"a1", "src_in_ms":0, "src_out_ms":1000
            }))
            .unwrap(),
        );
    }
    let mut changed = original.to_vec();
    changed.extend_from_slice(b"new footage appended outside the original bytes");
    std::fs::write(&source, changed).unwrap();
    for (name, result) in [
        (
            "render.final",
            render_final(&state, json!({"dry_run":true}), Actor::system()).await,
        ),
        (
            "render.preview",
            render_preview(&state, json!({"at_ms":0,"duration_ms":1000})).await,
        ),
    ] {
        let error = result.expect_err(name);
        assert_eq!(error.code, error_codes::CONFLICT, "{name}: {error:?}");
        assert!(error.message.contains("changed since it was added"));
        assert!(error.suggested_action.unwrap().contains("Relink"));
    }

    let (_, _, project_dir, at_op) = snapshot(&state).await.unwrap();
    state.frame_cache.put(
        edl_rev(&project_dir, &at_op),
        0,
        540,
        crate::framecache::FrameMode::Scrub,
        b"stale frame from old source".to_vec(),
    );
    let error = scrub_frame_bytes(&state, 0, 540, false)
        .await
        .expect_err("cached old frame must not escape after the source changed");
    assert_eq!(error.code, error_codes::CONFLICT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn storyboard_propagates_source_conflict_instead_of_publishing_black_tile() {
    let tmp = tempfile::tempdir().unwrap();
    let error = write_storyboard_tiles(1, 1000, 180, false, tmp.path(), |_, _, _, _| async {
        Err(CutError::new(
            error_codes::CONFLICT,
            "This media file changed since it was added to this project",
            "clip.mp4 changed on disk",
        )
        .with_suggested_action("Relink clip.mp4, then try again."))
    })
    .await
    .expect_err("storyboard must not turn a changed source into a black tile");
    assert_eq!(error.code, error_codes::CONFLICT);
    assert!(!tmp.path().join("f000.jpg").exists());
}
