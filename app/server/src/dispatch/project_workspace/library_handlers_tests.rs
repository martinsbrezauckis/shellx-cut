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
    assert!(crate::project_copy_source::remember_local_source(
        &inside, &hash
    ));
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
        full_file_digest: None,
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
    // A project folder is never a substitute for the media's saved receipt.
    std::fs::write(&inside, [&original[..], b"x"].concat()).unwrap();
    let error = library_add(&state, json!({"path": inside, "copy": true}))
        .await
        .expect_err("changed inside media must be refused");
    assert!(error.message.contains("inside.wav"), "{error:?}");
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
    assert!(crate::project_copy_source::remember_local_source(
        &outside,
        &changed_hash,
    ));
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
            full_file_digest: None,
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

#[tokio::test]
async fn copy_rules_library_declines_package_hard_links() {
    const TEST: &str = "dispatch::project_workspace::library_handlers::source_tests::copy_rules_library_declines_package_hard_links";
    if std::env::var("CUT_PACKAGE_LIBRARY_TEST").as_deref() != Ok("yes") {
        let home = tempfile::tempdir().unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env("CUT_PACKAGE_LIBRARY_TEST", "yes")
            .env("SHELLX_CUT_HOME", home.path())
            .output()
            .unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let mut store = ProjectStore::create(root.path(), "package", None).unwrap();
    let outside = root.path().join("outside.wav");
    let mut wav = hound::WavWriter::create(
        &outside,
        hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for _ in 0..800 {
        wav.write_sample(0i16).unwrap();
    }
    wav.finalize().unwrap();
    let hash = cut_core::hash_file(&outside).unwrap();
    let digest = hash.strip_prefix("sha256:").unwrap();
    let relative = format!("media/sha256/{digest}.wav");
    let inside = store.dir.join(&relative);
    std::fs::create_dir_all(inside.parent().unwrap()).unwrap();
    std::fs::hard_link(&outside, &inside).unwrap();
    std::fs::write(
        store.dir.join("package.manifest.json"),
        json!({
            "schema": "shellx-cut/portable-package/1",
            "members": [{"path": relative, "sha256": hash}]
        })
        .to_string(),
    )
    .unwrap();
    store
        .record_import(
            Some("packaged".into()),
            serde_json::from_value(json!({"path": relative, "hash": hash})).unwrap(),
            cut_core::Actor::system(),
            None,
        )
        .unwrap();
    store.apply(
        "edit.insert",
        json!({"asset": "packaged", "track": "a1t", "at_ms": 0, "src_range_ms": [0, 100], "ripple": false}),
        cut_core::Actor::system(),
        None,
    ).unwrap();
    let project_dir = store.dir.clone();
    drop(store);
    let state = AppState::new();
    package_payload(&state, "project.open", json!({"path": project_dir})).await;
    for copy in [true, false] {
        for args in [
            json!({"asset": "packaged", "copy": copy}),
            json!({"path": outside, "copy": copy}),
        ] {
            let reply =
                crate::dispatch::dispatch(&state, "library.add", args, cut_core::Actor::system())
                    .await;
            let error = reply.error.expect("package hard link must be declined");
            assert_eq!(error.code, error_codes::CONFLICT);
            assert_eq!(error.message, "This source is not a plain file");
            assert!(crate::library::load().unwrap().items.is_empty());
            assert!(!crate::userdata::library_blobs_dir().unwrap().exists());
        }
    }

    let original = std::fs::read(&outside).unwrap();
    std::fs::remove_file(outside).unwrap();
    let destination = root.path();
    let plan = package_payload(
        &state,
        "project.package_plan",
        json!({
            "format": "file", "destination": destination, "name": "sendable"
        }),
    )
    .await;
    let saved = package_payload(&state, "project.package_create", json!({
        "format": "file", "destination": destination, "name": "sendable", "plan_hash": plan["plan_hash"]
    })).await;
    assert_package_job_done(&state, &saved).await;
    let unpacked = package_payload(&state, "project.package_unpack", json!({
        "path": destination.join("sendable.cutpackage"), "destination": destination, "name": "received"
    })).await;
    assert_package_job_done(&state, &unpacked).await;
    let received_dir = destination.join("received.cutproj");
    let received = AppState::new();
    package_payload(&received, "project.open", json!({"path": received_dir})).await;
    let received_media = received_dir.join(&relative);
    let linked = library_add(&received, json!({"path": received_media, "copy": false}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert!(linked["item"]["src_path"].is_string());
    let copied = library_add(&received, json!({"asset": "packaged", "copy": true}))
        .await
        .unwrap()
        .result
        .unwrap();
    let blob = copied["item"]["blob"].as_str().unwrap();
    assert_eq!(
        std::fs::read(crate::userdata::library_blobs_dir().unwrap().join(blob)).unwrap(),
        original
    );
}

async fn package_payload(state: &AppState, verb: &str, args: Value) -> Value {
    let reply = crate::dispatch::dispatch(state, verb, args, cut_core::Actor::system()).await;
    assert!(reply.ok, "{verb}: {:?}", reply.error);
    reply.result.unwrap()
}

async fn assert_package_job_done(state: &AppState, started: &Value) {
    let id = started["job_id"].as_str().unwrap();
    let finished = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            let job = state.jobs.get(id).unwrap();
            if matches!(
                job.state,
                crate::jobs::JobState::Done | crate::jobs::JobState::Failed
            ) {
                break job;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("package job finished");
    assert_eq!(
        finished.state,
        crate::jobs::JobState::Done,
        "{:?}",
        finished.error
    );
}

#[cfg(unix)]
#[tokio::test]
async fn copy_rules_library_path_match_reports_fixed_text() {
    let root = tempfile::tempdir().unwrap();
    let mut store = ProjectStore::create(root.path(), "package", None).unwrap();
    let selected = root.path().join("selected.wav");
    std::fs::write(&selected, b"media").unwrap();
    let recorded = root.path().join("private-recorded-path.wav");
    std::os::unix::fs::symlink(&recorded, &recorded).unwrap();
    store.project.assets.insert(
        "package-asset".into(),
        serde_json::from_value(json!({"path": recorded, "hash": "unused"})).unwrap(),
    );
    let state = AppState::new();
    *state.project.write().await = Some(store);
    let reply = crate::dispatch::dispatch(
        &state,
        "library.add",
        json!({"path": selected, "copy": true}),
        cut_core::Actor::system(),
    )
    .await;
    let error = reply
        .error
        .expect("unconfirmed path match must be declined");
    assert_eq!(error.code, error_codes::CONFLICT);
    assert_eq!(error.message, "Cannot identify this Library source");
    assert_eq!(
        error.cause,
        "Cut could not confirm whether the source matches project media."
    );
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Check access to both files, then try adding the source again.")
    );
}
