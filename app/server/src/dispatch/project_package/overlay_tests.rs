async fn save_overlay_copy(
    state: &AppState,
    destination: &Path,
    name: &str,
    format: &str,
) -> PathBuf {
    let mut args = json!({"format":format, "destination":destination, "name":name});
    let preview = payload(state, "project.package_plan", args.clone()).await;
    args["plan_hash"] = preview["plan_hash"].clone();
    let export = payload(state, "project.package_create", args).await;
    let saved = terminal(state, &export["job_id"]).await;
    assert_eq!(
        saved.state,
        crate::jobs::JobState::Done,
        "{:?}",
        saved.error
    );
    PathBuf::from(preview["plan"]["target"].as_str().unwrap())
}

fn overlay_clip<'a>(state: &'a Value, id: &Value) -> &'a Value {
    state["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|track| track["clips"].as_array().unwrap())
        .find(|clip| clip["id"] == *id)
        .unwrap()
}

#[tokio::test]
async fn engine_drawn_title_in_default_projects_can_be_copied_in_both_formats() {
    let home = crate::userdata::shellx_cut_home().unwrap();
    let projects = home.join("Projects");
    fs::create_dir_all(&projects).unwrap();
    let root = tempfile::Builder::new()
        .prefix("package-title-")
        .tempdir_in(&projects)
        .unwrap();
    let destination = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("source.cutproj");
    let state = AppState::new();
    payload(
        &state,
        "project.create",
        json!({
            "name":"source", "dir":project_dir,
            "settings":{"width":640,"height":360,"fps":25}
        }),
    )
    .await;
    let title = payload(
        &state,
        "title.add",
        json!({"text":"Keep this title", "range_ms":[0,400], "preset":"title_card"}),
    )
    .await;
    let saved = payload(&state, "project.state", json!({})).await;
    let asset = title["asset_id"].as_str().unwrap();
    let movie = PathBuf::from(saved["assets"][asset]["path"].as_str().unwrap());
    // ProjectStore canonicalizes the project directory on create. Compare the
    // actual parent directories so macOS /var aliases and Windows verbatim
    // paths cannot make a title inside this project's titles/ look external.
    assert_eq!(
        movie.parent().unwrap().canonicalize().unwrap(),
        project_dir.join("titles").canonicalize().unwrap(),
        "generated title must live directly in this project's titles directory"
    );
    assert_eq!(crate::userdata::state_home_contains(&movie), Ok(true));

    for (format, name) in [("folder", "folder-copy"), ("file", "file-copy")] {
        let copied = save_overlay_copy(&state, destination.path(), name, format).await;
        assert!(copied.exists(), "{format} copy was not saved");
        let received = AppState::new();
        let project_copy = if format == "file" {
            let unpack = payload(
                &received,
                "project.package_unpack",
                json!({
                    "path":copied, "destination":destination.path(), "name":"unpacked-file"
                }),
            )
            .await;
            let job = terminal(&received, &unpack["job_id"]).await;
            assert_eq!(job.state, crate::jobs::JobState::Done, "{:?}", job.error);
            destination.path().join("unpacked-file.cutproj")
        } else {
            copied
        };
        payload(&received, "project.open", json!({"path":project_copy})).await;
        let reopened = payload(&received, "project.state", json!({})).await;
        assert_eq!(
            overlay_clip(&reopened, &title["clip_id"])["title_text"],
            "Keep this title",
            "{format} copy lost the editable title"
        );
        let frame = crate::dispatch::dispatch(
            &received,
            "render.frame",
            json!({"at_ms":200, "h":90, "compose":true}),
            Actor::system(),
        )
        .await;
        assert!(
            frame.ok,
            "{format} title could not render: {:?}",
            frame.error
        );
        let frame = frame.result.unwrap();
        assert!(
            fs::metadata(frame["path"].as_str().unwrap()).is_ok_and(|metadata| metadata.len() > 0)
        );
    }

    // A title-shaped path alone must never authorize copying changed or
    // planted bytes from inside Cut's private home.
    let mut file = fs::OpenOptions::new().append(true).open(&movie).unwrap();
    file.write_all(b"changed after Cut drew the title").unwrap();
    for format in ["folder", "file"] {
        let refused = crate::dispatch::dispatch(
            &state,
            "project.package_plan",
            json!({"destination":destination.path(), "name":"changed", "format":format}),
            Actor::system(),
        )
        .await
        .error
        .expect("changed title inside Cut's private home must be refused");
        assert!(refused.cause.contains("private data folder"), "{refused:?}");
    }
}

