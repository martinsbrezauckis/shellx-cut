use super::*;
use crate::dispatch::dispatch;
use cut_core::{Actor, Asset};
use serde_json::json;
use std::fs;

async fn setup_project_with_asset(
    root: &Path,
    asset_id: &str,
    file_name: &str,
    bytes: &[u8],
) -> (AppState, PathBuf, PathBuf, String) {
    let project_dir = root.join("proj.cutproj");
    let media_path = root.join(file_name);
    fs::write(&media_path, bytes).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let hash = cut_core::hash_file(&media_path).unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "proj", "dir": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .record_import(
                Some(asset_id.into()),
                Asset {
                    full_file_digest: None,
                    path: media_path.to_string_lossy().into_owned(),
                    hash: hash.clone(),
                    probe: None,
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
    }
    (state, project_dir, media_path, hash)
}

#[tokio::test]
async fn same_length_and_time_is_zero_full_reads_and_touched_mtime_hashes_once() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, media_path, hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    let old_ctime = system_time_to_nanos_for_test(
        std::time::SystemTime::now() - std::time::Duration::from_secs(120),
    );
    state
        .source_verdicts
        .age_test_ctime_to(&media_path, old_ctime);

    assert_eq!(state.source_verdicts.hash_reads(), 0);
    let (p1, h1) = verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(h1, hash);
    assert_eq!(p1, media_path.canonicalize().unwrap());
    assert_eq!(
        state.source_verdicts.hash_reads(),
        1,
        "cold asset requires 1 full hash check"
    );

    // Repeated calls with same length and mtime perform 0 full hash reads.
    for _ in 0..5 {
        let (_, h) = verified_asset_info(&state, "a1").await.unwrap();
        assert_eq!(h, hash);
    }
    assert_eq!(state.source_verdicts.hash_reads(), 1);

    // Touch mtime without changing bytes: 1 full read, then remembered as Unchanged, 0 reads after.
    let touched = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(touched)
        .unwrap();
    state
        .source_verdicts
        .age_test_ctime_to(&media_path, system_time_to_nanos_for_test(touched));

    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(
        state.source_verdicts.hash_reads(),
        2,
        "mtime touch triggers exactly 1 full hash read"
    );
    for _ in 0..5 {
        verified_asset_info(&state, "a1").await.unwrap();
    }
    assert_eq!(
        state.source_verdicts.hash_reads(),
        2,
        "re-cached Unchanged must do 0 reads afterwards"
    );
}

#[tokio::test]
async fn changed_bytes_hash_once_then_refuse_with_zero_reads_and_conflict() {
    let root = tempfile::tempdir().unwrap();
    let (state, project_dir, media_path, hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    let old_ctime = system_time_to_nanos_for_test(
        std::time::SystemTime::now() - std::time::Duration::from_secs(120),
    );
    state
        .source_verdicts
        .age_test_ctime_to(&media_path, old_ctime);
    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), 1);

    // Replace bytes on disk (different content, distinct mtime/length/ctime).
    let later = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
    fs::write(&media_path, b"modified-media-bytes-on-disk").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(later)
        .unwrap();
    state
        .source_verdicts
        .age_test_ctime_to(&media_path, system_time_to_nanos_for_test(later));

    let err = verified_asset_info(&state, "a1")
        .await
        .expect_err("changed bytes must be refused");
    assert_eq!(err.code, error_codes::CONFLICT);
    assert!(err.cause.contains("clip.mp4"), "{err:?}");
    assert!(
        err.suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("media.relink")),
        "{err:?}"
    );
    assert_eq!(state.source_verdicts.hash_reads(), 2);

    // Subsequent calls return the same refusal with 0 full hash reads.
    for _ in 0..4 {
        let again = verified_asset_info(&state, "a1").await.unwrap_err();
        assert_eq!(again.code, error_codes::CONFLICT);
        assert_eq!(again.cause, err.cause);
    }
    assert_eq!(state.source_verdicts.hash_reads(), 2);

    // Pinned verified_asset_record also hits the cached Changed verdict with 0 reads.
    let pinned = verified_asset_record(&state, &project_dir, &media_path.to_string_lossy(), &hash)
        .await
        .unwrap_err();
    assert_eq!(pinned.code, error_codes::CONFLICT);
    assert_eq!(state.source_verdicts.hash_reads(), 2);
}

#[tokio::test]
async fn analysis_asset_info_refuses_changed_bytes_before_reader_can_open_them() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    fs::write(&media_path, b"different bytes on disk").unwrap();
    let err = crate::dispatch::asset_info(&state, "a1")
        .await
        .expect_err("analysis readers must refuse a changed file");
    assert_eq!(err.code, error_codes::CONFLICT);
    assert!(err.cause.contains("clip.mp4"), "{err:?}");
    assert!(err
        .suggested_action
        .as_deref()
        .is_some_and(|s| s.contains("media.relink")));
}

