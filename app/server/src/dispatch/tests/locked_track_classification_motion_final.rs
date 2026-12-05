//! A linked Motion rerender must reach the same lock guard as a direct replacement.
#[cfg(unix)]
use super::*;

#[cfg(unix)]
#[tokio::test]
async fn motion_link_refresh_refuses_locked_clip_after_verified_render() {
    motion_link_refresh_refuses_locked_clip_after_verified_render_case().await;
}

#[cfg(unix)]
pub(super) async fn motion_link_refresh_refuses_locked_clip_after_verified_render_case() {
    use std::os::unix::fs::PermissionsExt;

    let _motion_env = crate::motion_bridge::MOTION_ENV_LOCK.lock().await;
    let root = tempfile::tempdir().unwrap();
    let package = root.path().join("editable-motion");
    std::fs::create_dir(&package).unwrap();
    std::fs::write(
        package.join("manifest.json"),
        r#"{"id":"package-lock-fixture","motion":"motion.json"}"#,
    )
    .unwrap();
    std::fs::write(
        package.join("motion.json"),
        r#"{"id":"motion-lock-fixture","durationMs":1000}"#,
    )
    .unwrap();
    let revision = crate::motion_package::revision(&package).unwrap();
    let cli = root.path().join("fake-motion-render.py");
    std::fs::write(
        &cli,
        r#"#!/usr/bin/env python3
import hashlib, json, os, sys
args = sys.argv[1:]
assert args[0] == 'render', args
output = args[args.index('--out') + 1]
os.makedirs(os.path.dirname(output), exist_ok=True)
payload = b'fixture motion render for a linked clip'
with open(output, 'wb') as rendered:
    rendered.write(payload)
print(json.dumps({
    'ok': True,
    'output': {'sha256': hashlib.sha256(payload).hexdigest(), 'durationMs': 1000},
    'receipt': {'id': 'receipt-lock-fixture', 'packageId': 'package-lock-fixture'},
    'receiptPath': output + '.receipt.json',
}))
"#,
    )
    .unwrap();
    let mut permissions = std::fs::metadata(&cli).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&cli, permissions).unwrap();
    let old_cli = std::env::var_os("SHELLX_MOTION_CLI");
    std::env::set_var("SHELLX_MOTION_CLI", &cli);
    struct RestoreCli(Option<std::ffi::OsString>);
    impl Drop for RestoreCli {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("SHELLX_MOTION_CLI", value),
                None => std::env::remove_var("SHELLX_MOTION_CLI"),
            }
        }
    }
    let _restore_cli = RestoreCli(old_cli);

    let state = AppState::new();
    let project_dir = root.path().join("linked.cutproj");
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"linked","dir":project_dir}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{created:?}");
    let linked_clip = {
        let mut guard = state.project.write().await;
        let store = guard.as_mut().unwrap();
        let imported = store
            .apply_atomic_media_insert_plan_with_links(
                &"b".repeat(64),
                vec![cut_core::Asset {
            full_file_digest: None,
                    path: "/fixture/original-motion.mp4".into(),
                    hash: "sha256:original-motion".into(),
                    probe: Some(json!({"kind":"video","duration_ms":1000})),
                    transcript: None,
                    perception: None,
                    proxy: None,
                    filmstrip: None,
                }],
                vec![json!({"track":"v1","at_ms":0,"src_range_ms":[0,1000]})],
                Some(vec![json!({
                    "schema":"shellx-cut/motion-link@1",
                    "packageId":"package-lock-fixture",
                    "motionId":"motion-lock-fixture",
                    "sourcePath":package,
                    "sourceRevision":revision,
                    "state":"linked-current",
                    "render":{"path":"/fixture/original-motion.mp4","sha256":"original-motion","byteLength":1,"artifactHandleId":null}
                })]),
                test_actor(),
                None,
            )
            .unwrap();
        imported.clip_ids[0].clone()
    };
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1","on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "{locked:?}");
    let (before_clip, before_assets, before_ops) = {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        (
            serde_json::to_vec(&store.project.track("v1").unwrap().clips).unwrap(),
            serde_json::to_vec(&store.project.assets).unwrap(),
            store.log.read_all().unwrap().len(),
        )
    };
    let refused = dispatch(
        &state,
        "motion.link.refresh",
        json!({"clip":linked_clip}),
        test_actor(),
    )
    .await;
    assert!(
        !refused.ok,
        "refresh edited a locked linked clip: {refused:?}"
    );
    let error = refused.error.unwrap();
    assert_eq!(error.code, error_codes::CONFLICT, "{error:?}");
    assert!(
        error.cause.contains("v1") && error.cause.contains("locked"),
        "{error:?}"
    );
    assert!(
        error
            .suggested_action
            .as_deref()
            .unwrap_or_default()
            .contains("edit.track_lock"),
        "{error:?}"
    );
    {
        let guard = state.project.read().await;
        let store = guard.as_ref().unwrap();
        assert_eq!(
            serde_json::to_vec(&store.project.track("v1").unwrap().clips).unwrap(),
            before_clip
        );
        assert_eq!(
            serde_json::to_vec(&store.project.assets).unwrap(),
            before_assets
        );
        assert_eq!(store.log.read_all().unwrap().len(), before_ops);
    }

    let unlocked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1","on":false}),
        test_actor(),
    )
    .await;
    assert!(unlocked.ok, "{unlocked:?}");
    let refreshed = dispatch(
        &state,
        "motion.link.refresh",
        json!({"clip":linked_clip}),
        test_actor(),
    )
    .await;
    assert!(
        refreshed.ok,
        "unlocked linked refresh failed: {refreshed:?}"
    );
    let guard = state.project.read().await;
    let store = guard.as_ref().unwrap();
    assert_eq!(store.project.track("v1").unwrap().clips.len(), 1);
    assert_eq!(
        store.log.read_all().unwrap().last().unwrap().verb,
        "motion.link.refresh"
    );
    assert_eq!(store.project.assets.len(), 2);
}
