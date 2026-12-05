//! Wrapper routes preserve the locked-track refusal from the real edit they invoke.
use super::*;

async fn project_with_clip(name: &str) -> (tempfile::TempDir, AppState) {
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
        let store = guard.as_mut().unwrap();
        store
            .record_import(
                Some("a1".into()),
                cut_core::Asset {
                    full_file_digest: None,
                    path: "/fixture/clip.mp4".into(),
                    hash: "sha256:clip".into(),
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

async fn lock_v1(state: &AppState) {
    let result = dispatch(
        state,
        "edit.track_lock",
        json!({"track":"v1","on":true}),
        test_actor(),
    )
    .await;
    assert!(result.ok, "lock fixture: {:?}", result.error);
}

fn assert_lock_error(error: &cut_core::CutError, verb: &str) {
    assert_eq!(error.code, error_codes::CONFLICT, "{verb}: {error:?}");
    assert!(
        error.cause.contains("v1") && error.cause.contains("locked"),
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
async fn comment_apply_reports_its_guarded_edit_failure() {
    comment_apply_reports_its_guarded_edit_failure_case().await;
}

pub(super) async fn comment_apply_reports_its_guarded_edit_failure_case() {
    let (_open_root, open) = project_with_clip("comment-open").await;
    let (_locked_root, locked) = project_with_clip("comment-locked").await;
    for state in [&open, &locked] {
        let added = dispatch(
            state,
            "comment.add",
            json!({"at_ms":500,"text":"remove this clip"}),
            test_actor(),
        )
        .await;
        assert!(added.ok, "comment fixture: {:?}", added.error);
        let id = added.result.unwrap()["comment"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .project
            .comments
            .iter_mut()
            .find(|comment| comment.id == id)
            .unwrap()
            .draft = Some(json!({
            "verbs":[{"verb":"edit.split","args":{"track":"v1","at_ms":500}}],
            "rationale":"remove the selected clip","confidence":1.0
        }));
    }
    lock_v1(&locked).await;
    let args = json!({"comment_id":"cm1"});
    let success = dispatch(&open, "comment.apply", args.clone(), test_actor()).await;
    assert!(success.ok, "comment.apply unlocked: {:?}", success.error);
    let success = success.result.unwrap();
    assert_eq!(success["status"], "addressed");
    assert_eq!(success["applied"][0]["ok"], true);
    let before = {
        let guard = locked.project.read().await;
        guard.as_ref().unwrap().project.clone()
    };
    let refusal = dispatch(&locked, "comment.apply", args, test_actor()).await;
    assert!(
        refusal.ok,
        "comment.apply must report inner failure: {:?}",
        refusal.error
    );
    let result = refusal.result.unwrap();
    assert_eq!(result["status"], "failed");
    assert_eq!(result["failed_verb"], "edit.split");
    let error: cut_core::CutError =
        serde_json::from_value(result["applied"][0]["error"].clone()).unwrap();
    assert_lock_error(&error, "comment.apply");
    let guard = locked.project.read().await;
    assert_eq!(
        guard.as_ref().unwrap().project.tracks,
        before.tracks,
        "comment.apply changed locked timeline"
    );
}

#[tokio::test]
async fn plugins_call_passes_through_the_inner_matte_guard() {
    plugins_call_passes_through_the_inner_matte_guard_case().await;
}

pub(super) async fn plugins_call_passes_through_the_inner_matte_guard_case() {
    if private_home::run_with_private_home("dispatch::tests::locked_track_classification::locked_track_classification_routes_more::plugins_call_passes_through_the_inner_matte_guard") { return; }
    let (_open_root, open) = project_with_clip("plugin-open").await;
    let (_locked_root, locked) = project_with_clip("plugin-locked").await;
    for state in [&open, &locked] {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        let cut_core::Clip::Media(clip) = &mut store.project.track_mut("v1").unwrap().clips[0]
        else {
            panic!("media clip fixture")
        };
        clip.matte = Some(cut_core::ClipMatte {
            mode: cut_core::MatteMode::Replace,
            model: cut_core::MatteModel::Rvm,
            bg: Some(cut_core::MatteBg::Color {
                color: "black".into(),
            }),
            quality: cut_core::MatteQuality::Good,
            seed: None,
        });
    }
    lock_v1(&locked).await;
    let args =
        json!({"plugin":"matte-runtime","verb":"edit.matte","args":{"clip":"c1","enabled":false}});
    let success = dispatch(&open, "plugins.call", args.clone(), test_actor()).await;
    assert!(success.ok, "plugins.call unlocked: {:?}", success.error);
    assert_eq!(success.result.as_ref().unwrap()["result"]["ok"], true);
    let before = {
        let guard = locked.project.read().await;
        guard.as_ref().unwrap().project.clone()
    };
    let refusal = dispatch(&locked, "plugins.call", args, test_actor()).await;
    assert!(!refusal.ok, "plugins.call did not propagate inner refusal");
    assert_lock_error(&refusal.error.unwrap(), "plugins.call");
    let guard = locked.project.read().await;
    assert_eq!(
        guard.as_ref().unwrap().project.tracks,
        before.tracks,
        "plugins.call changed locked timeline"
    );
}
