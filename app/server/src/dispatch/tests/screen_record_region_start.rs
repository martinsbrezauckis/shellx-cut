//! Region admission always uses a fake capture owner, including the red run.
use super::*;
use serde_json::Value;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

async fn refuses_before_capture(args: Value) -> CutError {
    let _capture_lock = crate::screen_record::capture_test_lock().lock().await;
    record_capture::forbid_native_capture_access();
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("region.cutproj");
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"region", "dir":dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{:?}", created.error);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let reply = crate::screen_record::screen_record_start_for_rollback_test(
        &state,
        args,
        test_actor(),
        crate::screen_record::TestFallbackStartBehavior {
            capture_result: Box::new(move |_, _| {
                observed.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }),
        },
    )
    .await;
    let error = match reply {
        Err(error) => error,
        Ok(reply) => {
            assert!(
                !reply.ok,
                "region request must refuse before the fake capture owner"
            );
            reply.error.expect("refusal has a reason")
        }
    };
    assert!(!error.message.is_empty());
    assert!(!error.cause.is_empty());
    assert!(error.suggested_action.is_some());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(
        !dir.join("cache/screen_record").exists(),
        "refusal created capture output"
    );
    error
}

#[tokio::test]
async fn malformed_region_refuses_before_fake_capture_owner() {
    for region in [
        json!({}),
        json!({"selection_id":"bad"}),
        json!({"monitor_id":"display", "geometry_id":"geometry", "rect":{"left":1,"top":0,"width":32,"height":32}}),
        json!({"selection_id":"bad","monitor_id":"display"}),
    ] {
        refuses_before_capture(json!({"region":region})).await;
    }
}

#[tokio::test]
async fn ambiguous_region_refuses_before_fake_capture_owner() {
    for field in ["window", "monitor", "monitor_id"] {
        let mut args = json!({"region":{"selection_id":"region_cap_0000000000000000000000000000000000000000000000000000000000000000"}});
        args[field] = if field == "monitor" {
            json!(0)
        } else {
            json!("display")
        };
        refuses_before_capture(args).await;
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_region_without_consented_preview_refuses_before_fake_capture_owner() {
    let error = refuses_before_capture(json!({"audio":true,"region":{"monitor_id":"display","geometry_id":"geometry","rect":{"left":0,"top":0,"width":32,"height":32}}})).await;
    assert!(error.message.contains("no longer valid"));
}

#[tokio::test]
async fn schema_region_refusal_is_plain_and_does_not_echo_selection_handle() {
    record_capture::forbid_native_capture_access();
    let state = AppState::new();
    let id = "region_cap_0000000000000000000000000000000000000000000000000000000000000000";
    let result = dispatch(
        &state,
        "screen_record.start",
        json!({"region":{"selection_id":id,"monitor_id":"bad"}}),
        test_actor(),
    )
    .await;
    assert!(!result.ok);
    let error = result.error.unwrap();
    assert_eq!(
        error.message,
        "Choose an even physical-pixel area of at least 32 by 32 wholly inside one display."
    );
    assert!(!serde_json::to_string(&error).unwrap().contains(id));
    assert!(error.suggested_action.is_some());
}
