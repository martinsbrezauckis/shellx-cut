//! High-level routes with real unlocked controls and locked destination refusals.
use super::*;

async fn video_project(name: &str) -> (tempfile::TempDir, AppState) {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":name,"dir":root.path().join(format!("{name}.cutproj"))}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project fixture: {:?}", created.error);
    {
        let mut guard = state.project.write().await;
        guard
            .as_mut()
            .unwrap()
            .record_import(
                Some("a1".into()),
                cut_core::Asset {
                    full_file_digest: None,
                    path: "/fixture/video.mp4".into(),
                    hash: "sha256:video".into(),
                    probe: Some(json!({"kind":"video","duration_ms":2000})),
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
        json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,1000],"ripple":false}),
        test_actor(),
    )
    .await;
    assert!(inserted.ok, "clip fixture: {:?}", inserted.error);
    (root, state)
}

async fn lock_track(state: &AppState, track: &str) {
    let result = dispatch(
        state,
        "edit.track_lock",
        json!({"track":track,"on":true}),
        test_actor(),
    )
    .await;
    assert!(result.ok, "lock fixture: {:?}", result.error);
}

fn assert_locked_error(error: &cut_core::CutError, track: &str, verb: &str) {
    assert_eq!(error.code, error_codes::CONFLICT, "{verb}: {error:?}");
    assert!(
        error.cause.contains(track) && error.cause.contains("locked"),
        "{verb}: {error:?}"
    );
    assert!(
        error
            .suggested_action
            .as_deref()
            .unwrap_or_default()
            .contains("edit.track_lock"),
        "{verb}: {error:?}"
    );
}

#[tokio::test]
async fn recipe_run_reports_a_locked_edit_stage() {
    recipe_run_reports_a_locked_edit_stage_case().await;
}

pub(super) async fn recipe_run_reports_a_locked_edit_stage_case() {
    let (_open_root, open) = video_project("recipe-open").await;
    let (_locked_root, locked) = video_project("recipe-locked").await;
    lock_track(&locked, "v1").await;
    let args = json!({"name":"area-privacy-mask","args":{"clip":"c1"},"policy":"run"});
    let successful = dispatch(&open, "recipe.run", args.clone(), test_actor()).await;
    assert!(
        successful.ok,
        "recipe.run unlocked admission: {:?}",
        successful.error
    );
    let open_job = successful.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let open_record = wait_job(&open, &open_job, 30).await;
    assert_eq!(
        open_record.state,
        crate::jobs::JobState::Done,
        "recipe.run unlocked: {:?}",
        open_record.error
    );
    assert_eq!(open_record.result.as_ref().unwrap()["status"], "completed");
    let before = {
        let guard = locked.project.read().await;
        guard.as_ref().unwrap().project.tracks.clone()
    };
    let refused = dispatch(&locked, "recipe.run", args, test_actor()).await;
    assert!(
        refused.ok,
        "recipe.run locked admission: {:?}",
        refused.error
    );
    let job = refused.result.unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let record = wait_job(&locked, &job, 30).await;
    assert_eq!(
        record.state,
        crate::jobs::JobState::Failed,
        "recipe.run locked did not fail"
    );
    let report = record.result.expect("failed recipe report");
    assert_eq!(report["status"], "failed");
    let inner_error: cut_core::CutError =
        serde_json::from_value(report["stage_results"][0]["error"].clone()).unwrap();
    assert_locked_error(&inner_error, "v1", "recipe.run");
    let guard = locked.project.read().await;
    assert_eq!(
        guard.as_ref().unwrap().project.tracks,
        before,
        "recipe.run changed locked timeline"
    );
}

#[tokio::test]
async fn captions_translate_replace_refuses_locked_caption_track() {
    captions_translate_replace_refuses_locked_caption_track_case().await;
}