#[tokio::test]
async fn foreign_title_named_media_needs_the_same_source_verdict() {
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("project.cutproj");
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"project", "dir":project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let titles = project_dir.join("titles");
    fs::create_dir_all(&titles).unwrap();
    let source = titles.join("title_deadbeef.mov");
    fs::write(&source, b"original foreign media").unwrap();
    let hash = cut_core::hash_file(&source).unwrap();
    {
        let mut guard = state.project.write().await;
        guard
            .as_mut()
            .unwrap()
            .record_import(
                Some("a1".into()),
                Asset {
                    full_file_digest: None,
                    path: "titles/title_deadbeef.mov".into(),
                    hash,
                    probe: None,
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
    }
    verified_asset_info(&state, "a1").await.unwrap();
    fs::write(&source, b"changed foreign media").unwrap();
    let error = verified_asset_info(&state, "a1").await.unwrap_err();
    assert_eq!(error.code, error_codes::CONFLICT, "{error:?}");
    assert!(error.message.contains("changed since it was added"));
    let checked = dispatch(
        &state,
        "media.check",
        json!({"asset":"a1"}),
        Actor::system(),
    )
    .await;
    assert!(checked.ok, "{:?}", checked.error);
    assert_eq!(checked.result.unwrap()["assets"][0]["changed"], true);
}

#[tokio::test]
async fn public_analysis_verbs_refuse_changed_source_before_external_tools() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    fs::write(&media_path, b"different bytes on disk").unwrap();
    let cases = [
        ("media.probe", json!({"asset":"a1"})),
        ("media.waveform", json!({"asset":"a1"})),
        ("media.transcribe", json!({"asset":"a1"})),
        ("media.perception", json!({"asset":"a1"})),
        ("media.diarize", json!({"asset":"a1"})),
        ("media.index", json!({"asset":"a1"})),
        ("media.filmstrip", json!({"asset":"a1"})),
        ("verify.loudness", json!({"asset":"a1"})),
        ("verify.scopes", json!({"asset":"a1","at_ms":0})),
    ];
    for (verb, args) in cases {
        let reply = dispatch(&state, verb, args, Actor::system()).await;
        let err = reply.error.expect("changed source must refuse analysis");
        assert_eq!(err.code, error_codes::CONFLICT, "{verb}: {err:?}");
        assert!(
            err.message.contains("changed since it was added"),
            "{verb}: {err:?}"
        );
        assert!(err.cause.contains("clip.mp4"), "{verb}: {err:?}");
        assert!(
            err.suggested_action
                .as_deref()
                .is_some_and(|s| s.contains("media.relink")),
            "{verb}: {err:?}"
        );
    }
}

#[tokio::test]
async fn timeline_analysis_and_edit_samplers_refuse_changed_source() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    {
        let mut project = state.project.write().await;
        project
            .as_mut()
            .unwrap()
            .project
            .assets
            .get_mut("a1")
            .unwrap()
            .probe = Some(json!({
            "kind":"video", "duration_ms":2000, "has_video":true, "has_audio":true,
            "width":640, "height":360
        }));
    }
    let mut clips = Vec::new();
    for at_ms in [0, 1000] {
        let inserted = dispatch(
            &state,
            "edit.insert",
            json!({
                "asset":"a1", "track":"v1", "at_ms":at_ms, "src_range_ms":[0,1000]
            }),
            Actor::system(),
        )
        .await;
        assert!(inserted.ok, "{:?}", inserted.error);
        clips.push(
            inserted.result.unwrap()["clip_id"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
    }
    fs::write(&media_path, b"different bytes on disk").unwrap();
    let cases = [
        ("verify.scopes", json!({"at_ms":100})),
        (
            "edit.track",
            json!({"clip":clips[0].clone(),"point":[0.5,0.5]}),
        ),
        ("edit.redact", json!({"clip":clips[0].clone(),"faces":true})),
        (
            "edit.redact",
            json!({"clip":clips[0].clone(),"ocr_auto":true}),
        ),
        ("edit.multicam_sync", json!({"clips":clips.clone()})),
        (
            "edit.color_match",
            json!({"clip":clips[0].clone(),"reference":clips[1].clone()}),
        ),
        ("edit.auto_balance", json!({"clip":clips[0].clone()})),
        ("edit.matte", json!({"clip":clips[0].clone()})),
    ];
    for (verb, args) in cases {
        let reply = dispatch(&state, verb, args, Actor::system()).await;
        let err = reply
            .error
            .expect("changed source must refuse timeline analysis");
        assert_eq!(err.code, error_codes::CONFLICT, "{verb}: {err:?}");
        assert!(
            err.message.contains("changed since it was added"),
            "{verb}: {err:?}"
        );
        assert!(
            err.suggested_action
                .as_deref()
                .is_some_and(|s| s.contains("media.relink")),
            "{verb}: {err:?}"
        );
    }
}

#[tokio::test]
async fn changed_source_has_one_health_state_and_is_excluded_from_online_bin() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    verified_asset_info(&state, "a1").await.unwrap();
    fs::write(&media_path, b"different bytes on disk").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    state
        .source_verdicts
        .age_test_ctime_to(&media_path, system_time_to_nanos_for_test(old));

    let checked = dispatch(&state, "media.check", json!({}), Actor::system()).await;
    assert!(checked.ok, "{:?}", checked.error);
    let checked = checked.result.unwrap();
    assert_eq!(checked["changed_count"], 1);
    assert_eq!(checked["offline_count"], 0);
    assert_eq!(checked["assets"][0]["changed"], true);
    assert!(checked["assets"][0]["suggested_action"]
        .as_str()
        .unwrap()
        .contains("media.relink"));

    let health = dispatch(&state, "project.health", json!({}), Actor::system()).await;
    assert!(health.ok, "{:?}", health.error);
    let health = health.result.unwrap();
    assert_eq!(health["media"]["page"]["changed_count"], 1);
    assert_eq!(health["media"]["assets"][0]["source"], "changed");
    assert!(
        !health
            .to_string()
            .contains(&root.path().display().to_string()),
        "health must stay path-free"
    );

    let saved = dispatch(
        &state,
        "media.bin_save",
        json!({"name":"Online","offline":false}),
        Actor::system(),
    )
    .await;
    assert!(saved.ok, "{:?}", saved.error);
    let bins = dispatch(&state, "media.bin_list", json!({}), Actor::system()).await;
    assert!(bins.ok, "{:?}", bins.error);
    let bins = bins.result.unwrap();
    assert_eq!(bins["bins"][0]["changed_skipped"], 1);
    assert_eq!(bins["bins"][0]["match_count"], 0);
}

#[tokio::test]
async fn media_check_reports_fresh_changed_bytes_without_persisting_unsafe_stat() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    fs::write(&media_path, b"different bytes on disk immediately").unwrap();
    let checked = dispatch(
        &state,
        "media.check",
        json!({"asset":"a1"}),
        Actor::system(),
    )
    .await;
    assert!(checked.ok, "{:?}", checked.error);
    let checked = checked.result.unwrap();
    assert_eq!(checked["changed_count"], 1);
    assert_eq!(checked["assets"][0]["changed"], true);
    assert!(checked["assets"][0]["cause"]
        .as_str()
        .unwrap()
        .contains("clip.mp4"));
    assert_eq!(
        state.source_verdicts.entry_count(),
        0,
        "fresh stat must not be remembered"
    );
}

