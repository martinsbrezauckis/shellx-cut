//! Lock admission for media placement routes with a local, valid edit target.

use super::*;

#[tokio::test]
async fn detach_audio_refuses_its_locked_destination_and_succeeds_after_unlock() {
    detach_audio_refuses_its_locked_destination_and_succeeds_after_unlock_case().await;
}

pub(super) async fn detach_audio_refuses_its_locked_destination_and_succeeds_after_unlock_case() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"detach-lock", "dir":root.path().join("detach-lock.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project setup: {:?}", created.error);
    {
        let mut guard = state.project.write().await;
        guard
            .as_mut()
            .unwrap()
            .record_import(
                Some("a1".into()),
                cut_core::Asset {
                    full_file_digest: None,
                    path: "/fixture/linked.mp4".into(),
                    hash: "sha256:linked".into(),
                    probe: Some(json!({"kind":"video", "duration_ms":4_000, "has_audio":true})),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                test_actor(),
                None,
            )
            .unwrap();
    }
    let inserted = dispatch(
        &state,
        "edit.insert",
        json!({"asset":"a1", "track":"v1", "at_ms":0, "src_range_ms":[0,2_000], "ripple":false}),
        test_actor(),
    )
    .await;
    assert!(inserted.ok, "video setup: {:?}", inserted.error);
    let clip = inserted.result.unwrap()["clip_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"a1t", "on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "destination lock setup: {:?}", locked.error);
    let (before, log) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        (store.project.clone(), store.log.read_all().unwrap())
    };
    let args = json!({"clip":clip});
    let refused = dispatch(&state, "edit.detach_audio", args.clone(), test_actor()).await;
    assert!(!refused.ok, "detach audio placed into locked a1t");
    let error = refused.error.unwrap();
    assert_eq!(error.code, "conflict", "{error:?}");
    assert!(
        error.cause.contains("a1t") && error.cause.contains("locked"),
        "{error:?}"
    );
    assert!(error.suggested_action.as_deref().is_some_and(|action| action.contains("edit.track_lock") && action.contains("on:false")), "{error:?}");
    {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        assert_eq!(store.project, before, "refusal changed project");
        assert_eq!(store.log.read_all().unwrap(), log, "refusal appended an op");
    }
    let unlocked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"a1t", "on":false}),
        test_actor(),
    )
    .await;
    assert!(unlocked.ok, "unlock setup: {:?}", unlocked.error);
    let applied = dispatch(&state, "edit.detach_audio", args, test_actor()).await;
    assert!(applied.ok, "detach after unlock: {:?}", applied.error);
    assert_eq!(applied.result.as_ref().unwrap()["detached"], true);
    let guard = state.project.read().await;
    let track = guard.as_ref().unwrap().project.track("a1t").unwrap();
    assert_eq!(track.clips.len(), 1, "unlocked destination received audio");
}

#[tokio::test]
async fn generated_image_refuses_a_locked_placement_and_applies_after_unlock() {
    generated_image_refuses_a_locked_placement_and_applies_after_unlock_case().await;
}

pub(super) async fn generated_image_refuses_a_locked_placement_and_applies_after_unlock_case() {
    let _env = JUDGE_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _agent_env = lock_agent_cli_env();
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"generated-lock", "dir":root.path().join("generated-lock.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project setup: {:?}", created.error);
    let fixture = root.path().join("generated.png");
    let ffmpeg = std::env::var("SHELLX_CUT_FFMPEG")
        .or_else(|_| std::env::var("FFMPEG_BIN"))
        .unwrap_or_else(|_| "ffmpeg".to_string());
    let rendered = std::process::Command::new(ffmpeg)
        .args([
            "-nostats",
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=green:s=320x240",
            "-frames:v",
            "1",
        ])
        .arg(&fixture)
        .status()
        .expect("ffmpeg present");
    assert!(rendered.success(), "generate a valid local image fixture");
    let _fake_cli = generation_cli::FakeGenerationCli::install(
        root.path(),
        generation_cli::FakeGenerationCliConfig::copying(fixture),
    );
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1", "on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "lock setup: {:?}", locked.error);
    let (before, log) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        (store.project.clone(), store.log.read_all().unwrap())
    };
    let args = json!({"prompt":"local image for locked track", "provider":"codex", "kind":"image", "timeout_ms":30000,
        "placement":{"mode":"insert", "track":"v1", "at_ms":0, "duration_ms":1200}});
    let refused = dispatch(&state, "assets.generate", args.clone(), test_actor()).await;
    assert!(!refused.ok, "assets.generate admitted a locked placement");
    let error = refused.error.unwrap();
    assert_eq!(error.code, "conflict", "{error:?}");
    assert!(
        error.cause.contains("v1") && error.cause.contains("locked"),
        "{error:?}"
    );
    assert!(
        error
            .suggested_action
            .as_deref()
            .is_some_and(|action| action.contains("edit.track_lock")),
        "{error:?}"
    );
    {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        assert_eq!(store.project, before, "refusal changed project");
        assert_eq!(store.log.read_all().unwrap(), log, "refusal appended an op");
    }
    let unlocked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1", "on":false}),
        test_actor(),
    )
    .await;
    assert!(unlocked.ok, "unlock setup: {:?}", unlocked.error);
    let queued = dispatch(&state, "assets.generate", args, test_actor()).await;
    assert!(queued.ok, "generation after unlock: {:?}", queued.error);
    let job_id = queued.result.as_ref().unwrap()["job_id"].as_str().unwrap();
    let finished = wait_job(&state, job_id, 30).await;
    assert_eq!(
        finished.state,
        crate::jobs::JobState::Done,
        "{:?}",
        finished.error
    );
    assert_eq!(
        finished.result.as_ref().unwrap()["placement"]["state"],
        "applied"
    );
    let guard = state.project.read().await;
    assert_eq!(
        guard
            .as_ref()
            .unwrap()
            .project
            .track("v1")
            .unwrap()
            .clips
            .len(),
        1
    );
}

