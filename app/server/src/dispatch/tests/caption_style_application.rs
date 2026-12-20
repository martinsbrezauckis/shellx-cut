use super::*;

#[tokio::test]
async fn applying_preset_with_two_targets_explains_how_to_choose_one() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, root.path(), "two-targets").await;
    let result = dispatch(
        &state,
        "captions.apply_style",
        json!({"name":"bold pop", "track":"captions", "ref":"title"}),
        test_actor(),
    )
    .await;
    let error = result.error.unwrap();
    assert_eq!(error.code, error_codes::INVALID_ARGS);
    let action = error.suggested_action.as_deref().unwrap();
    assert!(action.contains("only ref") && action.contains("only track"));
}

#[tokio::test]
async fn applying_preset_to_unstyled_and_styled_captions_is_one_undo_step() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, root.path(), "mixed-styles").await;
    let subtitles = root.path().join("unstyled.srt");
    std::fs::write(&subtitles, "1\n00:00:01,000 --> 00:00:02,000\nPlain\n").unwrap();
    let imported = dispatch(
        &state,
        "captions.import",
        json!({"path": subtitles}),
        test_actor(),
    )
    .await;
    assert!(imported.ok, "{:?}", imported.error);
    let added = dispatch(
        &state,
        "captions.add_text",
        json!({"text":"Styled", "range_ms":[3000,4000], "position":"top"}),
        test_actor(),
    )
    .await;
    assert!(added.ok, "{:?}", added.error);
    let before = state.project.read().await.as_ref().unwrap().project.clone();
    let applied = dispatch(
        &state,
        "captions.apply_style",
        json!({"name":"bold pop"}),
        test_actor(),
    )
    .await;
    assert!(applied.ok, "{:?}", applied.error);
    assert_eq!(applied.op_ids.as_ref().unwrap().len(), 1);
    let after = state.project.read().await.as_ref().unwrap().project.clone();
    let caption_refs: Vec<_> = after
        .tracks
        .iter()
        .flat_map(|t| &t.clips)
        .filter_map(|c| match c {
            cut_core::Clip::Caption(c) => c.style_ref.as_deref(),
            _ => None,
        })
        .collect();
    assert_eq!(caption_refs.len(), 2);
    assert!(caption_refs
        .iter()
        .all(|r| after.caption_styles.contains_key(*r)));
    let undone = dispatch(&state, "project.undo", json!({}), test_actor()).await;
    assert!(undone.ok, "{:?}", undone.error);
    let now = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(now.tracks, before.tracks);
    assert_eq!(now.caption_styles, before.caption_styles);
    let redone = dispatch(&state, "project.redo", json!({}), test_actor()).await;
    assert!(redone.ok, "{:?}", redone.error);
    let now = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(now.tracks, after.tracks);
    assert_eq!(now.caption_styles, after.caption_styles);
}

#[tokio::test]
async fn applying_preset_refuses_an_unstyled_locked_caption_track() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, root.path(), "locked-unstyled").await;
    let subtitles = root.path().join("unstyled.srt");
    std::fs::write(&subtitles, "1\n00:00:01,000 --> 00:00:02,000\nPlain\n").unwrap();
    let imported = dispatch(
        &state,
        "captions.import",
        json!({"path": subtitles}),
        test_actor(),
    )
    .await;
    assert!(imported.ok, "{:?}", imported.error);
    let caption_track = state
        .project
        .read()
        .await
        .as_ref()
        .unwrap()
        .project
        .tracks
        .iter()
        .find(|t| t.kind == cut_core::TrackKind::Caption)
        .unwrap()
        .id
        .clone();
    lock(&state, &caption_track).await;
    let before = state.project.read().await.as_ref().unwrap().project.clone();
    let applied = dispatch(
        &state,
        "captions.apply_style",
        json!({"name":"bold pop"}),
        test_actor(),
    )
    .await;
    assert_eq!(applied.error.unwrap().code, error_codes::CONFLICT);
    let after = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(after.tracks, before.tracks);
    assert_eq!(after.caption_styles, before.caption_styles);
}

#[tokio::test]
async fn applying_look_to_speech_track_preserves_text_card_style() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, root.path(), "speech-and-title").await;
    let subtitles = root.path().join("speech.srt");
    std::fs::write(&subtitles, "1\n00:00:01,000 --> 00:00:02,000\nSpeech\n").unwrap();
    assert!(
        dispatch(
            &state,
            "captions.import",
            json!({"path": subtitles}),
            test_actor()
        )
        .await
        .ok
    );
    assert!(
        dispatch(
            &state,
            "captions.add_text",
            json!({"text":"Title", "range_ms":[3000,4000], "position":"top"}),
            test_actor()
        )
        .await
        .ok
    );
    let before = state.project.read().await.as_ref().unwrap().project.clone();
    let target = before
        .tracks
        .iter()
        .find(|t| t.kind == cut_core::TrackKind::Caption && t.id != "txt1")
        .unwrap()
        .id
        .clone();
    let applied = dispatch(
        &state,
        "captions.apply_style",
        json!({"name":"bold pop", "track":target}),
        test_actor(),
    )
    .await;
    assert!(applied.ok, "{:?}", applied.error);
    let after = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(before.track("txt1"), after.track("txt1"));
    assert_ne!(before.track(&target), after.track(&target));
    let undo = dispatch(&state, "project.undo", json!({}), test_actor()).await;
    assert!(undo.ok, "{:?}", undo.error);
    let undone = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(before.track(&target), undone.track(&target));
}