#[tokio::test]
async fn unchecked_first_open_source_is_pending_without_a_relink_warning() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, _media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    let health = dispatch(&state, "project.health", json!({}), Actor::system()).await;
    assert!(health.ok, "{:?}", health.error);
    let health = health.result.unwrap();
    assert_eq!(health["media"]["page"]["changed_count"], 0);
    assert_eq!(health["media"]["assets"][0]["source"], "available");
    assert!(health["media"]["assets"][0].get("cause").is_none());
    let checked = dispatch(
        &state,
        "media.check",
        json!({"asset":"a1"}),
        Actor::system(),
    )
    .await;
    assert!(checked.ok, "{:?}", checked.error);
    let checked = checked.result.unwrap();
    assert_eq!(checked["changed_count"], 0);
    assert_eq!(checked["assets"][0]["changed"], false);
    assert_eq!(checked["assets"][0]["unverified"], false);
    assert!(checked["assets"][0].get("cause").is_none());
}

#[tokio::test]
async fn unverified_record_is_reported_as_attention_without_pretending_file_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, _media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    {
        let mut project = state.project.write().await;
        project
            .as_mut()
            .unwrap()
            .project
            .assets
            .get_mut("a1")
            .unwrap()
            .hash
            .clear();
    }
    let checked = dispatch(
        &state,
        "media.check",
        json!({"asset":"a1"}),
        Actor::system(),
    )
    .await;
    assert!(checked.ok, "{:?}", checked.error);
    let checked = checked.result.unwrap();
    let row = &checked["assets"][0];
    assert_eq!(row["exists"], true);
    assert_eq!(row["unverified"], true);
    assert_eq!(checked["offline_count"], 1);
    assert!(row.get("readable").is_none());
    assert!(row.get("modified_ms").is_none());
    assert!(row["suggested_action"]
        .as_str()
        .unwrap()
        .contains("media.relink"));
    let health = dispatch(&state, "project.health", json!({}), Actor::system()).await;
    assert!(health.ok, "{:?}", health.error);
    let health = health.result.unwrap();
    assert_eq!(health["media"]["assets"][0]["source"], "offline");
    assert_eq!(health["media"]["page"]["offline"], 1);
}

#[tokio::test]
async fn sequence_index_marks_changed_clip_as_issue_without_calling_it_missing() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    {
        let mut project = state.project.write().await;
        let store = project.as_mut().unwrap();
        store.project.assets.get_mut("a1").unwrap().probe = Some(json!({
            "kind":"video", "duration_ms":2000, "has_video":true, "has_audio":false,
            "width":640, "height":360
        }));
    }
    let inserted = dispatch(
        &state,
        "edit.insert",
        json!({
            "asset":"a1", "track":"v1", "at_ms":0, "src_range_ms":[0,1000]
        }),
        Actor::system(),
    )
    .await;
    assert!(inserted.ok, "{:?}", inserted.error);
    verified_asset_info(&state, "a1").await.unwrap();
    fs::write(&media_path, b"different bytes on disk").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    state
        .source_verdicts
        .age_test_ctime_to(&media_path, system_time_to_nanos_for_test(old));
    let checked = dispatch(&state, "media.check", json!({}), Actor::system()).await;
    assert_eq!(checked.result.unwrap()["changed_count"], 1);
    let indexed = dispatch(
        &state,
        "project.sequence_index",
        json!({"status":"issues"}),
        Actor::system(),
    )
    .await;
    assert!(indexed.ok, "{:?}", indexed.error);
    let indexed = indexed.result.unwrap();
    assert_eq!(indexed["results"][0]["asset"], "a1");
    assert_eq!(indexed["results"][0]["changed"], true);
    assert_eq!(indexed["results"][0]["offline"], false);
    assert_eq!(indexed["results"][0]["issues"], json!(["changed"]));
}

