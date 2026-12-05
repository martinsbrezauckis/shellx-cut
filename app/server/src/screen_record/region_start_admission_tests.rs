//! Behavioral admission tests. No test can acquire a native capture owner.
use super::region_geometry_source::RegionDisplayGeometry;
use super::region_selection::{
    self, NativeMonitorIdentity, NativeRegionCrop, RegionSelectionValue,
};
use super::region_selection_value::RegionSelectionBinding;
use super::start_test_owner::{start_region_test, TestRegionStartBehavior};
use super::*;
use crate::state::AppState;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

fn displays() -> Vec<RegionDisplayGeometry> {
    vec![RegionDisplayGeometry::fake(
        "display-a",
        "geometry-current",
        1920,
        1080,
    )]
}

fn exact() -> Value {
    json!({"region":{"monitor_id":"display-a", "geometry_id":"geometry-current",
        "rect":{"left":160,"top":120,"width":1280,"height":720}}, "fps":60,
        "system_audio":true,"keys":true,"camera_id":"chosen-camera", "studio":{"background":"solid"},
        "scenes": scenes()})
}

fn scenes() -> Value {
    json!({"catalog_revision":1,"initial_scene_id":"presenter","presets":[
        {"id":"presenter","name":"Presenter","preset_revision":1,
        "layout":{"kind":"presenter_pip","corner":"bottom_right","size_percent":25,"shape":"circle"}}
    ],"timer":{"kind":"elapsed"}})
}

async fn project(state: &AppState, dir: &Path) {
    let name = dir.file_stem().and_then(|value| value.to_str()).unwrap();
    let result = crate::dispatch::dispatch(
        state,
        "project.create",
        json!({"name":name, "dir":dir}),
        cut_core::Actor::system(),
    )
    .await;
    assert!(result.ok, "{:?}", result.error);
}

async fn ticket(state: &AppState) -> String {
    let context =
        crate::dispatch::path_free_project_identity(state.project.read().await.as_ref().unwrap())
            .unwrap();
    region_selection::issue(
        RegionSelectionValue::new(
            NativeMonitorIdentity::new("display-a").unwrap(),
            NativeRegionCrop::new(160, 120, 1280, 720, 1920, 1080).unwrap(),
        )
        .with_public_binding(RegionSelectionBinding {
            project_context: context,
            project_generation: state.frame_generation(),
            geometry_id: "geometry-current".into(),
        }),
    )
    .unwrap()
    .as_str()
    .to_owned()
}

fn owner(calls: Arc<AtomicUsize>) -> TestRegionStartBehavior {
    TestRegionStartBehavior {
        displays: displays(),
        capture_result: Box::new(move |target, args| {
            calls.fetch_add(1, Ordering::SeqCst);
            let target = target.expect("region reaches the fake capture owner as a typed target");
            assert_eq!(target.monitor_id, "display-a");
            assert_eq!(
                target.crop.native_parts(),
                (160, 120, 1280, 720, 1920, 1080)
            );
            assert_eq!(args.fps, Some(60.0));
            assert!(args.system_audio && args.keys);
            assert_eq!(args.camera_id.as_deref(), Some("chosen-camera"));
            assert_eq!(args.studio, Some(json!({"background":"solid"})));
            assert_eq!(serde_json::to_value(&args.scenes).unwrap(), scenes());
            Ok(())
        }),
    }
}

