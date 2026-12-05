//! Unit tests of title_remake.rs: the words a person reads (the path rules are
//! tested in title_movie_path_tests.rs).
use super::*;

#[test]
fn a_person_reads_the_title_text_or_the_shape() {
    assert_eq!(
        overlay_name(&json!({"text": "TITLE 147"})),
        "the title 'TITLE 147'"
    );
    assert_eq!(overlay_name(&json!({"shape": "arrow"})), "the arrow shape");
    assert_eq!(overlay_name(&json!({})), "a title");
    let error = not_drawn("the title 'TITLE 147'", "x", "y");
    assert!(error
        .message
        .starts_with("the title 'TITLE 147' could not be drawn: its rendered file is missing"));
    assert!(!error.message.contains("asset"), "never an internal id");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regenerated_title_with_new_bytes_keeps_its_engine_origin_proof() {
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let dir = root.path().join("title.cutproj");
    let made = dispatch(
        &state,
        "project.create",
        json!({"name":"title", "dir":dir}),
        Actor::system(),
    )
    .await;
    assert!(made.ok, "{:?}", made.error);
    let made = dispatch(
        &state,
        "title.add",
        json!({"text":"Proof", "range_ms":[0,1000], "preset":"title_card"}),
        Actor::system(),
    )
    .await;
    if made
        .error
        .as_ref()
        .is_some_and(|e| e.code == error_codes::TOOL_MISSING)
    {
        eprintln!("skipped: ffmpeg not found");
        return;
    }
    assert!(made.ok, "{:?}", made.error);
    let id = made.result.unwrap()["asset_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (path, old_hash, binding) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        let asset = &store.project.assets[&id];
        let clip = store
            .project
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find_map(|clip| match clip {
                cut_core::Clip::Media(media) if media.asset == id => Some(media),
                _ => None,
            })
            .unwrap();
        let settings = &store.project.settings;
        let (_, spec, _) = super::super::title_proof::resolve_spec(
            &store.log.read_all().unwrap(),
            (settings.width, settings.height, settings.fps),
            &clip.id,
        )
        .unwrap();
        (
            asset.path.clone(),
            asset.hash.clone(),
            super::super::title_proof::title_binding(&id, &spec),
        )
    };
    let path_buf = std::path::PathBuf::from(&path);
    let mut bytes = std::fs::read(&path_buf).unwrap();
    bytes.push(0); // A later renderer may change bytes without changing the saved asset hash.
    std::fs::write(&path_buf, bytes).unwrap();
    assert_ne!(cut_core::hash_file(&path_buf).unwrap(), old_hash);
    cut_media::cache_trust::remember_bound(&path_buf, &binding);
    assert_eq!(
        super::super::title_proof::trusted_title_source(&state, &dir, &path, &old_hash).await,
        Some(path_buf.canonicalize().unwrap())
    );
    assert!(
        crate::dispatch::verified_asset_record(&state, &dir, &path, &old_hash)
            .await
            .is_ok(),
        "the shared source verifier must accept this exact engine-drawn title"
    );
}