#[tokio::test]
async fn relink_refuses_a_confirmed_action_after_project_switch() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"original-media-bytes").await;
    let first = dispatch(&state, "project.state", json!({}), Actor::system()).await;
    let origin = first.result.unwrap()["project_identity"]["origin_path_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = dispatch(
        &state,
        "project.create",
        json!({"name":"other", "dir": root.path().join("other.cutproj")}),
        Actor::system(),
    )
    .await;
    assert!(second.ok, "{:?}", second.error);
    let reply = dispatch(
        &state,
        "media.relink",
        json!({"asset":"a1", "path":media_path, "expected_origin_path_sha256":origin}),
        Actor::system(),
    )
    .await;
    let err = reply.error.expect("stale confirmation must refuse");
    assert_eq!(err.code, error_codes::CONFLICT, "{err:?}");
    assert!(err.message.contains("open project changed"), "{err:?}");
    assert!(err.cause.contains("different open project"), "{err:?}");
    assert!(
        err.suggested_action
            .as_deref()
            .is_some_and(|s| s.contains("Relink")),
        "{err:?}"
    );
}

#[tokio::test]
async fn use_current_relative_source_warns_when_shorter_and_clears_old_derivatives() {
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("project.cutproj");
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"project","dir":project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let media_dir = project_dir.join("media");
    fs::create_dir_all(&media_dir).unwrap();
    let source = media_dir.join("clip.mp4");
    fs::write(
        &source,
        include_bytes!("../../../assets/first-edit-sample.mp4"),
    )
    .unwrap();
    let hash = cut_core::hash_file(&source).unwrap();
    let probe = serde_json::to_value(cut_media::probe_source(&source).unwrap()).unwrap();
    {
        let mut project = state.project.write().await;
        let store = project.as_mut().unwrap();
        store
            .record_import(
                Some("a1".into()),
                Asset {
                    full_file_digest: None,
                    path: "media/clip.mp4".into(),
                    hash,
                    probe: Some(probe),
                    transcript: Some("receipts/a1.words.json".into()),
                    perception: None,
                    proxy: Some("proxies/a1.mp4".into()),
                    filmstrip: Some("filmstrip/a1.jpg".into()),
                },
                Actor::system(),
                None,
            )
            .unwrap();
    }
    let inserted = dispatch(
        &state,
        "edit.insert",
        json!({"asset":"a1","track":"v1","at_ms":0,"src_range_ms":[0,1000]}),
        Actor::system(),
    )
    .await;
    assert!(inserted.ok, "{:?}", inserted.error);
    let clip_id = inserted.result.unwrap()["clip_id"]
        .as_str()
        .unwrap()
        .to_owned();
    verified_asset_info(&state, "a1").await.unwrap();
    let origin = dispatch(&state, "project.state", json!({}), Actor::system())
        .await
        .result
        .unwrap()["project_identity"]["origin_path_sha256"]
        .as_str()
        .unwrap()
        .to_owned();

    let shorter = media_dir.join("shorter.mp4");
    let status = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&source)
        .args(["-t", "0.1", "-c", "copy"])
        .arg(&shorter)
        .status()
        .unwrap();
    assert!(status.success(), "short fixture must encode");
    assert!(
        cut_media::probe_source(&shorter)
            .unwrap()
            .duration_ms
            .unwrap_or(0)
            < 1000
    );
    fs::copy(&shorter, &source).unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
    fs::OpenOptions::new()
        .write(true)
        .open(&source)
        .unwrap()
        .set_modified(old)
        .unwrap();
    state
        .source_verdicts
        .age_test_ctime_to(&source, system_time_to_nanos_for_test(old));
    let checked = dispatch(
        &state,
        "media.check",
        json!({"asset":"a1"}),
        Actor::system(),
    )
    .await;
    assert_eq!(checked.result.unwrap()["changed_count"], 1);

    let relinked = dispatch(
        &state,
        "media.relink",
        json!({
            "asset":"a1", "use_current_path":true, "expected_origin_path_sha256":origin
        }),
        Actor::system(),
    )
    .await;
    assert!(relinked.ok, "{:?}", relinked.error);
    assert_eq!(relinked.result.as_ref().unwrap()["derived_cleared"], true);
    assert!(relinked.warnings.as_ref().is_some_and(|warnings| warnings
        .iter()
        .any(|w| w.code == "relink_shorter_than_used")));
    {
        let project = state.project.read().await;
        let store = project.as_ref().unwrap();
        let asset = &store.project.assets["a1"];
        assert!(asset.transcript.is_none());
        assert!(asset.proxy.is_none());
        assert!(asset.filmstrip.is_none());
        assert!(
            store.project.find_clip(&clip_id).is_some(),
            "timeline cut remains"
        );
    }
    let settled = dispatch(
        &state,
        "media.check",
        json!({"asset":"a1"}),
        Actor::system(),
    )
    .await;
    assert_eq!(settled.result.unwrap()["changed_count"], 0);
}