#[tokio::test]
async fn numeric_and_ticket_start_preserve_exact_crop_and_ordinary_settings_for_fake_owner() {
    let _guard = capture_test_lock().lock().await;
    record_capture::forbid_native_capture_access();
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, &root.path().join("project.cutproj")).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let spec = state.registry.get("screen_record.start").unwrap();
    state.registry.validate_args(spec, &exact()).unwrap();
    assert!(
        start_region_test(&state, exact(), owner(calls.clone()))
            .await
            .unwrap()
            .ok
    );
    let mut args = exact();
    args["region"] = json!({"selection_id":ticket(&state).await});
    state.registry.validate_args(spec, &args).unwrap();
    assert!(
        start_region_test(&state, args, owner(calls.clone()))
            .await
            .unwrap()
            .ok
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn malformed_or_stale_region_never_reaches_fake_owner_or_creates_output() {
    let _guard = capture_test_lock().lock().await;
    record_capture::forbid_native_capture_access();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("project.cutproj");
    let state = AppState::new();
    project(&state, &dir).await;
    let invalid = [
        Value::Null,
        json!({}),
        json!({"selection_id":"bad"}),
        json!({"selection_id":"bad", "monitor_id":"display-a"}),
        json!({"monitor_id":"display-a","geometry_id":"geometry-current","rect":{"left":0,"top":0,"width":32,"height":32,"extra":0}}),
    ];
    let calls = Arc::new(AtomicUsize::new(0));
    for region in invalid {
        let error = start_region_test(&state, json!({"region":region}), owner(calls.clone()))
            .await
            .err()
            .unwrap();
        assert!(!error.cause.is_empty() && error.suggested_action.is_some());
    }
    for (field, value) in [
        ("left", json!(1)),
        ("top", json!(-2)),
        ("width", json!(30)),
        ("height", json!(32.5)),
        ("width", json!(u64::MAX)),
        ("left", json!(1920)),
        ("top", json!(u32::MAX - 1)),
    ] {
        let mut args = exact();
        args["region"]["rect"][field] = value;
        assert!(start_region_test(&state, args, owner(calls.clone()))
            .await
            .is_err());
    }
    for (field, value) in [
        ("monitor_id", "same-size-replacement"),
        ("geometry_id", "before-scale-change"),
        ("geometry_id", "before-rotation-change"),
        ("geometry_id", "before-server-restart"),
    ] {
        let mut args = exact();
        args["region"][field] = json!(value);
        assert!(start_region_test(&state, args, owner(calls.clone()))
            .await
            .is_err());
    }
    for field in ["monitor", "monitor_id", "window"] {
        let mut args = exact();
        args[field] = Value::Null;
        assert!(start_region_test(&state, args, owner(calls.clone()))
            .await
            .is_err());
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!dir.join("cache/screen_record").exists());
}

#[tokio::test]
async fn concurrent_ticket_start_has_one_fake_owner_and_project_mismatch_burns_ticket() {
    let _guard = capture_test_lock().lock().await;
    record_capture::forbid_native_capture_access();
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, &root.path().join("one.cutproj")).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let mut args = exact();
    args["region"] = json!({"selection_id":ticket(&state).await});
    let (a, b) = tokio::join!(
        start_region_test(&state, args.clone(), owner(calls.clone())),
        start_region_test(&state, args, owner(calls.clone()))
    );
    assert_eq!(usize::from(a.is_ok()) + usize::from(b.is_ok()), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let id = ticket(&state).await;
    let other = AppState::new();
    project(&other, &root.path().join("two.cutproj")).await;
    let mut args = exact();
    args["region"] = json!({"selection_id":id});
    assert!(
        start_region_test(&other, args.clone(), owner(calls.clone()))
            .await
            .is_err()
    );
    assert!(start_region_test(&state, args, owner(calls.clone()))
        .await
        .is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn reopening_the_same_project_after_selection_burns_its_old_ticket() {
    let _guard = capture_test_lock().lock().await;
    record_capture::forbid_native_capture_access();
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, &root.path().join("same.cutproj")).await;
    let id = ticket(&state).await;
    let original = super::region_start_admission::project_context(&state)
        .await
        .unwrap();
    // Project activation/close advances this generation even when the path-free
    // identity later returns to its former value.
    state.cancel_project_frames();
    assert_eq!(
        super::region_start_admission::project_context(&state)
            .await
            .unwrap(),
        original
    );
    let request = serde_json::from_value(json!({"selection_id":id})).unwrap();
    assert!(
        super::region_start_admission::admit(&state, request, || Ok(displays()))
            .await
            .is_err()
    );
    assert!(region_selection::consume(&id, |_| true).is_err());
}

#[tokio::test]
async fn native_topology_failure_burns_public_ticket_before_capture_admission() {
    let _guard = capture_test_lock().lock().await;
    record_capture::forbid_native_capture_access();
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    project(&state, &root.path().join("project.cutproj")).await;
    let id = ticket(&state).await;
    let request = serde_json::from_value(json!({"selection_id":id})).unwrap();
    let prepared = super::region_start_admission::prepare_request(request).unwrap();
    assert!(super::region_start_admission::admit_prepared_with_native(
        &state,
        prepared,
        || Ok(displays()),
        |_, _| false,
    )
    .await
    .is_err());
    assert!(region_selection::consume(&id, |_| true).is_err());
}

#[tokio::test]
async fn no_project_ticket_cannot_retarget_an_opened_project_and_probe_failure_burns() {
    let _guard = capture_test_lock().lock().await;
    record_capture::forbid_native_capture_access();
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let selection = || {
        RegionSelectionValue::new(
            NativeMonitorIdentity::new("display-a").unwrap(),
            NativeRegionCrop::new(160, 120, 1280, 720, 1920, 1080).unwrap(),
        )
        .with_public_binding(RegionSelectionBinding {
            project_context: Value::Null,
            project_generation: state.frame_generation(),
            geometry_id: "geometry-current".into(),
        })
    };
    let id = region_selection::issue(selection())
        .unwrap()
        .as_str()
        .to_owned();
    project(&state, &root.path().join("opened.cutproj")).await;
    let request = || serde_json::from_value(json!({"selection_id":id})).unwrap();
    assert!(
        super::region_start_admission::admit(&state, request(), || Ok(displays()))
            .await
            .is_err()
    );
    assert!(region_selection::consume(&id, |_| true).is_err());
    let empty = AppState::new();
    let id = region_selection::issue(selection())
        .unwrap()
        .as_str()
        .to_owned();
    let request = serde_json::from_value(json!({"selection_id":id})).unwrap();
    assert!(
        super::region_start_admission::admit(&empty, request, || Err(
            super::region_target::invalid_region()
        ))
        .await
        .is_err()
    );
    assert!(region_selection::consume(&id, |_| true).is_err());
}
