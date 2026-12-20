use crate::dispatch::{dispatch, verified_asset_info};
use crate::state::AppState;
use cut_core::{Actor, Asset};
use record_recovery::{
    CaptureStart, CheckpointFacts, ManifestOwner, MediaFacts, RecoveryReceipt, RecoveryState,
};
use serde_json::json;
use std::fs;

#[tokio::test]
async fn completed_recording_in_default_private_projects_stays_online() {
    recorded_source_in_default_private_projects_stays_online("source.mp4", RecoveryState::Complete)
        .await;
}

#[tokio::test]
async fn recovered_recording_in_default_private_projects_stays_online() {
    recorded_source_in_default_private_projects_stays_online(
        "recovered.mp4",
        RecoveryState::Recovered,
    )
    .await;
}

async fn recorded_source_in_default_private_projects_stays_online(
    source_name: &str,
    recovery_state: RecoveryState,
) {
    let home = crate::userdata::shellx_cut_home().unwrap();
    crate::userdata::create_private_state_home_at(&home).unwrap();
    let projects = home.join("Projects");
    fs::create_dir_all(&projects).unwrap();
    let root = tempfile::Builder::new()
        .prefix("recording-private-home-")
        .tempdir_in(&projects)
        .unwrap();
    let project = root.path().join("default.cutproj");
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"default", "dir":project}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    let capture = project.join("cache/screen_record/cap_normal");
    fs::create_dir_all(&capture).unwrap();
    let mut owner =
        ManifestOwner::begin(&capture, CaptureStart::new("cap_normal", 15_000)).unwrap();
    let checkpoint = owner.begin_segment(0, 0).unwrap();
    fs::write(&checkpoint, b"native checkpoint").unwrap();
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
    let source = capture.join(source_name);
    let staged = capture.join(".native-source-staged.mp4");
    fs::write(&staged, b"native recorded media").unwrap();
    record_recovery::publish_verified_source(&staged, &source, owner.manifest()).unwrap();
    let is_complete = recovery_state == RecoveryState::Complete;
    owner
        .publish_receipt(RecoveryReceipt {
            state: recovery_state,
            recovered_segments: 1,
            lost_tail_ms: is_complete.then_some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: is_complete.then_some(0),
            audio_first_packet_offset_ms: None,
            source: Some(source_name.into()),
            note: "recording completed".into(),
        })
        .unwrap();
    fs::write(
        capture.join("recovered-to-timeline.json"),
        br#"{"added_unix_ms":1,"camera_checked":true}"#,
    )
    .unwrap();
    let hash = cut_core::hash_file(&source).unwrap();
    let asset = Asset {
        full_file_digest: None,
        path: source.to_string_lossy().into_owned(),
        hash: hash.clone(),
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
        .record_import(Some("a1".into()), asset, Actor::system(), None)
        .unwrap();

    assert_eq!(crate::userdata::state_home_contains(&source), Ok(true));
    let checked = verified_asset_info(&state, "a1")
        .await
        .expect("Cut's own completed take in the active default project must stay online");
    assert_eq!(checked.0, source.canonicalize().unwrap());
    assert_eq!(checked.1, hash);
    state
        .project
        .write()
        .await
        .as_mut()
        .unwrap()
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,100],"ripple":false}),
            Actor::system(),
            None,
        )
        .unwrap();
    let dest = tempfile::tempdir().unwrap();
    for format in ["folder", "file"] {
        let plan = dispatch(
            &state,
            "project.package_plan",
            json!({
                "destination": dest.path(), "name":"take-copy","format":format,
            }),
            Actor::system(),
        )
        .await;
        assert!(plan.ok, "{format} recording: {:?}", plan.error);
        assert_eq!(plan.result.unwrap()["plan"]["unique_media_count"], 1);
    }
    assert!(fs::read_dir(dest.path()).unwrap().next().is_none());

    let media = dispatch(
        &state,
        "media.check",
        json!({"asset":"a1"}),
        Actor::system(),
    )
    .await;
    assert!(media.ok, "{:?}", media.error);
    assert_eq!(media.result.unwrap()["offline_count"], 0);

    let pinned =
        crate::dispatch::verified_asset_record(&state, &project, source.to_str().unwrap(), &hash)
            .await
            .expect("a pinned render snapshot must admit the same proven take");
    assert_eq!(pinned.0, source.canonicalize().unwrap());

    let canonical = source.canonicalize().unwrap();
    assert!(super::generated_source::is_project_take(
        &project, &source, &canonical
    ));
    assert!(super::generated_source::producer_origin_matches(&canonical));
    let private_file = root.path().join("unrelated-private-source.mp4");
    fs::write(&private_file, b"private data").unwrap();
    assert!(!super::generated_source::is_project_take(
        &project,
        &private_file,
        &private_file.canonicalize().unwrap(),
    ));
    assert!(!super::generated_source::is_project_take(
        &home.join("Projects/other.cutproj"),
        &source,
        &canonical,
    ));

    // Neither a saved project journal nor an unchanged asset record can
    // approve replaced bytes once producer origin no longer matches.
    fs::write(&source, b"replaced recorded media").unwrap();
    assert!(!super::generated_source::producer_origin_matches(
        &canonical
    ));
    for format in ["folder", "file"] {
        let plan = dispatch(
            &state,
            "project.package_plan",
            json!({
                "destination": dest.path(), "name":"changed-take","format":format,
            }),
            Actor::system(),
        )
        .await;
        assert!(!plan.ok, "{format} should reject changed recording bytes");
    }
    assert!(fs::read_dir(dest.path()).unwrap().next().is_none());
    assert!(verified_asset_info(&state, "a1").await.is_err());
    let media = dispatch(
        &state,
        "media.check",
        json!({"asset":"a1"}),
        Actor::system(),
    )
    .await;
    assert!(media.ok, "{:?}", media.error);
    let result = media.result.unwrap();
    assert_eq!(result["offline_count"], 1, "{result:?}");
    assert_eq!(result["assets"][0]["unverified"], true);

    let joined = capture.join("recovered-take.mp4");
    let joined_staged = capture.join(".native-joined-staged.mp4");
    fs::write(&joined_staged, b"native muxed media").unwrap();
    super::generated_source::publish_joined_take(&joined_staged, &joined, &capture).unwrap();
    assert!(super::generated_source::is_project_take(
        &project,
        &joined,
        &joined.canonicalize().unwrap(),
    ));
    assert!(super::generated_source::producer_origin_matches(&joined));
    fs::write(&joined, b"changed muxed media").unwrap();
    assert!(!super::generated_source::producer_origin_matches(&joined));
}