#[tokio::test]
async fn missing_file_is_classified_missing_and_refused_with_conflict() {
    let root = tempfile::tempdir().unwrap();
    let (state, _project_dir, media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "gone.mp4", b"bytes").await;
    fs::remove_file(&media_path).unwrap();

    let err = verified_asset_info(&state, "a1")
        .await
        .expect_err("missing file must refuse");
    assert_eq!(err.code, error_codes::CONFLICT);
    assert!(err.message.contains("gone.mp4"), "{err:?}");
    assert!(err.cause.contains("gone.mp4"), "{err:?}");
    assert!(
        err.suggested_action
            .as_deref()
            .is_some_and(|a| a.contains("media.relink")),
        "{err:?}"
    );
    assert_eq!(state.source_verdicts.hash_reads(), 0);
    let (_, entry) = state.source_verdicts.get_by_asset_id("a1").unwrap();
    assert_eq!(entry.kind, VerdictKind::Missing);
}

#[tokio::test]
async fn changed_during_check_refuses_and_remembers_nothing() {
    let root = tempfile::tempdir().unwrap();
    let (state, project_dir, media_path, hash) =
        setup_project_with_asset(root.path(), "a1", "raced.mp4", b"initial-bytes").await;
    let canonical = media_path.canonicalize().unwrap();

    let later = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
    install_after_hash_hook(
        canonical.clone(),
        Box::new(move |path| {
            fs::write(path, b"raced-concurrent-write").unwrap();
            fs::OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(later)
                .unwrap();
        }),
    );

    let err = verified_asset_info(&state, "a1")
        .await
        .expect_err("TOCTOU race must refuse");
    assert_eq!(err.code, error_codes::CONFLICT);
    assert!(err.message.contains("changed while"), "{err:?}");
    assert_eq!(state.source_verdicts.hash_reads(), 1);
    assert!(
        state.source_verdicts.get_by_asset_id("a1").is_none(),
        "nothing may be remembered in memory after TOCTOU refusal"
    );
    assert!(
        state
            .source_verdicts
            .lookup_local(&project_dir, &canonical, &hash)
            .is_none(),
        "nothing may be remembered in the local index after TOCTOU refusal"
    );

    // Next check without mutation hashes once and records Changed honestly.
    let err2 = verified_asset_info(&state, "a1").await.unwrap_err();
    assert_eq!(err2.code, error_codes::CONFLICT);
    assert!(err2.message.contains("changed since"), "{err2:?}");
    assert_eq!(state.source_verdicts.hash_reads(), 2);
}

#[tokio::test]
async fn unusable_hash_and_state_home_are_refused_before_hashing() {
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join("proj.cutproj");
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "proj", "dir": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);

    let normal = root.path().join("normal.mp4");
    fs::write(&normal, b"media").unwrap();

    let state_home_file = crate::userdata::shellx_cut_home()
        .unwrap()
        .join("secret.mp4");
    fs::create_dir_all(state_home_file.parent().unwrap()).unwrap();
    fs::write(&state_home_file, b"private-state").unwrap();
    let state_home_hash = cut_core::hash_file(&state_home_file).unwrap();

    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .record_import(
                Some("unusable".into()),
                Asset {
                    full_file_digest: None,
                    path: normal.to_string_lossy().into_owned(),
                    hash: String::new(),
                    probe: None,
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
        store
            .record_import(
                Some("private".into()),
                Asset {
                    full_file_digest: None,
                    path: state_home_file.to_string_lossy().into_owned(),
                    hash: state_home_hash,
                    probe: None,
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
    }

    let err_unusable = verified_asset_info(&state, "unusable").await.unwrap_err();
    assert_eq!(err_unusable.code, error_codes::CONFLICT);
    assert!(err_unusable
        .cause
        .contains("no import record that can be checked"));
    assert_eq!(
        state
            .source_verdicts
            .get_by_asset_id("unusable")
            .unwrap()
            .1
            .kind,
        VerdictKind::UnverifiedRecord
    );

    let err_private = verified_asset_info(&state, "private").await.unwrap_err();
    assert_eq!(err_private.code, error_codes::CONFLICT);
    assert!(err_private.cause.contains("private data folder"));
    assert_eq!(state.source_verdicts.hash_reads(), 0);
}

#[cfg(unix)]
#[test]
fn special_pipe_source_is_rejected_without_opening_it() {
    use std::os::unix::ffi::OsStrExt;
    const CHILD: &str = "SHELLX_CUT_VERIFIED_ASSET_PIPE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let root = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "dispatch::media::verified_asset::tests::special_pipe_source_is_rejected_without_opening_it",
                "--nocapture",
            ])
            .env(CHILD, root.path())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "pipe check child failed");
                return;
            }
            if std::time::Instant::now() >= deadline {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("verified_asset_record opened a pipe instead of refusing it");
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    let root = PathBuf::from(std::env::var_os(CHILD).unwrap());
    let pipe = root.join("source.pipe");
    let c_name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_name.as_ptr(), 0o600) }, 0);

    let verdicts = SourceVerdicts::default();
    let err = verify_source_sync(
        &verdicts,
        &root,
        Some("a1"),
        &pipe.to_string_lossy(),
        "sha256:0000000000000000000000000000000000000000000000000000000000000000",
        false,
    )
    .unwrap_err();
    assert_eq!(err.code, error_codes::CONFLICT);
    assert_eq!(verdicts.hash_reads(), 0);
}

