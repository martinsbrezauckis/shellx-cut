//! Exported video and animated GIF can auto-place into an otherwise empty project.
use super::*;

async fn caption_only_project(root: &std::path::Path, name: &str) -> AppState {
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":name,"dir":root.join(format!("{name}.cutproj")),"settings":{"width":320,"height":180}}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project fixture: {:?}", created.error);
    let caption = dispatch(
        &state,
        "captions.add_text",
        json!({"text":"A short caption","range_ms":[0,600]}),
        test_actor(),
    )
    .await;
    assert!(caption.ok, "caption fixture: {:?}", caption.error);
    let guard = state.project.read().await;
    let project = &guard.as_ref().unwrap().project;
    assert!(project.track("v1").unwrap().clips.is_empty());
    assert!(project.track("a1t").unwrap().clips.is_empty());
    drop(guard);
    state
}

#[tokio::test]
async fn exported_visuals_refuse_auto_placement_into_locked_empty_video() {
    exported_visuals_refuse_auto_placement_into_locked_empty_video_case().await;
}

pub(super) async fn exported_visuals_refuse_auto_placement_into_locked_empty_video_case() {
    for (verb, args) in [
        (
            "export.range",
            json!({"range_ms":[0,500],"to_asset":true,"preset":"draft"}),
        ),
        (
            "export.gif",
            json!({"range_ms":[0,500],"fps":8,"width":160,"to_asset":true}),
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let open =
            caption_only_project(root.path(), &format!("{}-open", verb.replace('.', "-"))).await;
        let locked =
            caption_only_project(root.path(), &format!("{}-locked", verb.replace('.', "-"))).await;
        let lock = dispatch(
            &locked,
            "edit.track_lock",
            json!({"track":"v1","on":true}),
            test_actor(),
        )
        .await;
        assert!(lock.ok, "lock fixture: {:?}", lock.error);
        let successful = dispatch(&open, verb, args.clone(), test_actor()).await;
        assert!(
            successful.ok,
            "{verb} unlocked export: {:?}",
            successful.error
        );
        let open_job = successful.result.unwrap()["job_id"]
            .as_str()
            .expect("export import job")
            .to_owned();
        let open_record = wait_job(&open, &open_job, 60).await;
        assert_eq!(
            open_record.state,
            crate::jobs::JobState::Done,
            "{verb} unlocked import: {:?}",
            open_record.error
        );
        let open_guard = open.project.read().await;
        assert!(
            !open_guard
                .as_ref()
                .unwrap()
                .project
                .track("v1")
                .unwrap()
                .clips
                .is_empty(),
            "{verb} did not place unlocked export"
        );
        drop(open_guard);
        let refused = dispatch(&locked, verb, args, test_actor()).await;
        assert!(
            refused.ok,
            "{verb} locked export itself failed before import: {:?}",
            refused.error
        );
        let locked_job = refused.result.unwrap()["job_id"]
            .as_str()
            .expect("locked export import job")
            .to_owned();
        let record = wait_job(&locked, &locked_job, 60).await;
        assert_eq!(
            record.state,
            crate::jobs::JobState::Failed,
            "{verb} auto-placed on a locked track"
        );
        let error = record.error.expect("locked placement error");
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
        let locked_guard = locked.project.read().await;
        assert!(
            locked_guard
                .as_ref()
                .unwrap()
                .project
                .track("v1")
                .unwrap()
                .clips
                .is_empty(),
            "{verb} changed locked timeline"
        );
    }
}