pub(super) async fn captions_translate_replace_refuses_locked_caption_track_case() {
    let _env = lock_agent_cli_env();
    let root = tempfile::tempdir().unwrap();
    let subtitles = root.path().join("source.srt");
    std::fs::write(&subtitles, "1\n00:00:01,000 --> 00:00:02,000\nHello\n").unwrap();
    let runner = root.path().join("fake_translate.py");
    std::fs::write(&runner,"import json,sys\njson.load(sys.stdin)\nprint(json.dumps({'translations':['Hola'],'model':'fixture','backend':'opus-mt'}))\n").unwrap();
    let old_py = std::env::var_os("TRANSLATE_RUNNER_PY");
    let old_script = std::env::var_os("TRANSLATE_RUNNER_SCRIPT");
    std::env::set_var(
        "TRANSLATE_RUNNER_PY",
        find_python_on_path().expect("fixture Python"),
    );
    std::env::set_var("TRANSLATE_RUNNER_SCRIPT", &runner);
    let open = AppState::new();
    let locked = AppState::new();
    for (state, name) in [(&open, "translate-open"), (&locked, "translate-locked")] {
        let created = dispatch(
            state,
            "project.create",
            json!({"name":name,"dir":root.path().join(format!("{name}.cutproj"))}),
            test_actor(),
        )
        .await;
        assert!(created.ok, "project fixture: {:?}", created.error);
        let imported = dispatch(
            state,
            "captions.import",
            json!({"path":subtitles}),
            test_actor(),
        )
        .await;
        assert!(imported.ok, "caption fixture: {:?}", imported.error);
    }
    lock_track(&locked, "cap1").await;
    let args = json!({"source_track":"cap1","source_lang":"en","target_lang":"es","backend":"local","mode":"replace"});
    let success = dispatch(&open, "captions.translate", args.clone(), test_actor()).await;
    assert!(
        success.ok,
        "captions.translate unlocked: {:?}",
        success.error
    );
    assert!(success.op_ids.as_ref().is_some_and(|ids| !ids.is_empty()));
    let before = {
        let guard = locked.project.read().await;
        guard.as_ref().unwrap().project.tracks.clone()
    };
    let refusal = dispatch(&locked, "captions.translate", args, test_actor()).await;
    assert!(!refusal.ok, "captions.translate changed locked captions");
    assert_locked_error(&refusal.error.unwrap(), "cap1", "captions.translate");
    let guard = locked.project.read().await;
    assert_eq!(
        guard.as_ref().unwrap().project.tracks,
        before,
        "captions.translate changed locked captions"
    );
    match old_py {
        Some(value) => std::env::set_var("TRANSLATE_RUNNER_PY", value),
        None => std::env::remove_var("TRANSLATE_RUNNER_PY"),
    }
    match old_script {
        Some(value) => std::env::set_var("TRANSLATE_RUNNER_SCRIPT", value),
        None => std::env::remove_var("TRANSLATE_RUNNER_SCRIPT"),
    }
}

fn tiny_video(path: &std::path::Path) {
    let status = std::process::Command::new(cut_media::toolpath::ffmpeg())
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=160x90:r=25:d=1",
            "-an",
            "-c:v",
            "mpeg4",
        ])
        .arg(path)
        .status()
        .expect("fixture ffmpeg");
    assert!(status.success(), "fixture video generation failed");
}

async fn empty_project(root: &std::path::Path, name: &str) -> AppState {
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":name,"dir":root.join(format!("{name}.cutproj"))}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project fixture: {:?}", created.error);
    state
}

async fn assert_autoplace_result(state: &AppState, job_id: &str, locked: bool, verb: &str) {
    let record = wait_job(state, job_id, 60).await;
    let guard = state.project.read().await;
    let video = guard.as_ref().unwrap().project.track("v1").unwrap();
    if locked {
        assert_eq!(
            record.state,
            crate::jobs::JobState::Failed,
            "{verb}: locked import job did not fail"
        );
        assert_locked_error(&record.error.expect("locked job error"), "v1", verb);
        assert!(video.clips.is_empty(), "{verb} placed media on locked v1");
    } else {
        assert!(
            !video.clips.is_empty(),
            "{verb} did not place media on unlocked v1: {:?}",
            record.error
        );
        assert_ne!(
            record.state,
            crate::jobs::JobState::Failed,
            "{verb} unlocked job failed: {:?}",
            record.error
        );
    }
}

#[tokio::test]
async fn media_import_job_refuses_automatic_placement_on_locked_video() {
    media_import_job_refuses_automatic_placement_on_locked_video_case().await;
}

pub(super) async fn media_import_job_refuses_automatic_placement_on_locked_video_case() {
    let root = tempfile::tempdir().unwrap();
    let media = root.path().join("fixture.mp4");
    tiny_video(&media);
    let open = empty_project(root.path(), "media-open").await;
    let locked = empty_project(root.path(), "media-locked").await;
    lock_track(&locked, "v1").await;
    for (state, should_lock) in [(&open, false), (&locked, true)] {
        let started = dispatch(
            state,
            "media.import",
            json!({"path":media,"proxy":false}),
            test_actor(),
        )
        .await;
        assert!(started.ok, "media.import admission: {:?}", started.error);
        let job = started.result.unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_autoplace_result(state, &job, should_lock, "media.import").await;
    }
}

