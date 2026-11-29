use super::*;

#[tokio::test]
async fn cleanup_voice_applies_chain_and_reverts_as_one_unit() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"t","dir": dir.path().join("t.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);
    // Seed an audio clip — a stub file is fine: cleanup_voice / edit.eq /
    // edit.effect validate by TRACK kind (audio), not by probing the stream.
    let media = dir.path().join("clip.mp4");
    std::fs::write(&media, b"not-really-video").unwrap();
    let r = dispatch(&state, "media.import", json!({"path": media}), test_actor()).await;
    assert!(r.ok, "{:?}", r.error);
    let r = dispatch(
        &state,
        "edit.insert",
        json!({"asset":"a1","track":"a1t","at_ms":0,"src_range_ms":[0u64,4000]}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "insert: {:?}", r.error);

    // No scope → every audio clip; default strength = medium.
    let r = dispatch(&state, "audio.cleanup_voice", json!({}), test_actor()).await;
    assert!(r.ok, "cleanup_voice: {:?}", r.error);
    let res = r.result.unwrap();
    assert_eq!(res["status"], json!("cleaned"));
    assert_eq!(res["strength"], json!("medium"));
    assert_eq!(
        res["clips"].as_array().unwrap().len(),
        1,
        "the one audio clip"
    );
    assert_eq!(res["loudness_hint"]["recommended_lufs"], json!(-16));
    let checkpoint = res["checkpoint"].as_str().unwrap().to_string();
    assert!(!checkpoint.is_empty(), "auto-checkpoint recorded");

    // The audio clip now carries eq (voice preset) + the 3-effect chain, in order.
    {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        let m = store
            .project
            .tracks
            .iter()
            .find(|t| t.kind == cut_core::TrackKind::Audio)
            .unwrap()
            .clips
            .iter()
            .find_map(|c| {
                if let cut_core::Clip::Media(m) = c {
                    Some(m)
                } else {
                    None
                }
            })
            .unwrap();
        assert!(m.eq.is_some(), "eq:voice applied");
        let kinds: Vec<&str> = m.effects.iter().map(|e| e.kind()).collect();
        assert_eq!(
            kinds,
            vec!["denoise", "gate", "compressor"],
            "the cleanup chain, in render order"
        );
    }

    // One-step revert: project.revert{to:checkpoint} undoes the WHOLE pass.
    let r = dispatch(
        &state,
        "project.revert",
        json!({"to": checkpoint}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "revert: {:?}", r.error);
    {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        let m = store
            .project
            .tracks
            .iter()
            .find(|t| t.kind == cut_core::TrackKind::Audio)
            .unwrap()
            .clips
            .iter()
            .find_map(|c| {
                if let cut_core::Clip::Media(m) = c {
                    Some(m)
                } else {
                    None
                }
            })
            .unwrap();
        assert!(m.eq.is_none(), "eq cleared by the one-step revert");
        assert!(
            m.effects.is_empty(),
            "effects cleared by the one-step revert"
        );
    }

    // An unknown strength is a structured error (fails fast, before any apply).
    let r = dispatch(
        &state,
        "audio.cleanup_voice",
        json!({"strength":"nuclear"}),
        test_actor(),
    )
    .await;
    assert!(!r.ok, "unknown strength rejected");
    let error = r.error.expect("unknown strength gives a recovery step");
    assert!(error.suggested_action.as_deref().unwrap().contains("light"));
    let error = audio_cleanup_voice(&state, json!({"strength":"nuclear"}), test_actor())
        .await
        .unwrap_err();
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Pass light, medium, or strong as strength to audio.cleanup_voice.")
    );
}

#[tokio::test]
async fn library_add_rejects_unknown_source_enum() {
    let _guard = lock_agent_cli_env();
    let old_home = std::env::var_os("HOME");
    let old_userprofile = std::env::var_os("USERPROFILE");
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("USERPROFILE", &home);
    let media = dir.path().join("tone.wav");
    let ffmpeg = std::env::var("SHELLX_CUT_FFMPEG")
        .or_else(|_| std::env::var("FFMPEG_BIN"))
        .unwrap_or_else(|_| "ffmpeg".to_string());
    let ff = std::process::Command::new(ffmpeg)
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=0.2:sample_rate=44100",
            "-ac",
            "1",
        ])
        .arg(&media)
        .status();
    if !ff.map(|s| s.success()).unwrap_or(false) {
        match old_home {
            Some(path) => std::env::set_var("HOME", path),
            None => std::env::remove_var("HOME"),
        }
        match old_userprofile {
            Some(path) => std::env::set_var("USERPROFILE", path),
            None => std::env::remove_var("USERPROFILE"),
        }
        eprintln!("ffmpeg unavailable — skipping library.add source enum test");
        return;
    }

    let state = AppState::new();
    let r = dispatch(
        &state,
        "library.add",
        json!({"path":media,"source":"plugin"}),
        test_actor(),
    )
    .await;

    match old_home {
        Some(path) => std::env::set_var("HOME", path),
        None => std::env::remove_var("HOME"),
    }
    match old_userprofile {
        Some(path) => std::env::set_var("USERPROFILE", path),
        None => std::env::remove_var("USERPROFILE"),
    }

    let e = r.error.expect("library.add must validate source");
    assert_eq!(e.code, error_codes::INVALID_ARGS);
    assert!(e.message.contains("source"), "{e:?}");
    assert!(e.suggested_action.as_deref().unwrap().contains("agent"));
    let e = library_add(&state, json!({"source":"plugin"}))
        .await
        .unwrap_err();
    assert_eq!(
        e.suggested_action.as_deref(),
        Some("Pass source as 'user' or 'agent' to library.add.")
    );
}