#[tokio::test]
async fn project_folder_contains_nothing_of_source_verdict() {
    let root = tempfile::tempdir().unwrap();
    let (state, project_dir, media_path, _hash) =
        setup_project_with_asset(root.path(), "a1", "clip.mp4", b"clean-bytes").await;

    verified_asset_info(&state, "a1").await.unwrap();
    let later = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
    fs::write(&media_path, b"dirty-bytes").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(later)
        .unwrap();
    let _ = verified_asset_info(&state, "a1").await.unwrap_err();

    fn walk_assert_no_verdict(dir: &Path) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(
                !name.contains("verdict"),
                "unexpected verdict file in project: {}",
                path.display()
            );
            if path.is_dir() {
                walk_assert_no_verdict(&path);
            } else if let Ok(text) = fs::read_to_string(&path) {
                for needle in ["source-verdicts", "source_verdicts", "mtime_nanos"] {
                    assert!(
                        !text.contains(needle),
                        "project file {} leaked verdict marker {needle}",
                        path.display()
                    );
                }
            }
        }
    }
    walk_assert_no_verdict(&project_dir);
}

#[cfg(unix)]
#[tokio::test]
async fn repointed_symlink_to_same_length_and_mtime_is_rechecked_and_changed() {
    let root = tempfile::tempdir().unwrap();
    let target_a = root.path().join("target_a.mp4");
    let target_b = root.path().join("target_b.mp4");
    let link_path = root.path().join("link.mp4");
    let bytes_a = b"original-bytes-01";
    let bytes_b = b"replaced-bytes-02";
    assert_eq!(bytes_a.len(), bytes_b.len());

    let old_mtime = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    fs::write(&target_a, bytes_a).unwrap();
    fs::write(&target_b, bytes_b).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&target_a)
        .unwrap()
        .set_modified(old_mtime)
        .unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&target_b)
        .unwrap()
        .set_modified(old_mtime)
        .unwrap();
    std::os::unix::fs::symlink(&target_a, &link_path).unwrap();

    let project_dir = root.path().join("proj.cutproj");
    let hash = cut_core::hash_file(&link_path).unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "proj", "dir": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .record_import(
                Some("a1".into()),
                Asset {
                    full_file_digest: None,
                    path: link_path.to_string_lossy().into_owned(),
                    hash,
                    probe: None,
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
    }

    let old_ctime = system_time_to_nanos_for_test(old_mtime);
    state
        .source_verdicts
        .age_test_ctime_to(&target_a, old_ctime);
    state
        .source_verdicts
        .age_test_ctime_to(&target_b, old_ctime);

    let (p1, _) = verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(p1, target_a.canonicalize().unwrap());
    assert_eq!(state.source_verdicts.hash_reads(), 1);

    // Repoint the symlink to target_b (same length and mtime, different bytes).
    fs::remove_file(&link_path).unwrap();
    std::os::unix::fs::symlink(&target_b, &link_path).unwrap();

    let err = verified_asset_info(&state, "a1")
        .await
        .expect_err("repointed symlink to different file with same len+mtime must refuse");
    assert_eq!(err.code, error_codes::CONFLICT);
    assert!(err.cause.contains("changed on disk"), "{err:?}");
    assert_eq!(
        state.source_verdicts.hash_reads(),
        2,
        "repointed symlink must trigger one full hash check"
    );
    let (_, entry) = state.source_verdicts.get_by_asset_id("a1").unwrap();
    assert_eq!(entry.kind, VerdictKind::Changed);
}