#[tokio::test]
async fn library_add_to_project_job_refuses_automatic_placement_on_locked_video() {
    library_add_to_project_job_refuses_automatic_placement_on_locked_video_case().await;
}

pub(super) async fn library_add_to_project_job_refuses_automatic_placement_on_locked_video_case() {
    if private_home::run_with_private_home("dispatch::tests::locked_track_classification::locked_track_classification_routes_final::library_add_to_project_job_refuses_automatic_placement_on_locked_video") {return;}
    let root = tempfile::tempdir().unwrap();
    let media = root.path().join("library-fixture.mp4");
    tiny_video(&media);
    let added = dispatch(
        &AppState::new(),
        "library.add",
        json!({"path":media}),
        test_actor(),
    )
    .await;
    assert!(added.ok, "library.add fixture: {:?}", added.error);
    let library_id = added.result.unwrap()["item"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let open = empty_project(root.path(), "library-open").await;
    let locked = empty_project(root.path(), "library-locked").await;
    lock_track(&locked, "v1").await;
    for (state, should_lock) in [(&open, false), (&locked, true)] {
        let started = dispatch(
            state,
            "library.add_to_project",
            json!({"id":library_id}),
            test_actor(),
        )
        .await;
        assert!(
            started.ok,
            "library.add_to_project admission: {:?}",
            started.error
        );
        let job = started.result.unwrap()["job_id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_autoplace_result(state, &job, should_lock, "library.add_to_project").await;
    }
}

#[tokio::test]
async fn translate_refuses_to_create_style_used_by_locked_nested_caption() {
    let _env = lock_agent_cli_env();
    let root = tempfile::tempdir().unwrap();
    let subtitles = root.path().join("source.srt");
    std::fs::write(&subtitles, "1\n00:00:01,000 --> 00:00:02,000\nHello\n").unwrap();
    let runner = root.path().join("fake_translate.py");
    std::fs::write(&runner, "import json,sys\njson.load(sys.stdin)\nprint(json.dumps({'translations':['Hola'],'model':'fixture','backend':'opus-mt'}))\n").unwrap();
    let old_py = std::env::var_os("TRANSLATE_RUNNER_PY");
    let old_script = std::env::var_os("TRANSLATE_RUNNER_SCRIPT");
    std::env::set_var(
        "TRANSLATE_RUNNER_PY",
        find_python_on_path().expect("fixture Python"),
    );
    std::env::set_var("TRANSLATE_RUNNER_SCRIPT", &runner);
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"translate-nested","dir":root.path().join("translate-nested.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let imported = dispatch(
        &state,
        "captions.import",
        json!({"path":subtitles}),
        test_actor(),
    )
    .await;
    assert!(imported.ok, "{:?}", imported.error);
    {
        let mut guard = state.project.write().await;
        let project = &mut guard.as_mut().unwrap().project;
        let mut nested = project.track("cap1").unwrap().clone();
        nested.id = "nested-captions".into();
        nested.locked = true;
        for clip in &mut nested.clips {
            if let cut_core::Clip::Caption(caption) = clip {
                caption.style_ref = Some("xlate_es".into());
            }
        }
        project.nests.push(cut_core::Nest {
            id: "nest1".into(),
            name: Some("Interview".into()),
            tracks: vec![nested],
        });
        project.caption_styles.remove("xlate_es");
    }
    let before = serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap();
    let response = dispatch(&state, "captions.translate", json!({"source_track":"cap1","source_lang":"en","target_lang":"es","backend":"local","mode":"track"}), test_actor()).await;
    match old_py {
        Some(value) => std::env::set_var("TRANSLATE_RUNNER_PY", value),
        None => std::env::remove_var("TRANSLATE_RUNNER_PY"),
    }
    match old_script {
        Some(value) => std::env::set_var("TRANSLATE_RUNNER_SCRIPT", value),
        None => std::env::remove_var("TRANSLATE_RUNNER_SCRIPT"),
    }
    let error = response.error.expect("locked nested caption style");
    assert_eq!(error.code, error_codes::CONFLICT);
    assert!(error.cause.contains("nested-captions"));
    assert_eq!(
        before,
        serde_json::to_vec(&state.project.read().await.as_ref().unwrap().project).unwrap()
    );
}