#[tokio::test]
async fn captions_import_refuses_too_many_cues_without_changing_timeline() {
    let dir = tempfile::tempdir().unwrap();
    let state = narrowing_fixture(dir.path()).await;
    let dense = dir.path().join("dense.vtt");
    let cue = "00:00:00.000 --> 00:00:00.001\nshort\n\n";
    std::fs::write(&dense, format!("WEBVTT\n\n{}", cue.repeat(20_001))).unwrap();
    let before = state
        .project
        .read()
        .await
        .as_ref()
        .unwrap()
        .project
        .tracks
        .clone();
    let response = dispatch(
        &state,
        "captions.import",
        json!({"path": dense}),
        test_actor(),
    )
    .await;
    assert!(!response.ok);
    let error = response.error.unwrap();
    assert_eq!(error.code, error_codes::INVALID_ARGS);
    assert!(error.message.contains("too many cues"));
    assert!(error.cause.contains("20,000"));
    assert!(error
        .suggested_action
        .as_deref()
        .is_some_and(|action| action.starts_with("Split the subtitle file")));
    assert_eq!(
        state.project.read().await.as_ref().unwrap().project.tracks,
        before
    );
}

#[tokio::test]
async fn comment_add_rejects_inverted_range() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"cm","dir": dir.path().join("cm.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);
    let r = dispatch(
        &state,
        "comment.add",
        json!({"at_ms":2000,"end_ms":1000,"text":"bad range"}),
        test_actor(),
    )
    .await;
    let error = r.error.unwrap();
    assert_eq!(error.code, error_codes::INVALID_ARGS);
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Set end_ms at or after at_ms, then add the comment again.")
    );
}

#[tokio::test]
async fn assets_fetch_local_folder_requires_search_dir_scope() {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let r = dispatch(
        &state,
        "project.create",
        json!({"name":"lf","dir": dir.path().join("lf.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(r.ok, "{:?}", r.error);

    let search_dir = dir.path().join("search");
    let outside_dir = dir.path().join("outside");
    std::fs::create_dir_all(&search_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();
    let inside = search_dir.join("inside.wav");
    let outside = outside_dir.join("outside.wav");
    std::fs::write(&inside, b"RIFF....WAVE").unwrap();
    std::fs::write(&outside, b"RIFF....WAVE").unwrap();

    let missing_dir = dispatch(
        &state,
        "assets.fetch",
        json!({"provider":"local_folder","id": inside, "kind":"audio"}),
        test_actor(),
    )
    .await;
    assert_eq!(missing_dir.error.unwrap().code, error_codes::INVALID_ARGS);

    let escaped = dispatch(
        &state,
        "assets.fetch",
        json!({"provider":"local_folder","id": outside, "kind":"audio", "dir": search_dir}),
        test_actor(),
    )
    .await;
    let error = escaped.error.unwrap();
    assert_eq!(error.code, error_codes::INVALID_ARGS);
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Choose a file inside the original searched folder, or search the file's own folder first.")
    );

    let accepted = dispatch(
        &state,
        "assets.fetch",
        json!({"provider":"local_folder","id": inside, "kind":"audio", "dir": search_dir}),
        test_actor(),
    )
    .await;
    assert!(accepted.ok, "{:?}", accepted.error);
    assert_eq!(accepted.result.unwrap()["provider"], "local_folder");
}
