//! An Agent Chat tool call must receive the same locked-track refusal as a direct edit.
#[cfg(unix)]
use super::*;

#[cfg(unix)]
#[tokio::test]
async fn agent_chat_tool_edit_refuses_locked_track_and_lands_after_unlock() {
    agent_chat_tool_edit_refuses_locked_track_and_lands_after_unlock_case().await;
}

#[cfg(unix)]
pub(super) async fn agent_chat_tool_edit_refuses_locked_track_and_lands_after_unlock_case() {
    use std::os::unix::fs::PermissionsExt;

    let _agent_env = lock_agent_cli_env();
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let capture = root.path().join("tool-response.json");
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys, urllib.request, urllib.error
args = sys.argv[1:]
if '--version' in args:
    print('Claude Code 2.1.0')
    sys.exit(0)
if '--help' in args:
    print('--print --output-format --mcp-config --setting-sources --disable-slash-commands --allowedTools --strict-mcp-config --disallowedTools --permission-mode --no-session-persistence --model')
    sys.exit(0)
if args[:2] == ['auth', 'status']:
    print(json.dumps({{'loggedIn': True, 'subscriptionType': 'test'}}))
    sys.exit(0)
sys.stdin.read()
request = urllib.request.Request(
    'http://' + os.environ['CUTD_PROXY_ADDR'] + '/api/verb/edit.insert',
    data=json.dumps({{'asset':'a1','track':'v1','at_ms':0,'src_range_ms':[0,1000]}}).encode(),
    headers={{'content-type':'application/json','x-cut-actor':os.environ['CUTD_PROXY_ACTOR']}},
    method='POST')
try:
    with urllib.request.urlopen(request, timeout=5) as response:
        body = response.read().decode()
except urllib.error.HTTPError as error:
    body = error.read().decode()
with open({capture:?}, 'w', encoding='utf-8') as output:
    output.write(body)
result = json.loads(body)
refusal = result.get('error') or {{}}
reply = refusal.get('cause') or refusal.get('message') or 'Inserted the clip.'
print(json.dumps({{'type':'result','result':reply,'is_error':False,'total_cost_usd':0.0}}))
"#,
            capture = capture.to_string_lossy().to_string(),
        ),
    )
    .unwrap();
    let mut permissions = std::fs::metadata(&claude).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&claude, permissions).unwrap();
    let prior_path = std::env::var_os("PATH");
    let mut paths = vec![bin];
    if let Some(existing) = &prior_path {
        paths.extend(std::env::split_paths(existing));
    }
    std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
    struct RestorePath(Option<std::ffi::OsString>);
    impl Drop for RestorePath {
        fn drop(&mut self) {
            match self.0.take() {
                Some(path) => std::env::set_var("PATH", path),
                None => std::env::remove_var("PATH"),
            }
        }
    }
    let _restore_path = RestorePath(prior_path);

    let state = AppState::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    state
        .set_addr(listener.local_addr().unwrap().to_string())
        .await;
    let router = crate::http::build_router(state.clone(), None);
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"chat-lock","dir":root.path().join("chat-lock.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "{created:?}");
    {
        let mut guard = state.project.write().await;
        guard
            .as_mut()
            .unwrap()
            .record_import(
                Some("a1".into()),
                cut_core::Asset {
                    full_file_digest: None,
                    path: "/fixture/clip.mp4".into(),
                    hash: "sha256:chat-lock".into(),
                    probe: Some(json!({"duration_ms":1000,"kind":"video"})),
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
    let locked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1","on":true}),
        test_actor(),
    )
    .await;
    assert!(locked.ok, "{locked:?}");
    let before = {
        let guard = state.project.read().await;
        serde_json::to_vec(&guard.as_ref().unwrap().project.track("v1").unwrap().clips).unwrap()
    };
    let chat = dispatch(
        &state,
        "agent.chat",
        json!({"agent":"claude","message":"Insert asset a1 on video track v1 at the start"}),
        test_actor(),
    )
    .await;
    assert!(chat.ok, "Agent Chat route failed: {chat:?}");
    let tool_result: Value = serde_json::from_slice(&std::fs::read(&capture).unwrap()).unwrap();
    assert_eq!(tool_result["ok"], false, "tool call: {tool_result}");
    let error = &tool_result["error"];
    assert!(
        error["cause"]
            .as_str()
            .unwrap_or_default()
            .contains("locked"),
        "{error}"
    );
    assert!(
        error["cause"].as_str().unwrap_or_default().contains("v1"),
        "{error}"
    );
    assert!(
        error["suggested_action"]
            .as_str()
            .unwrap_or_default()
            .contains("edit.track_lock"),
        "{error}"
    );
    assert_eq!(chat.result.as_ref().unwrap()["ok"], false, "{chat:?}");
    let after = {
        let guard = state.project.read().await;
        serde_json::to_vec(&guard.as_ref().unwrap().project.track("v1").unwrap().clips).unwrap()
    };
    assert_eq!(after, before, "Agent Chat changed locked track content");

    let unlocked = dispatch(
        &state,
        "edit.track_lock",
        json!({"track":"v1","on":false}),
        test_actor(),
    )
    .await;
    assert!(unlocked.ok, "{unlocked:?}");
    let chat = dispatch(
        &state,
        "agent.chat",
        json!({"agent":"claude","message":"Insert asset a1 on video track v1 at the start"}),
        test_actor(),
    )
    .await;
    assert!(chat.ok, "unlocked Agent Chat route failed: {chat:?}");
    assert_eq!(chat.result.as_ref().unwrap()["ok"], true, "{chat:?}");
    let tool_result: Value = serde_json::from_slice(&std::fs::read(&capture).unwrap()).unwrap();
    assert_eq!(tool_result["ok"], true, "unlocked tool call: {tool_result}");
    let guard = state.project.read().await;
    assert_eq!(
        guard
            .as_ref()
            .unwrap()
            .project
            .track("v1")
            .unwrap()
            .clips
            .len(),
        1
    );
    server.abort();
}