#[tokio::test]
async fn assemble_broll_reports_locked_insert_and_places_after_unlock() {
    assemble_broll_reports_locked_insert_and_places_after_unlock_case().await;
}

pub(super) async fn assemble_broll_reports_locked_insert_and_places_after_unlock_case() {
    let _test_lock = transition_test_support::transition_gate_test_lock()
        .lock()
        .await;
    let root = tempfile::tempdir().unwrap();
    let search_dir = root.path().join("search");
    std::fs::create_dir_all(&search_dir).unwrap();
    let source = search_dir.join("pinned-broll.mp4");
    let maintained =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/first-edit-sample.mp4");
    std::fs::copy(maintained, source).expect("copy valid video fixture");
    let state = AppState::new();
    transition_test_support::allow_slow_worker_stop(&state);
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"broll-lock", "dir":root.path().join("broll-lock.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project setup: {:?}", created.error);
    let added = dispatch(
        &state,
        "edit.add_track",
        json!({"kind":"video", "id":"broll"}),
        test_actor(),
    )
    .await;
    assert!(added.ok, "track setup: {:?}", added.error);
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"broll", "on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "lock setup: {:?}", locked.error);
    let args = json!({"slots":[{"query":"pinned-broll", "at_ms":100, "duration_ms":500}], "provider":"local_folder", "kind":"video", "dir":search_dir});
    let refused = tokio::time::timeout(
        std::time::Duration::from_secs(45),
        dispatch(&state, "assemble.broll", args.clone(), test_actor()),
    )
    .await
    .expect("locked assembly completed");
    assert!(refused.ok, "assemble.broll wrapper: {:?}", refused.error);
    let result = refused.result.unwrap();
    assert_eq!(result["status"], "failed", "{result}");
    assert_eq!(result["failed_step"], "edit.insert", "{result}");
    assert_eq!(result["error"]["code"], "conflict", "{result}");
    assert!(
        result["error"]["cause"]
            .as_str()
            .is_some_and(|cause| cause.contains("broll") && cause.contains("locked")),
        "{result}"
    );
    assert!(
        result["error"]["suggested_action"]
            .as_str()
            .is_some_and(|action| action.contains("edit.track_lock")),
        "{result}"
    );
    {
        let guard = state.project.read().await;
        assert!(
            guard
                .as_ref()
                .unwrap()
                .project
                .track("broll")
                .unwrap()
                .clips
                .is_empty(),
            "locked b-roll track received a clip"
        );
    }
    let unlocked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"broll", "on":false}),
        test_actor(),
    )
    .await;
    assert!(unlocked.ok, "unlock setup: {:?}", unlocked.error);
    let applied = tokio::time::timeout(
        std::time::Duration::from_secs(45),
        dispatch(&state, "assemble.broll", args, test_actor()),
    )
    .await
    .expect("unlocked assembly completed");
    assert!(
        applied.ok,
        "assemble.broll after unlock: {:?}",
        applied.error
    );
    assert_eq!(
        applied.result.as_ref().unwrap()["status"],
        "ok",
        "{:?}",
        applied.result
    );
    let placed = &applied.result.as_ref().unwrap()["placed"][0];
    assert_eq!(placed["at_ms"], 100);
    assert_eq!(placed["duration_ms"], 500);
    let clip_id = placed["clip_id"].as_str().expect("inserted clip id");
    let asset_id = placed["asset_id"].as_str().expect("inserted asset id");
    let guard = state.project.read().await;
    let clips = &guard
        .as_ref()
        .unwrap()
        .project
        .track("broll")
        .unwrap()
        .clips;
    assert_eq!(
        clips.len(),
        2,
        "the insert at 100 ms includes a gap and media clip"
    );
    let cut_core::Clip::Gap(gap) = &clips[0] else {
        panic!("the first clip must be the 100 ms gap")
    };
    assert_eq!(gap.duration_ms, 100);
    let cut_core::Clip::Media(media) = &clips[1] else {
        panic!("b-roll media clip missing after unlock")
    };
    assert_eq!(media.id, clip_id);
    assert_eq!(media.asset, asset_id);
    assert_eq!([media.src_in_ms, media.src_out_ms], [0, 500]);
}