#[cfg(unix)]
#[tokio::test]
async fn same_length_and_mtime_replacement_is_detected_via_inode_and_ctime() {
    let root = tempfile::tempdir().unwrap();
    let media_path = root.path().join("clip.mp4");
    let orig_bytes = b"original-bytes-01";
    let new_bytes = b"replaced-bytes-02";
    assert_eq!(orig_bytes.len(), new_bytes.len());

    let old_mtime = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    fs::write(&media_path, orig_bytes).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(old_mtime)
        .unwrap();

    let project_dir = root.path().join("proj.cutproj");
    let hash = cut_core::hash_file(&media_path).unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "proj", "dir": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .record_import(
                Some("a1".into()),
                Asset {
                    full_file_digest: None,
                    path: media_path.to_string_lossy().into_owned(),
                    hash,
                    probe: None,
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
    }

    state
        .source_verdicts
        .age_test_ctime_to(&media_path, system_time_to_nanos_for_test(old_mtime));
    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), 1);

    // 1) Replace via rename (`cp -p` style): different inode + ctime, identical length and mtime.
    let staged = root.path().join("staged.mp4");
    fs::write(&staged, new_bytes).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&staged)
        .unwrap()
        .set_modified(old_mtime)
        .unwrap();
    fs::rename(&staged, &media_path).unwrap();
    state.source_verdicts.age_test_ctime_to(
        &media_path,
        system_time_to_nanos_for_test(
            std::time::SystemTime::now() - std::time::Duration::from_secs(45),
        ),
    );

    let err = verified_asset_info(&state, "a1").await.unwrap_err();
    assert_eq!(err.code, error_codes::CONFLICT);
    assert_eq!(state.source_verdicts.hash_reads(), 2);

    // 2) In-place overwrite + reset mtime (`touch -r` style) after a brief pause so ctime advances:
    //    same inode, same length, same mtime, different ctime.
    let second_bytes = b"inplace-bytes--03";
    assert_eq!(second_bytes.len(), orig_bytes.len());
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&media_path, second_bytes).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(old_mtime)
        .unwrap();
    state.source_verdicts.age_test_ctime_to(
        &media_path,
        system_time_to_nanos_for_test(
            std::time::SystemTime::now() - std::time::Duration::from_secs(30),
        ),
    );

    let err2 = verified_asset_info(&state, "a1").await.unwrap_err();
    assert_eq!(err2.code, error_codes::CONFLICT);
    assert_eq!(state.source_verdicts.hash_reads(), 3);
}

#[tokio::test]
async fn fresh_and_future_mtime_verdicts_are_not_remembered_and_rechecked_later() {
    let root = tempfile::tempdir().unwrap();
    let media_path = root.path().join("fresh.mp4");
    fs::write(&media_path, b"fresh-bytes").unwrap();
    let canonical = media_path.canonicalize().unwrap();
    let hash = cut_core::hash_file(&canonical).unwrap();

    let project_dir = root.path().join("proj.cutproj");
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "proj", "dir": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .record_import(
                Some("a1".into()),
                Asset {
                    full_file_digest: None,
                    path: media_path.to_string_lossy().into_owned(),
                    hash: hash.clone(),
                    probe: None,
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
    }

    // 1) Fresh file (ctime < 3s ago, even if mtime is old): succeeds for this call only,
    //    remembers nothing, checked again later.
    // Unix tests fresh kernel ctime with an old camera mtime. Windows has no
    // ctime, so keep its actual mtime fresh to exercise the same exclusion.
    let old_mtime = if cfg!(windows) {
        std::time::SystemTime::now()
    } else {
        std::time::SystemTime::now() - std::time::Duration::from_secs(60)
    };
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(old_mtime)
        .unwrap();
    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), 1);
    #[cfg(unix)]
    {
        assert!(state.source_verdicts.get_by_asset_id("a1").is_none());
        assert!(state
            .source_verdicts
            .lookup_local(&project_dir, &canonical, &hash)
            .is_none());

        verified_asset_info(&state, "a1").await.unwrap();
        assert_eq!(
            state.source_verdicts.hash_reads(),
            2,
            "fresh ctime file must be checked again on the next call"
        );
    }

    // 2) Small clock differences in both directions (2s behind and 60s ahead): not remembered.
    let small_past = system_time_to_nanos_for_test(
        std::time::SystemTime::now() - std::time::Duration::from_secs(1),
    );
    #[cfg(windows)]
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(1))
        .unwrap();
    state
        .source_verdicts
        .age_test_ctime_to(&canonical, small_past);
    let reads_before_small = state.source_verdicts.hash_reads();
    verified_asset_info(&state, "a1").await.unwrap();
    assert!(state.source_verdicts.get_by_asset_id("a1").is_none());
    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), reads_before_small + 2);

    let small_future = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(small_future)
        .unwrap();
    state
        .source_verdicts
        .age_test_ctime_to(&canonical, system_time_to_nanos_for_test(small_future));
    let reads_before_small_future = state.source_verdicts.hash_reads();
    verified_asset_info(&state, "a1").await.unwrap();
    assert!(state.source_verdicts.get_by_asset_id("a1").is_none());
    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(
        state.source_verdicts.hash_reads(),
        reads_before_small_future + 2
    );

    // 3) Large future clock difference (> 10 minutes ahead): remembered on both Unix and Windows.
    let far_future = std::time::SystemTime::now() + std::time::Duration::from_secs(15 * 60);
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(far_future)
        .unwrap();
    state
        .source_verdicts
        .age_test_ctime_to(&canonical, system_time_to_nanos_for_test(far_future));
    let reads_before_far_future = state.source_verdicts.hash_reads();
    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(
        state.source_verdicts.hash_reads(),
        reads_before_far_future + 1
    );
    assert!(state.source_verdicts.get_by_asset_id("a1").is_some());
    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(
        state.source_verdicts.hash_reads(),
        reads_before_far_future + 1
    );

    // 4) Large past clock difference (>= 3s in the past): remembered and reused.
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    state
        .source_verdicts
        .age_test_ctime_to(&canonical, system_time_to_nanos_for_test(old));
    let reads_before_old = state.source_verdicts.hash_reads();
    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), reads_before_old + 1);
    assert!(state.source_verdicts.get_by_asset_id("a1").is_some());

    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(
        state.source_verdicts.hash_reads(),
        reads_before_old + 1,
        "aged file verdict must be remembered and cost 0 reads afterwards"
    );
}

