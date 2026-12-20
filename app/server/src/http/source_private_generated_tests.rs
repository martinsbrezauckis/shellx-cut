use super::{serve_source, AppState};
use axum::{
    extract::{Path as AssetPath, State},
    http::{HeaderMap, StatusCode},
};
use cut_core::{Actor, Asset};
use record_recovery::{
    CaptureStart, CheckpointFacts, ManifestOwner, MediaFacts, RecoveryReceipt, RecoveryState,
};
use serde_json::json;

fn asset(path: &std::path::Path) -> Asset {
    Asset {
        full_file_digest: None,
        path: path.to_string_lossy().into_owned(),
        hash: cut_core::hash_file(path).unwrap(),
        probe: None,
        transcript: None,
        perception: None,
        proxy: None,
        filmstrip: None,
    }
}

async fn source_status(state: &AppState, id: &str) -> StatusCode {
    let mut headers = HeaderMap::new();
    headers.insert(axum::http::header::RANGE, "bytes=0-15".parse().unwrap());
    serve_source(State(state.clone()), AssetPath(id.to_owned()), headers)
        .await
        .status()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_stream_accepts_only_proven_title_in_default_private_projects() {
    let home = crate::userdata::shellx_cut_home().unwrap();
    crate::userdata::create_private_state_home_at(&home).unwrap();
    let projects = home.join("Projects");
    std::fs::create_dir_all(&projects).unwrap();
    let root = tempfile::Builder::new()
        .prefix("source-stream-title-")
        .tempdir_in(&projects)
        .unwrap();
    let project = root.path().join("default.cutproj");
    let state = AppState::new();
    let created = crate::dispatch::dispatch(
        &state,
        "project.create",
        json!({"name":"default", "dir":project}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let added = crate::dispatch::dispatch(
        &state,
        "title.add",
        json!({"text":"Private project title", "range_ms":[0,1000], "preset":"title_card"}),
        Actor::system(),
    )
    .await;
    if added
        .error
        .as_ref()
        .is_some_and(|error| error.code == cut_core::error_codes::TOOL_MISSING)
    {
        eprintln!("skipped: ffmpeg not found");
        return;
    }
    assert!(added.ok, "{:?}", added.error);
    let id = added.result.unwrap()["asset_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        source_status(&state, &id).await,
        StatusCode::PARTIAL_CONTENT
    );

    // A project registry entry and matching hash cannot grant private-state
    // media access without an engine-origin title binding.
    let private_media = root.path().join("private.mp4");
    std::fs::write(
        &private_media,
        include_bytes!("../../assets/first-edit-sample.mp4"),
    )
    .unwrap();
    let forged_title = project.join("titles/title_forged.mov");
    std::fs::write(
        &forged_title,
        include_bytes!("../../assets/first-edit-sample.mp4"),
    )
    .unwrap();
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .project
            .assets
            .insert("private".into(), asset(&private_media));
        store
            .project
            .assets
            .insert("forged".into(), asset(&forged_title));
    }
    assert_eq!(source_status(&state, "private").await, StatusCode::CONFLICT);
    assert_eq!(source_status(&state, "forged").await, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_stream_accepts_only_proven_recording_in_default_private_projects() {
    let home = crate::userdata::shellx_cut_home().unwrap();
    crate::userdata::create_private_state_home_at(&home).unwrap();
    let projects = home.join("Projects");
    std::fs::create_dir_all(&projects).unwrap();
    let root = tempfile::Builder::new()
        .prefix("source-stream-recording-")
        .tempdir_in(&projects)
        .unwrap();
    let project = root.path().join("default.cutproj");
    let state = AppState::new();
    let created = crate::dispatch::dispatch(
        &state,
        "project.create",
        json!({"name":"default", "dir":project}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    let capture = project.join("cache/screen_record/cap_normal");
    std::fs::create_dir_all(&capture).unwrap();
    let mut owner =
        ManifestOwner::begin(&capture, CaptureStart::new("cap_normal", 15_000)).unwrap();
    let checkpoint = owner.begin_segment(0, 0).unwrap();
    std::fs::write(&checkpoint, b"native checkpoint").unwrap();
    owner
        .publish(
            0,
            &checkpoint,
            CheckpointFacts {
                start_ms: 0,
                end_ms: 1000,
                event_offset_ms: 0,
                audio_offset_ms: None,
            },
            MediaFacts {
                duration_ms: 1000,
                decoded_video_frames: 30,
                has_audio: false,
                width: Some(1920),
                height: Some(1080),
                codec_name: Some("h264".into()),
                avg_frame_rate: None,
                r_frame_rate: None,
                color: None,
            },
        )
        .unwrap();
    let source = capture.join("source.mp4");
    let staged = capture.join(".native-source-staged.mp4");
    std::fs::write(
        &staged,
        include_bytes!("../../assets/first-edit-sample.mp4"),
    )
    .unwrap();
    record_recovery::publish_verified_source(&staged, &source, owner.manifest()).unwrap();
    owner
        .publish_receipt(RecoveryReceipt {
            state: RecoveryState::Complete,
            recovered_segments: 1,
            lost_tail_ms: Some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: Some(0),
            audio_first_packet_offset_ms: None,
            source: Some("source.mp4".into()),
            note: "recording completed".into(),
        })
        .unwrap();
    std::fs::write(
        capture.join("recovered-to-timeline.json"),
        br#"{"added_unix_ms":1,"camera_checked":true}"#,
    )
    .unwrap();
    state
        .project
        .write()
        .await
        .as_mut()
        .unwrap()
        .record_import(Some("take".into()), asset(&source), Actor::system(), None)
        .unwrap();
    assert_eq!(
        source_status(&state, "take").await,
        StatusCode::PARTIAL_CONTENT
    );

    let other = root.path().join("unrelated.mp4");
    std::fs::write(&other, include_bytes!("../../assets/first-edit-sample.mp4")).unwrap();
    state
        .project
        .write()
        .await
        .as_mut()
        .unwrap()
        .project
        .assets
        .insert("unrelated".into(), asset(&other));
    assert_eq!(
        source_status(&state, "unrelated").await,
        StatusCode::CONFLICT
    );
}