#[tokio::test]
async fn portable_overlay_roundtrip_keeps_live_settings_without_history() {
    let root = tempfile::tempdir().unwrap();
    let source = AppState::new();
    let working = root.path().join("working.cutproj");
    payload(
        &source,
        "project.create",
        json!({
            "name":"working","dir":working,"settings":{"width":640,"height":360,"fps":25}
        }),
    )
    .await;
    let placed = payload(
        &source,
        "title.add",
        json!({
            "text":"PRIVATE DRAFT","range_ms":[0,400],"color":"#74f0bf",
            "x":0.4,"y":0.5,"rationale":"PRIVATE NOTES"
        }),
    )
    .await;
    let id = &placed["clip_id"];
    let changed = payload(
        &source,
        "title.update",
        json!({
            "clip":id,"text":"AV To Wavy","rationale":"PRIVATE REVISION"
        }),
    )
    .await;
    let shape = payload(
        &source,
        "edit.add_shape",
        json!({
            "shape":"rect","text":"Box","fill":"#985533","range_ms":[0,400]
        }),
    )
    .await;
    let asset = changed["asset_id"].as_str().unwrap();
    let before = payload(&source, "project.state", json!({})).await;
    let file = save_overlay_copy(&source, root.path(), "sendable", "file").await;
    let (header, _) = archive::read_header(&mut File::open(&file).unwrap()).unwrap();
    let description = serde_json::to_string(&header).unwrap();
    assert!(!description.contains("PRIVATE"));
    assert!(!description.contains("working.cutproj"));
    assert!(!description.contains("lowered"));
    let settings = &header.project.portable_overlays[id.as_str().unwrap()].args;
    assert_eq!(
        settings,
        &json!({
            "range_ms":[0,400],"text":"AV To Wavy","color":"#74f0bf","x":0.4,"y":0.5
        })
    );
    assert!(header.project.assets[asset].probe.is_none());
    assert_eq!(
        header.project.assets[asset].path,
        format!(
            "media/sha256/{}.mov",
            before["assets"][asset]["hash"]
                .as_str()
                .unwrap()
                .strip_prefix("sha256:")
                .unwrap()
        )
    );

    let received = AppState::new();
    let import = payload(
        &received,
        "project.package_unpack",
        json!({
            "path":file,"destination":root.path(),"name":"received"
        }),
    )
    .await;
    let unpacked = terminal(&received, &import["job_id"]).await;
    assert_eq!(
        unpacked.state,
        crate::jobs::JobState::Done,
        "{:?}",
        unpacked.error
    );
    let path = root.path().join("received.cutproj");
    fs::remove_file(path.join("project.json")).unwrap();
    let opened = payload(&received, "project.open", json!({"path":path})).await;
    assert_eq!(opened["project"]["assets"][asset]["portable_overlay"], true);
    let restored = payload(&received, "project.state", json!({})).await;
    assert!(restored.get("portable_overlays").is_none());
    assert_eq!(restored["assets"][asset]["portable_overlay"], true);
    assert_eq!(
        restored["assets"][asset]["hash"],
        before["assets"][asset]["hash"]
    );
    assert_eq!(overlay_clip(&restored, id)["title_text"], "AV To Wavy");
    assert_eq!(
        overlay_clip(&restored, &shape["clip_id"])["shape_label"],
        "Box"
    );
    let history = fs::read_to_string(path.join("ops.jsonl")).unwrap();
    assert_eq!(history.lines().count(), 2);
    assert!(!history.contains("PRIVATE"));

    let split = payload(
        &received,
        "edit.split",
        json!({
            "track":placed["title_track"],"at_ms":200
        }),
    )
    .await;
    let right = &split["clip_ids"][1];
    payload(
        &received,
        "title.update",
        json!({"clip":right,"text":"Second half"}),
    )
    .await;
    let folder = save_overlay_copy(&received, root.path(), "second", "folder").await;
    let copy = AppState::new();
    payload(&copy, "project.open", json!({"path":folder})).await;
    let state = payload(&copy, "project.state", json!({})).await;
    assert_eq!(overlay_clip(&state, id)["title_text"], "AV To Wavy");
    assert_eq!(overlay_clip(&state, right)["title_text"], "Second half");
    assert_eq!(
        overlay_clip(&state, &shape["clip_id"])["shape_color"],
        "#985533"
    );
}

