use super::*;

#[tokio::test]
async fn library_path_checks_every_matching_project_asset() {
    const TEST: &str = "dispatch::project_workspace::library_handlers::source_tests::library_path_checks_every_matching_project_asset";
    if std::env::var("CUT_LIBRARY_COPY_TEST").as_deref() != Ok("yes") {
        let home = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env("CUT_LIBRARY_COPY_TEST", "yes")
            .env("SHELLX_CUT_HOME", home.path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "test did not run"
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let outside = root.path().join("outside.wav");
    let status = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=0.2",
            "-y",
        ])
        .arg(&outside)
        .status()
        .unwrap();
    assert!(status.success());
    let original = std::fs::read(&outside).unwrap();
    let hash = cut_core::hash_file(&outside).unwrap();
    let store = cut_core::ProjectStore::create(root.path(), "copy-test", None).unwrap();
    let inside = store.dir.join("inside.wav");
    std::fs::write(&inside, &original).unwrap();
    let state = AppState::new();
    *state.project.write().await = Some(store);
    let imported = crate::dispatch::dispatch(
        &state,
        "media.import",
        json!({"path": outside, "proxy": false}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(imported.ok, "{:?}", imported.error);
    let imported = imported.result.unwrap();
    let asset = imported["asset_id"].as_str().unwrap().to_owned();
    let job = imported["job_id"].as_str().unwrap();
    let mut done = false;
    for _ in 0..1200 {
        if let Some(record) = state.jobs.get(job) {
            if matches!(
                record.state,
                crate::jobs::JobState::Done | crate::jobs::JobState::Failed
            ) {
                assert_eq!(
                    record.state,
                    crate::jobs::JobState::Done,
                    "{:?}",
                    record.error
                );
                done = true;
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(done, "import did not finish");
    let make_asset = |path: &Path, hash: String| cut_core::Asset {
        path: path.to_string_lossy().into_owned(),
        hash,
        probe: None,
        transcript: None,
        perception: None,
        proxy: None,
        filmstrip: None,
    };
    state
        .project
        .write()
        .await
        .as_mut()
        .unwrap()
        .project
        .assets
        .insert("inside".into(), make_asset(&inside, hash));
    let path = outside.to_string_lossy().to_string();
    let copied = crate::dispatch::dispatch(
        &state,
        "library.add",
        json!({"path": path, "copy": true}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(copied.ok, "{:?}", copied.error);
    let blob = copied.result.as_ref().unwrap()["item"]["blob"]
        .as_str()
        .unwrap();
    let blob_path = crate::userdata::library_blobs_dir().unwrap().join(blob);
    assert_eq!(std::fs::read(blob_path).unwrap(), original);
    let hard_link = root.path().join("hard-link.wav");
    std::fs::hard_link(&outside, &hard_link).unwrap();
    for copy in [true, false] {
        let result = library_add(&state, json!({"path": hard_link, "copy": copy}))
            .await
            .expect("unchanged hard link must be admitted");
        assert!(result.result.is_some());
    }
    library_add(&state, json!({"asset": asset, "copy": true}))
        .await
        .unwrap();
    std::fs::write(&outside, [&original[..], b"x"].concat()).unwrap();
    for args in [
        json!({"path": path, "copy": true}),
        json!({"path": path, "copy": false}),
        json!({"path": hard_link, "copy": true}),
        json!({"path": hard_link, "copy": false}),
        json!({"asset": asset, "copy": true}),
    ] {
        let result =
            crate::dispatch::dispatch(&state, "library.add", args, cut_core::Actor::system()).await;
        let error = result.error.expect("changed source must be refused");
        assert!(error.message.contains("outside.wav"), "{error:?}");
        let action = error.suggested_action.unwrap();
        assert!(
            action.contains("Relink") && action.contains("again"),
            "{action}"
        );
    }
    let case_alias = root.path().join("OUTSIDE.WAV");
    if case_alias.exists() {
        for copy in [true, false] {
            let error = library_add(&state, json!({"path": case_alias, "copy": copy}))
                .await
                .expect_err("changed source under case alias must be refused");
            assert!(error.message.contains("outside.wav"), "{error:?}");
        }
    } else {
        eprintln!("case-alias check skipped: this test volume has no case-insensitive alias");
    }
    #[cfg(unix)]
    {
        let alias = root.path().join("alias.wav");
        std::os::unix::fs::symlink(&outside, &alias).unwrap();
        let result = crate::dispatch::dispatch(
            &state,
            "library.add",
            json!({"path": alias, "copy": true}),
            cut_core::Actor::system(),
        )
        .await;
        assert!(result
            .error
            .expect("the alias must be refused")
            .message
            .contains("outside.wav"));
    }
    // An inside-project file is exempt from the record comparison.
    std::fs::write(&inside, [&original[..], b"x"].concat()).unwrap();
    library_add(&state, json!({"path": inside, "copy": true}))
        .await
        .unwrap();
    // A selected file that is not a project source remains allowed.
    let unrelated = root.path().join("unrelated.wav");
    std::fs::write(&unrelated, &original).unwrap();
    state
        .project
        .write()
        .await
        .as_mut()
        .unwrap()
        .project
        .assets
        .insert(
            "missing".into(),
            make_asset(
                &root.path().join("missing.wav"),
                cut_core::hash_file(&unrelated).unwrap(),
            ),
        );
    library_add(&state, json!({"path": unrelated, "copy": true}))
        .await
        .unwrap();
    // One stale record must refuse even when another record matches.
    let changed_hash = cut_core::hash_file(&outside).unwrap();
    state
        .project
        .write()
        .await
        .as_mut()
        .unwrap()
        .project
        .assets
        .insert("two".into(), make_asset(&outside, changed_hash));
    let error = library_add(&state, json!({"path": path, "copy": true}))
        .await
        .unwrap_err();
    assert!(error.message.contains("outside.wav"), "{error:?}");
    let error = library_add(&state, json!({"path": hard_link, "copy": true}))
        .await
        .unwrap_err();
    assert!(error.message.contains("outside.wav"), "{error:?}");
}

#[tokio::test]
async fn project_asset_in_app_data_cannot_be_added_to_library() {
    let home = crate::userdata::shellx_cut_home().unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let private = tempfile::Builder::new().tempfile_in(&home).unwrap();
    std::fs::write(private.path(), b"private file").unwrap();
    let root = tempfile::tempdir().unwrap();
    let mut store = cut_core::ProjectStore::create(root.path(), "library-source", None).unwrap();
    store.project.assets.insert(
        "planted".into(),
        cut_core::Asset {
            path: private.path().to_string_lossy().into_owned(),
            hash: cut_core::hash_file(private.path()).unwrap(),
            probe: None,
            transcript: None,
            perception: None,
            proxy: None,
            filmstrip: None,
        },
    );
    let state = AppState::new();
    *state.project.write().await = Some(store);
    let error = resolve_library_source(&state, None, Some("planted".into()))
        .await
        .expect_err("received project cannot choose a private app-data source");
    assert!(error.cause.contains("private data folder"), "{error:?}");
    assert!(error.suggested_action.is_some());
}