fn system_time_to_nanos_for_test(time: std::time::SystemTime) -> i128 {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
        Err(err) => -(i128::try_from(err.duration().as_nanos()).unwrap_or(i128::MAX)),
    }
}

#[tokio::test]
async fn camera_2035_file_is_hashed_once_then_500_uses_read_nothing_and_edit_is_noticed() {
    let root = tempfile::tempdir().unwrap();
    let media_path = root.path().join("camera-2035.mp4");
    fs::write(&media_path, b"camera-2035-original-bytes").unwrap();
    let y2035 = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2_051_222_400);
    fs::OpenOptions::new()
        .write(true)
        .open(&media_path)
        .unwrap()
        .set_modified(y2035)
        .unwrap();
    let canonical = media_path.canonicalize().unwrap();
    let hash = cut_core::hash_file(&canonical).unwrap();

    let project_dir = root.path().join("proj-2035.cutproj");
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name": "proj-2035", "dir": project_dir}),
        Actor::system(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        store
            .record_import(
                Some("a1".into()),
                Asset {
                    full_file_digest: None,
                    path: media_path.to_string_lossy().into_owned(),
                    hash: hash.clone(),
                    probe: None,
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                },
                Actor::system(),
                None,
            )
            .unwrap();
    }

    // Without aging ctime, a just-written 2035 file on Unix is NOT remembered yet.
    verified_asset_info(&state, "a1").await.unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), 1);
    #[cfg(unix)]
    {
        verified_asset_info(&state, "a1").await.unwrap();
        assert_eq!(
            state.source_verdicts.hash_reads(),
            2,
            "file with fresh ctime must not be remembered yet"
        );
    }

    // Set old ctime (>= 3s before now) via test seam: 1 full hash, then 500 uses read nothing.
    let reads_before_cached = state.source_verdicts.hash_reads();
    let old_ctime = system_time_to_nanos_for_test(
        std::time::SystemTime::now() - std::time::Duration::from_secs(60),
    );
    state
        .source_verdicts
        .age_test_ctime_to(&canonical, old_ctime);
    verified_asset_info(&state, "a1").await.unwrap();
    // Windows already remembered the far-future mtime on its first check.
    // Only Unix gets a new stat when the ctime test seam ages the file.
    let cached_reads = reads_before_cached + u64::from(cfg!(unix));
    assert_eq!(
        state.source_verdicts.hash_reads(),
        cached_reads,
        "the rememberable 2035 stat must be checked once"
    );
    for _ in 0..500 {
        let (_, h) = verified_asset_info(&state, "a1").await.unwrap();
        assert_eq!(h, hash);
    }
    assert_eq!(
        state.source_verdicts.hash_reads(),
        cached_reads,
        "500 uses of 2035 file must read 0 bytes"
    );

    // An ordinary edit of the 2035 file is noticed immediately.
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(&media_path, b"camera-2035-edited-bytes").unwrap();
    let err = verified_asset_info(&state, "a1")
        .await
        .expect_err("ordinary edit of 2035 file must be noticed");
    assert_eq!(err.code, error_codes::CONFLICT);
    assert_eq!(state.source_verdicts.hash_reads(), cached_reads + 1);
}

#[cfg(unix)]
#[tokio::test]
async fn linked_project_folder_uses_active_pending_verdict() {
    let root = tempfile::tempdir().unwrap();
    let (state, project_dir, media_path, hash) =
        setup_project_with_asset(root.path(), "a1", "alias-media.mp4", b"alias fixture").await;
    let alias = root.path().join("project-link");
    std::os::unix::fs::symlink(&project_dir, &alias).unwrap();
    let old = system_time_to_nanos_for_test(
        std::time::SystemTime::now() - std::time::Duration::from_secs(120),
    );
    state.source_verdicts.age_test_ctime_to(&media_path, old);
    state.source_verdicts.force_recent_save_for_test();
    let canonical_project = project_dir.canonicalize().unwrap();
    let recorded = media_path.to_string_lossy();
    verified_asset_record(&state, &canonical_project, &recorded, &hash)
        .await
        .unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), 1);
    verified_asset_record(&state, &project_dir, &recorded, &hash)
        .await
        .unwrap();
    verified_asset_record(&state, &alias, &recorded, &hash)
        .await
        .unwrap();
    assert_eq!(
        state.source_verdicts.hash_reads(),
        1,
        "all paths must share the pending active verdict"
    );
    // Another project and a missing project must not use the active project's pending entry.
    let other = root.path().join("other.cutproj");
    fs::create_dir(&other).unwrap();
    verified_asset_record(&state, &other, &recorded, &hash)
        .await
        .unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), 2);
    let missing = root.path().join("missing.cutproj");
    verified_asset_record(&state, &missing, &recorded, &hash)
        .await
        .unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), 3);
    verified_asset_record(&state, &alias, &recorded, &hash)
        .await
        .unwrap();
    assert_eq!(state.source_verdicts.hash_reads(), 3);
    state.source_verdicts.flush_and_clear_async().await;
}