async fn relink_changed_movie(state: &AppState, asset: &str, path: &Path) {
    let relink = payload(state, "media.relink", json!({"asset":asset,"path":path})).await;
    assert_eq!(relink["hash_changed"], true);
    let job = terminal(state, &relink["job_id"]).await;
    assert_eq!(job.state, crate::jobs::JobState::Done, "{:?}", job.error);
    // Let background readers release the file before it moves again.
    terminal(state, &job.result.unwrap()["enrich_job"]).await;
}

#[tokio::test]
async fn portable_overlay_relink_retains_settings_only_for_the_original_movie() {
    let root = tempfile::tempdir().unwrap();
    let source = AppState::new();
    let working = root.path().join("working.cutproj");
    payload(
        &source,
        "project.create",
        json!({
            "name":"working","dir":working,"settings":{"width":640,"height":360,"fps":25}
        }),
    )
    .await;
    let placed = payload(
        &source,
        "title.add",
        json!({"text":"First take","range_ms":[0,400]}),
    )
    .await;
    let id = &placed["clip_id"];
    let asset = placed["asset_id"].as_str().unwrap();
    let folder = save_overlay_copy(&source, root.path(), "received", "folder").await;
    let original = ProjectStore::open(&folder).unwrap().project.assets[asset].clone();
    let backup = root.path().join("title_backup.mov");
    fs::rename(folder.join(original.path), &backup).unwrap();

    let received = AppState::new();
    payload(&received, "project.open", json!({"path":folder})).await;
    let relink = payload(
        &received,
        "media.relink",
        json!({"asset":asset,"path":backup}),
    )
    .await;
    assert_eq!(relink["hash_changed"], false);
    let path = relink["path"].as_str().unwrap();
    assert!(Path::new(path).is_absolute());
    assert!(!crate::dispatch::edit_tools::is_drawn_overlay(
        &folder, path
    ));
    let state = payload(&received, "project.state", json!({})).await;
    assert_eq!(state["assets"][asset]["portable_overlay"], true);
    assert_eq!(overlay_clip(&state, id)["title_text"], "First take");

    fs::remove_file(folder.join("project.json")).unwrap();
    let replayed = AppState::new();
    let open = payload(&replayed, "project.open", json!({"path":folder})).await;
    assert_eq!(open["project"]["assets"][asset]["portable_overlay"], true);
    let repacked = save_overlay_copy(&replayed, root.path(), "again", "folder").await;
    let copy = AppState::new();
    payload(&copy, "project.open", json!({"path":repacked})).await;
    let state = payload(&copy, "project.state", json!({})).await;
    assert_eq!(state["assets"][asset]["hash"], original.hash);
    assert_eq!(overlay_clip(&state, id)["title_text"], "First take");
    payload(
        &copy,
        "title.update",
        json!({"clip":id,"text":"Second take"}),
    )
    .await;
    let state = payload(&copy, "project.state", json!({})).await;
    assert_eq!(overlay_clip(&state, id)["title_text"], "Second take");

    let other = root.path().join("footage.mp4");
    fs::write(
        &other,
        include_bytes!("../../../assets/first-edit-sample.mp4"),
    )
    .unwrap();
    relink_changed_movie(&replayed, asset, &other).await;
    let state = payload(&replayed, "project.state", json!({})).await;
    assert!(state["assets"][asset].get("portable_overlay").is_none());
    assert!(overlay_clip(&state, id).get("title_text").is_none());
    let refused = dispatch(
        &replayed,
        "title.update",
        json!({"clip":id,"text":"Would replace footage"}),
        Actor::system(),
    )
    .await;
    assert!(!refused.ok);
    let changed_copy = save_overlay_copy(&replayed, root.path(), "different", "folder").await;
    let project = ProjectStore::open(&changed_copy).unwrap().project;
    assert_eq!(
        project.assets[asset].hash,
        cut_core::hash_file(&other).unwrap()
    );
    assert!(project.portable_overlays.is_empty());

    relink_changed_movie(&replayed, asset, &backup).await;
    let state = payload(&replayed, "project.state", json!({})).await;
    assert_eq!(state["assets"][asset]["portable_overlay"], true);
    assert_eq!(overlay_clip(&state, id)["title_text"], "First take");

    // Even a title-shaped name outside this project's titles directory
    // must never become a write target when the backup goes missing.
    fs::remove_file(&backup).unwrap();
    assert!(
        crate::dispatch::edit_tools::ensure_overlay_movies(&replayed)
            .await
            .is_err()
    );
    assert!(!backup.exists());
}
