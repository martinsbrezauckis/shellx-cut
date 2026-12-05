//! Request-level admission must happen before queued export/output allocation.
use super::*;
use serde_json::json;

#[tokio::test]
async fn imported_unregistered_webcam_is_refused_before_export_or_warm_polish() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("camera.cutproj");
    let outside = tempfile::tempdir().unwrap();
    let camera = outside.path().join("private.mp4");
    std::fs::write(&camera, b"unregistered private camera sentinel").unwrap();
    let state = AppState::new();
    let actor = cut_core::Actor::system();
    let created = crate::dispatch::dispatch(
        &state,
        "project.create",
        json!({"name":"camera","dir":dir}),
        actor.clone(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let cache = crate::screen_record::screen_record_cache_dir(&dir).unwrap();
    let source = dir.join("source.mp4");
    std::fs::write(&source, b"main video bytes").unwrap();
    let plan_path = dir.join("plan.json");
    let plan = crate::screen_record::plan_inputs::tests::camera_plan(&camera);
    std::fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();
    let output = dir.join("exports/refused.mp4");
    let result = screen_record_export(
        &state,
        json!({"source":source,"plan":plan_path,"path":output}),
    )
    .await;
    assert!(result.is_err());
    assert!(!output.exists());
    // A preexisting ordinary bake must not bypass media authorization.
    let key = format!(
        "{}_{}_v.mp4",
        cut_core::hash_file(&source).unwrap().replace(':', "_"),
        crate::screen_record::plan_cache_tag(&plan_path).unwrap()
    );
    let baked = cache.join(key);
    std::fs::write(&baked, b"warm bake bytes").unwrap();
    let result = crate::dispatch::dispatch(
        &state,
        "screen_record.polish",
        json!({"source":source,"plan":plan_path}),
        actor,
    )
    .await;
    assert!(!result.ok);
    assert_eq!(std::fs::read(&baked).unwrap(), b"warm bake bytes");
    assert_eq!(
        std::fs::read(&camera).unwrap(),
        b"unregistered private camera sentinel"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn imported_generated_plan_link_is_refused_before_autoedit_write() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("plan.cutproj");
    let outside = tempfile::tempdir().unwrap();
    let sentinel = outside.path().join("sentinel.json");
    std::fs::write(&sentinel, b"outside plan sentinel").unwrap();
    let state = AppState::new();
    let actor = cut_core::Actor::system();
    assert!(
        crate::dispatch::dispatch(
            &state,
            "project.create",
            json!({"name":"plan","dir":dir}),
            actor.clone()
        )
        .await
        .ok
    );
    let track = dir.join("events.json");
    std::fs::write(
        &track,
        serde_json::to_vec(&json!({"duration_ms":400,"screen_w":160,"screen_h":90,"clicks":[]}))
            .unwrap(),
    )
    .unwrap();
    let first = crate::dispatch::dispatch(
        &state,
        "screen_record.autoedit",
        json!({"track":track}),
        actor.clone(),
    )
    .await;
    assert!(first.ok, "{:?}", first.error);
    let plan = std::path::PathBuf::from(first.result.unwrap()["plan"].as_str().unwrap());
    std::fs::remove_file(&plan).unwrap();
    for target in [&sentinel, &outside.path().join("absent.json")] {
        std::os::unix::fs::symlink(target, &plan).unwrap();
        let result = crate::dispatch::dispatch(
            &state,
            "screen_record.autoedit",
            json!({"track":track}),
            actor.clone(),
        )
        .await;
        assert!(!result.ok);
        std::fs::remove_file(&plan).unwrap();
    }
    assert_eq!(std::fs::read(&sentinel).unwrap(), b"outside plan sentinel");
    assert!(!outside.path().join("absent.json").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn polish_rejects_imported_dangling_raw_and_normal_bakes_before_ffmpeg() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("bake.cutproj");
    let outside = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let actor = cut_core::Actor::system();
    assert!(
        crate::dispatch::dispatch(
            &state,
            "project.create",
            json!({"name":"bake","dir":dir}),
            actor.clone()
        )
        .await
        .ok
    );
    let source = dir.join("source.mp4");
    let plan_path = dir.join("plan.json");
    std::fs::write(&source, b"source bytes").unwrap();
    std::fs::write(
        &plan_path,
        serde_json::to_vec(&record_core::EditPlan::empty(160, 90, 400, 25.0)).unwrap(),
    )
    .unwrap();
    let cache = crate::screen_record::screen_record_cache_dir(&dir).unwrap();
    for (raw, suffix) in [(true, "raw_v"), (false, "v")] {
        let key = format!(
            "{}_{}_{suffix}.mp4",
            cut_core::hash_file(&source).unwrap().replace(':', "_"),
            crate::screen_record::plan_cache_tag(&plan_path).unwrap()
        );
        let target = outside.path().join(format!("{suffix}.mp4"));
        std::os::unix::fs::symlink(&target, cache.join(key)).unwrap();
        let result = crate::dispatch::dispatch(
            &state,
            "screen_record.polish",
            json!({"source":source,"plan":plan_path,"raw":raw}),
            actor.clone(),
        )
        .await;
        assert!(!result.ok);
        let error = result.error.unwrap();
        assert!(error
            .message
            .contains("recording work file cannot be used safely"));
        assert!(error
            .suggested_action
            .unwrap()
            .contains("Keep the project folder"));
        assert!(!target.exists());
    }
}

#[tokio::test]
async fn raw_polish_ignores_unavailable_embedded_camera_and_publishes_owned_media() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("raw.cutproj");
    let state = AppState::new();
    let actor = cut_core::Actor::system();
    assert!(
        crate::dispatch::dispatch(
            &state,
            "project.create",
            json!({"name":"raw","dir":dir}),
            actor.clone()
        )
        .await
        .ok
    );
    let source = dir.join("source.mp4");
    assert!(std::process::Command::new(cut_media::toolpath::ffmpeg())
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:size=160x90:rate=25:duration=0.4",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p"
        ])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    let plan_path = dir.join("plan.json");
    let plan =
        crate::screen_record::plan_inputs::tests::camera_plan(&dir.join("unavailable-camera.mp4"));
    std::fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();
    let result = crate::dispatch::dispatch(
        &state,
        "screen_record.polish",
        json!({"source":source,"plan":plan_path,"raw":true}),
        actor,
    )
    .await;
    assert!(result.ok, "{:?}", result.error);
    let cache = crate::screen_record::screen_record_cache_dir(&dir).unwrap();
    assert!(std::fs::read_dir(cache).unwrap().any(|entry| entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with("_raw_v.mp4")));
}

fn camera_tail_fixture(
    project: &Path,
    mode: record_recovery::RecordedCameraPresentation,
    producer_bound: bool,
) -> (PathBuf, PathBuf) {
    use record_recovery::{CaptureStart, ManifestOwner, RecoveryReceipt, RecoveryState};

    let id = "cap-baked-tail";
    let capture = project.join("cache/screen_record").join(id);
    std::fs::create_dir_all(&capture).unwrap();
    let mut owner = ManifestOwner::begin(&capture, CaptureStart::new(id, 15_000)).unwrap();
    owner.pause_start(400).unwrap();
    owner
        .pause_end_with_settings(
            800,
            Some(record_recovery::SettingsCut {
                generation: 1,
                recorded_ms: 400,
                screen_source: None,
                screen_end: Some(record_recovery::ScreenEndCause::ChoseCameraOnly),
                camera_presentation: Some(mode),
                camera_layout: None,
                camera_ended: false,
                microphone_enabled: None,
                system_audio_enabled: None,
            }),
        )
        .unwrap();
    owner
        .publish_receipt(RecoveryReceipt {
            state: RecoveryState::Complete,
            recovered_segments: 0,
            lost_tail_ms: Some(0),
            lost_tail_lower_bound_ms: 0,
            lost_tail_upper_bound_ms: Some(0),
            audio_first_packet_offset_ms: None,
            source: Some("source.mp4".into()),
            note: "fixture".into(),
        })
        .unwrap();
    let source = capture.join("source.mp4");
    if producer_bound {
        let staged = capture.join("producer-stage.mp4");
        std::fs::write(&staged, b"finalized source").unwrap();
        let manifest = record_recovery::read_manifest(&capture).unwrap();
        record_recovery::publish_verified_source(&staged, &source, &manifest).unwrap();
    } else {
        std::fs::write(&source, b"finalized source").unwrap();
    }

    let camera = capture.join("camera.mp4");
    std::fs::write(&camera, b"camera sidecar").unwrap();
    let mut plan = crate::screen_record::plan_inputs::tests::camera_plan(&camera);
    plan.webcam
        .as_mut()
        .unwrap()
        .timeline
        .push(record_core::WebcamKeyframe {
            t_ms: 600,
            visible: Some(true),
            x: None,
            y: None,
            size: None,
            shape: None,
        });
    let plan_path = capture.join("plan.json");
    std::fs::write(&plan_path, serde_json::to_vec(&plan).unwrap()).unwrap();
    (source, plan_path)
}

#[test]
fn export_inset_ends_at_the_producer_baked_camera_cut() {
    use record_recovery::RecordedCameraPresentation::{Baked, Separate};

    let project = cut_core::Project::new("camera tail", Default::default());
    for (mode, tail_visible) in [(Baked, false), (Separate, true)] {
        let dir = tempfile::tempdir().unwrap();
        let (source, plan) = camera_tail_fixture(dir.path(), mode, true);
        let (_, _, _, admitted) = resolve_export_inputs(
            dir.path(),
            &project,
            source.to_str().unwrap(),
            plan.to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(admitted.duration_ms, 1000);
        let camera = admitted.webcam.unwrap();
        assert!(camera.placement_at(399, 160, 90).visible);
        assert_eq!(camera.placement_at(400, 160, 90).visible, tail_visible);
        assert_eq!(camera.placement_at(600, 160, 90).visible, tail_visible);
    }
}

#[test]
fn export_rejects_a_baked_camera_cut_without_its_source_binding() {
    let project = cut_core::Project::new("received camera tail", Default::default());
    for producer_bound in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (source, plan) = camera_tail_fixture(
            dir.path(),
            record_recovery::RecordedCameraPresentation::Baked,
            producer_bound,
        );
        if producer_bound {
            // A well-formed journal can disagree with the producer even when
            // the finalized source and its receipt are still present.
            let capture = source.parent().unwrap();
            let journal_path = capture.join(record_recovery::MANIFEST_FILE);
            let journal = std::fs::read_to_string(&journal_path).unwrap();
            let edited = journal.replace(
                "\"camera_presentation\":\"baked\"",
                "\"camera_presentation\":\"separate\"",
            );
            assert_ne!(journal, edited);
            std::fs::write(&journal_path, edited).unwrap();
            assert_eq!(
                record_recovery::read_manifest(capture)
                    .unwrap()
                    .settings_cuts()[0]
                    .camera_presentation,
                Some(record_recovery::RecordedCameraPresentation::Separate)
            );
        }
        let result = resolve_export_inputs(
            dir.path(),
            &project,
            source.to_str().unwrap(),
            plan.to_str().unwrap(),
        );
        let error = result.expect_err("unbound journal must be refused");
        assert_eq!(error.code, error_codes::CONFLICT);
        assert!(error.cause.contains("differs from its producer record"));
    }
}

#[test]
fn export_checks_webcam_keys_before_applying_the_baked_cut() {
    let dir = tempfile::tempdir().unwrap();
    let (source, plan) = camera_tail_fixture(
        dir.path(),
        record_recovery::RecordedCameraPresentation::Baked,
        true,
    );
    let mut invalid: record_core::EditPlan =
        serde_json::from_slice(&std::fs::read(&plan).unwrap()).unwrap();
    let timeline = &mut invalid.webcam.as_mut().unwrap().timeline;
    let mut key = timeline[0];
    key.t_ms = 500;
    timeline.push(key);
    std::fs::write(&plan, serde_json::to_vec(&invalid).unwrap()).unwrap();
    let project = cut_core::Project::new("invalid camera layout", Default::default());
    let result = resolve_export_inputs(
        dir.path(),
        &project,
        source.to_str().unwrap(),
        plan.to_str().unwrap(),
    );
    let error = result.expect_err("unsorted keys must be refused");
    assert_eq!(error.code, error_codes::INVALID_ARGS);
}