#[tokio::test]
async fn scoped_caption_style_reuses_private_key_but_forks_a_shared_key() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, root.path(), "scoped-style-key").await;
    let subtitles = root.path().join("speech.srt");
    std::fs::write(&subtitles, "1\n00:00:01,000 --> 00:00:02,000\nSpeech\n").unwrap();
    assert!(
        dispatch(
            &state,
            "captions.import",
            json!({"path":subtitles}),
            test_actor()
        )
        .await
        .ok
    );
    let target = state
        .project
        .read()
        .await
        .as_ref()
        .unwrap()
        .project
        .tracks
        .iter()
        .find(|track| track.kind == cut_core::TrackKind::Caption && !track.clips.is_empty())
        .unwrap()
        .id
        .clone();
    let first = dispatch(
        &state,
        "captions.apply_style",
        json!({"name":"bold pop", "track":target}),
        test_actor(),
    )
    .await;
    assert!(first.ok, "{:?}", first.error);
    let first_key = first.result.as_ref().unwrap()["refs_updated"][0]
        .as_str()
        .unwrap()
        .to_string();
    let second = dispatch(
        &state,
        "captions.apply_style",
        json!({"name":"clean", "track":target}),
        test_actor(),
    )
    .await;
    assert!(second.ok, "{:?}", second.error);
    assert_eq!(
        second.result.as_ref().unwrap()["refs_updated"][0],
        first_key
    );
    let private = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(
        private.caption_styles.len(),
        1,
        "a repeated edit must not add another key"
    );

    assert!(
        dispatch(
            &state,
            "captions.add_text",
            json!({"text":"Shared title", "range_ms":[3000,4000], "style_ref":first_key}),
            test_actor()
        )
        .await
        .ok
    );
    let shared_before = state.project.read().await.as_ref().unwrap().project.clone();
    let third = dispatch(
        &state,
        "captions.apply_style",
        json!({"name":"bold pop", "track":target}),
        test_actor(),
    )
    .await;
    assert!(third.ok, "{:?}", third.error);
    let fork = third.result.as_ref().unwrap()["refs_updated"][0]
        .as_str()
        .unwrap();
    assert_ne!(fork, first_key);
    let shared_after = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(shared_after.track("txt1"), shared_before.track("txt1"));
    assert_eq!(
        shared_after.caption_styles.get(&first_key),
        shared_before.caption_styles.get(&first_key)
    );
    assert_eq!(shared_after.caption_styles.len(), 2);
    assert!(
        dispatch(&state, "project.undo", json!({}), test_actor())
            .await
            .ok
    );
    let undone = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(undone.tracks, shared_before.tracks);
    assert_eq!(undone.caption_styles, shared_before.caption_styles);
}

#[tokio::test]
async fn scoped_caption_style_forks_a_key_shared_with_a_nested_caption() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, root.path(), "nested-shared-style").await;
    let subtitles = root.path().join("speech.srt");
    std::fs::write(&subtitles, "1\n00:00:01,000 --> 00:00:02,000\nSpeech\n").unwrap();
    assert!(
        dispatch(
            &state,
            "captions.import",
            json!({"path":subtitles}),
            test_actor()
        )
        .await
        .ok
    );
    let target = state
        .project
        .read()
        .await
        .as_ref()
        .unwrap()
        .project
        .tracks
        .iter()
        .find(|track| track.kind == cut_core::TrackKind::Caption)
        .unwrap()
        .id
        .clone();
    let first = dispatch(
        &state,
        "captions.apply_style",
        json!({"name":"clean", "track":target}),
        test_actor(),
    )
    .await;
    assert!(first.ok, "{:?}", first.error);
    let shared_key = first.result.unwrap()["refs_updated"][0]
        .as_str()
        .unwrap()
        .to_string();
    {
        let mut guard = state.project.write().await;
        let project = &mut guard.as_mut().unwrap().project;
        let mut nested = project.track(&target).unwrap().clone();
        nested.id = "nested-captions".into();
        project.nests.push(cut_core::Nest {
            id: "nest1".into(),
            name: None,
            tracks: vec![nested],
        });
    }
    let before = state.project.read().await.as_ref().unwrap().project.clone();
    let applied = dispatch(
        &state,
        "captions.apply_style",
        json!({"name":"bold pop", "track":target}),
        test_actor(),
    )
    .await;
    assert!(applied.ok, "{:?}", applied.error);
    let after = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(after.nests, before.nests);
    assert_eq!(
        after.caption_styles.get(&shared_key),
        before.caption_styles.get(&shared_key)
    );
    assert_ne!(after.track(&target), before.track(&target));
    assert!(
        dispatch(&state, "project.undo", json!({}), test_actor())
            .await
            .ok
    );
    let undone = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(undone.tracks, before.tracks);
    assert_eq!(undone.caption_styles, before.caption_styles);
    {
        let mut guard = state.project.write().await;
        // The nested fixture was inserted directly, outside the op log. Undo
        // rebuilds from that log, so restore the fixture for the lock case.
        let project = &mut guard.as_mut().unwrap().project;
        project.nests = before.nests.clone();
        project.nests[0].tracks[0].locked = true;
    }
    let locked_before = state.project.read().await.as_ref().unwrap().project.clone();
    let applied = dispatch(
        &state,
        "captions.apply_style",
        json!({"name":"bold pop", "track":target}),
        test_actor(),
    )
    .await;
    assert!(applied.ok, "{:?}", applied.error);
    let locked_after = state.project.read().await.as_ref().unwrap().project.clone();
    assert_eq!(locked_after.nests, locked_before.nests);
    assert_eq!(
        locked_after.caption_styles.get(&shared_key),
        locked_before.caption_styles.get(&shared_key)
    );
}
