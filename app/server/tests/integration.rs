//! integration.rs — end-to-end server test (build brief: "start server temp
//! project, POST create+edit verbs, assert ops + WS event + /api/state").
//!
//! Drives the REAL `cutd` binary (CARGO_BIN_EXE_cutd) over real TCP:
//!   1. spawn `cutd serve --headless` on a test port
//!   2. open a WS client on /api/events (tokio-tungstenite)
//!   3. POST project.create + media.import (an op) + an edit verb
//!   4. assert: op_applied arrives on WS, /api/state shows the asset,
//!      project.ops lists the op, todo-backed edit verbs return STRUCTURED
//!      errors (server stays alive), unknown verbs are rejected.
//! HTTP client is a minimal std TcpStream POST/GET (Connection: close) — no
//! client crate needed for loopback.

use futures_util::StreamExt;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

#[path = "integration/timeline_placement_retry.rs"]
mod timeline_placement_retry;

/// The engine binds port 0 (the system picks a free one) so two runs of this
/// test can share a machine and a dev server on 6161 can stay up. The real
/// address is read back from the engine's own discovery file once it is up.
static BOUND_ADDR: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn addr() -> &'static str {
    BOUND_ADDR.get().expect("engine address is known")
}

/// Wait for the engine to publish its bound address (`engine.addr`, first
/// line) in its isolated state home, then confirm the socket accepts.
fn wait_for_engine(state_home: &std::path::Path) -> Option<String> {
    for _ in 0..100 {
        std::thread::sleep(Duration::from_millis(100));
        let Ok(text) = std::fs::read_to_string(state_home.join("engine.addr")) else {
            continue;
        };
        let Some(bound) = text.lines().next().map(str::to_owned) else {
            continue;
        };
        if TcpStream::connect(&bound).is_ok() {
            return Some(bound);
        }
    }
    None
}

/// Minimal blocking HTTP request against the test server; returns the body.
/// `content_type` None = send NO Content-Type header (the bare `curl -d`
/// shape of finding the JSON-body compatibility contract — curl then sends x-www-form-urlencoded; omitting
/// the header entirely is the stricter probe).
fn http_with_ct(
    method: &str,
    path: &str,
    body: Option<&str>,
    content_type: Option<&str>,
) -> serde_json::Value {
    http_at(addr(), method, path, body, content_type)
}

fn http_at(
    addr: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
    content_type: Option<&str>,
) -> serde_json::Value {
    let payload = body.unwrap_or_default();
    let ct = content_type
        .map(|c| format!("Content-Type: {c}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{ct}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let mut s = TcpStream::connect(addr).expect("connect test server");
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).unwrap();
    let text = String::from_utf8_lossy(&buf);
    let (_head, body) = text.split_once("\r\n\r\n").expect("http response shape");
    serde_json::from_str(body.trim()).unwrap_or_else(|e| panic!("non-JSON body ({e}): {body}"))
}

fn http(method: &str, path: &str, body: Option<&serde_json::Value>) -> serde_json::Value {
    let payload = body.map(|b| b.to_string());
    http_with_ct(method, path, payload.as_deref(), Some("application/json"))
}

fn post_verb(name: &str, args: serde_json::Value) -> serde_json::Value {
    http("POST", &format!("/api/verb/{name}"), Some(&args))
}

#[tokio::test(flavor = "multi_thread")]
async fn server_end_to_end() {
    // --- 1. spawn the real binary, wait for the port -----------------------
    // SHELLX_CUT_HOME isolates the spawned engine's app-state root: this test
    // runs the REAL cutd (no cfg(test) in that process), so the override keeps
    // temporary projects out of the user's actual app-state registry.
    let state_home = tempfile::tempdir().expect("state home tempdir");
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_cutd"))
        .args(["serve", "--headless", "--addr", "127.0.0.1:0"])
        .env("SHELLX_CUT_HOME", state_home.path())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn cutd");
    let Some(bound) = wait_for_engine(state_home.path()) else {
        let _ = child.kill();
        let _ = child.wait();
        panic!(
            "cutd never published a reachable address in {}",
            state_home.path().display()
        );
    };
    BOUND_ADDR.set(bound).expect("address set once");
    let child_pid = child.id();

    // Everything in a closure so the child is killed even on panic.
    let result = std::panic::AssertUnwindSafe(async {
        let info = http("GET", "/api/agent", None);
        assert_eq!(info["process_id"].as_u64(), Some(u64::from(child_pid)));
        // --- 2. WS client on /api/events (the real upgrade path) ----------
        // Plain (non-TLS) websocket scheme is correct here: the server binds
        // 127.0.0.1 only (server contract) and this is a loopback test — no TLS in
        // the path, nothing crosses a network boundary.
        let ws_url = format!("{scheme}://{}/api/events", addr(), scheme = "ws");
        let (ws, _resp) = tokio_tungstenite::connect_async(ws_url)
            .await
            .expect("ws connect");
        let (_w, mut ws_read) = ws.split();

        // --- 3. drive verbs over REST --------------------------------------
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("e2e.cutproj");
        let r = post_verb(
            "project.create",
            serde_json::json!({"name":"e2e","dir": proj}),
        );
        assert_eq!(r["ok"], true, "create: {r}");

        // media.import IS an op (the append-only operation-log contract) → op_applied must hit the WS.
        let media = tmp.path().join("clip.mp4");
        std::fs::write(&media, b"fake-bytes-for-hashing").unwrap();
        let r = post_verb(
            "media.import",
            serde_json::json!({"path": media, "rationale": "integration import"}),
        );
        assert_eq!(r["ok"], true, "import: {r}");
        assert_eq!(r["result"]["asset_id"], "a1"); // verbs.json: {asset_id, job_id}
        assert!(r["result"]["job_id"].as_str().unwrap().starts_with("job_"));

        // --- 4a. WS event assert: op_applied for media.import --------------
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut saw_op_applied = false;
        while tokio::time::Instant::now() < deadline && !saw_op_applied {
            let next = tokio::time::timeout_at(deadline, ws_read.next()).await;
            let Ok(Some(Ok(msg))) = next else { break };
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&msg.to_string()) {
                if v["type"] == "op_applied" && v["op"]["verb"] == "media.import" {
                    assert_eq!(v["op"]["rationale"], "integration import");
                    saw_op_applied = true;
                }
            }
        }
        assert!(saw_op_applied, "no op_applied event for media.import on WS");

        // --- 4b. edit verb: structured envelope, never a dead server -------
        let r = post_verb("edit.split", serde_json::json!({"track":"v1","at_ms":100}));
        if r["ok"] != true {
            // Core may still be todo!() — the contract is a STRUCTURED error.
            let code = r["error"]["code"].as_str().unwrap_or("");
            assert!(
                code == "unimplemented" || code == "not_found" || code == "invalid_args",
                "unexpected edit.split error: {r}"
            );
        }

        // --- 4c. /api/state shows the asset --------------------------------
        let s = http("GET", "/api/state", None);
        assert_eq!(s["ok"], true, "state: {s}");
        assert!(
            s["result"]["assets"]["a1"].is_object(),
            "asset missing from state: {s}"
        );

        // --- 4d. ops list shows the import op -------------------------------
        let ops = post_verb("project.ops", serde_json::json!({}));
        let arr = ops["result"]["ops"].as_array().unwrap();
        assert!(
            arr.iter().any(|o| o["verb"] == "media.import"),
            "import op not in log: {ops}"
        );

        // --- 4e. contract edges ---------------------------------------------
        // the JSON-body compatibility contract: a JSON body WITHOUT Content-Type is parsed as JSON anyway —
        // the old extractor dropped it and dispatch reported a phantom
        // "missing field 'name'" (misleading: the field WAS in the body).
        let r = http_with_ct(
            "POST",
            "/api/verb/project.checkpoint",
            Some(r#"{"name":"bare-curl"}"#),
            None,
        );
        assert_eq!(r["ok"], true, "bare body must reach the verb: {r}");
        assert_eq!(r["result"]["checkpoint"]["name"], "bare-curl");
        // x-www-form-urlencoded (what bare `curl -d` actually sends) too.
        let r = http_with_ct(
            "POST",
            "/api/verb/project.checkpoint",
            Some(r#"{"name":"curl-default-ct"}"#),
            Some("application/x-www-form-urlencoded"),
        );
        assert_eq!(r["ok"], true, "curl-default content type must work: {r}");
        // A body that ISN'T JSON gets an error naming the BODY, not a field.
        let r = http_with_ct("POST", "/api/verb/project.checkpoint", Some("name=x"), None);
        assert_eq!(r["error"]["code"], "invalid_args", "{r}");
        assert!(
            r["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("not valid JSON"),
            "error must name the body-parse problem: {r}"
        );
        // Unknown verb → not_found (registry gate).
        let r = post_verb("nope.nothing", serde_json::json!({}));
        assert_eq!(r["error"]["code"], "not_found");
        // ui.screenshot without a UI client → actionable no_ui_client.
        let r = post_verb("ui.screenshot", serde_json::json!({}));
        assert_eq!(r["error"]["code"], "no_ui_client", "{r}");
        // the output-fencing contract: render.final refuses an escaping output path.
        let r = post_verb("render.final", serde_json::json!({"path": "/tmp/evil.mp4"}));
        assert_eq!(r["error"]["code"], "invalid_args", "{r}");
        // the required-argument contract: remove_silences without aggressiveness → invalid_args.
        let r = post_verb("transcript.remove_silences", serde_json::json!({}));
        assert_eq!(r["error"]["code"], "invalid_args", "{r}");

        // --- 4f. edit.speed dispatch gates (fire before the timeline) -------
        // Out-of-range factor → invalid_args (range gate, before clip lookup).
        let r = post_verb("edit.speed", serde_json::json!({"clip":"c1","factor":10}));
        assert_eq!(
            r["error"]["code"], "invalid_args",
            "factor 10 must reject: {r}"
        );
        let r = post_verb("edit.speed", serde_json::json!({"clip":"c1","factor":0}));
        assert_eq!(
            r["error"]["code"], "invalid_args",
            "factor 0 must reject: {r}"
        );
        let r = post_verb("edit.speed", serde_json::json!({"clip":"c1","factor":-2}));
        assert_eq!(
            r["error"]["code"], "invalid_args",
            "negative factor must reject: {r}"
        );
        // Varispeed (preserve_pitch:false) is a reserved v2 effect → rejected,
        // not silently ignored.
        let r = post_verb(
            "edit.speed",
            serde_json::json!({"clip":"c1","factor":2,"preserve_pitch":false}),
        );
        assert_eq!(
            r["error"]["code"], "invalid_args",
            "varispeed must reject: {r}"
        );
        assert!(
            r["error"]["message"]
                .as_str()
                .unwrap_or("")
                .contains("varispeed"),
            "pitch-gate message must name varispeed: {r}"
        );
        // H1 reject_unknown_args (additionalProperties:false): a bogus arg is
        // rejected by the schema gate before dispatch.
        let r = post_verb(
            "edit.speed",
            serde_json::json!({"clip":"c1","factor":2,"bogus":1}),
        );
        assert_eq!(
            r["error"]["code"], "invalid_args",
            "unknown arg must reject: {r}"
        );
        // A valid in-range request whose clip doesn't exist → clip not_found
        // (passed the gates, failed at the core clip lookup).
        let r = post_verb("edit.speed", serde_json::json!({"clip":"nope","factor":2}));
        assert_eq!(
            r["error"]["code"], "not_found",
            "missing clip must be not_found: {r}"
        );
    });

    // futures_util gives catch_unwind on the future via AssertUnwindSafe.
    let outcome = futures_util::FutureExt::catch_unwind(result).await;
    let _ = child.kill();
    let _ = child.wait();
    if let Err(p) = outcome {
        std::panic::resume_unwind(p);
    }
}

cut_core::isolate_test_process!();

#[test]
fn desktop_bind_collision_exits_with_retry_signal() {
    // Take a selected address in the gap between the probe and the bind.
    // If an unrelated parallel test gets there first, choose another probe.
    let (addr, _competitor) = (0..100)
        .find_map(|_| {
            let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = probe.local_addr().unwrap();
            drop(probe);
            std::net::TcpListener::bind(addr)
                .ok()
                .map(|competitor| (addr, competitor))
        })
        .expect("take a selected address");
    let state = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_cutd"))
        .args(["serve", "--headless", "--addr", &addr.to_string()])
        .env("SHELLX_CUT_HOME", state.path())
        .env("SHELLX_CUT_DESKTOP_PORT_RETRY", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("server did not report the occupied address in time");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(75), "the shell needs a retry signal");
}

#[test]
fn timeline_placement_journal_failures_keep_private_details_out_of_replies() {
    use serde_json::json;
    use std::{
        fs,
        process::{Command, Stdio},
    };

    const MARKER: &str = "timeline-journal-private-marker";
    let root = tempfile::tempdir().unwrap();
    let project_root = root.path().join(MARKER);
    fs::create_dir(&project_root).unwrap();
    let state = root.path().join("state");
    let mut store = cut_core::ProjectStore::create(&project_root, "placement", None).unwrap();
    store
        .record_import(
            Some("a1".into()),
            serde_json::from_value(json!({
                "path": "fixture.mp4",
                "hash": "sha256:fixture",
                "probe": {"kind": "video", "duration_ms": 6000, "has_audio": true}
            }))
            .unwrap(),
            cut_core::Actor::system(),
            None,
        )
        .unwrap();
    let op_id = store.log.next_id().unwrap();
    let project = store.dir.clone();
    drop(store);

    let log_path = root.path().join("engine.log");
    let mut child = Command::new(env!("CARGO_BIN_EXE_cutd"))
        .args(["serve", "--headless", "--addr", "127.0.0.1:0"])
        .env("SHELLX_CUT_HOME", &state)
        .env("SHELLX_CUT_PROJECTS_DIR", &project_root)
        .env("SHELLX_CUT_FFMPEG_AUTO", "0")
        .env("NO_COLOR", "1")
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log_path).unwrap())
        .spawn()
        .expect("start cutd");
    let outcome = std::panic::catch_unwind(|| {
        let addr = wait_for_engine(&state).expect("wait for cutd");
        let post = |verb: &str, body: serde_json::Value| {
            http_at(
                &addr,
                "POST",
                &format!("/api/verb/{verb}"),
                Some(&body.to_string()),
                Some("application/json"),
            )
        };
        let open = post("project.open", json!({"path": project}));
        assert_eq!(open["ok"], true, "{open}");
        let before = post("project.state", json!({}));
        assert_eq!(before["ok"], true, "{before}");
        let origin = &before["result"]["project_identity"]["origin_path_sha256"];
        assert!(origin.is_string(), "{before}");
        let journal = project.join("ops.jsonl");
        let cache = project.join("project.json");
        let journal_before = fs::read(&journal).unwrap();
        let cache_before = fs::read(&cache).unwrap();
        let mut linked = json!({
            "expected_project_origin_sha256": origin,
            "asset": "a1", "at_ms": 0, "create_video_track": true, "create_audio_track": true,
            "src_range_ms": [0, 1000], "ripple": false
        });
        let original_permissions = fs::metadata(&journal).unwrap().permissions();
        let mut readonly = original_permissions.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&journal, readonly).unwrap();
        let replies = [
            ("edit.insert_linked", linked.clone()),
            ("edit.insert", json!({"asset": "a1", "track": "v1", "at_ms": 0, "src_range_ms": [0, 1000], "ripple": false})),
            ("edit.overwrite", json!({"asset": "a1", "video_track": "v1", "at_ms": 0, "src_range_ms": [0, 1000]})),
            ("edit.overwrite", json!({"asset": "a1", "create_video_track": true, "at_ms": 0, "src_range_ms": [0, 1000]})),
            ("edit.add_track", json!({"kind": "audio"})),
        ].map(|(verb, args)| (verb, post(verb, args)));
        fs::set_permissions(&journal, original_permissions).unwrap();
        println!("TIMELINE_JOURNAL_REPLY={}", replies[0].1);

        let alias = project.join("journal-link");
        fs::hard_link(&journal, &alias).unwrap();
        let linked_file_refusal = post("edit.insert_linked", linked.clone());
        fs::remove_file(alias).unwrap();
        assert!(
            !linked_file_refusal.to_string().contains(MARKER),
            "{linked_file_refusal}"
        );
        assert_eq!(
            linked_file_refusal["error"],
            json!({
                "code": "invalid_args",
                "message": "operation journal is shared with another file",
                "cause": "The project history file is a second name (hard link) of a file elsewhere, so Cut does not write to it",
                "suggested_action": "copy the project folder to a new place (a copy has its own files) and open the copy"
            })
        );

        for (verb, reply) in replies {
            assert_eq!(reply["ok"], false, "{verb}: {reply}");
            assert!(reply.get("op_ids").is_none(), "{verb}: {reply}");
            assert!(!reply.to_string().contains(MARKER), "{verb}: {reply}");
            assert_eq!(
                reply["error"],
                json!({
                    "code": "io",
                    "message": "The timeline edit could not be saved.",
                    "cause": "Cut could not write to the project history.",
                    "suggested_action": "Check that the project folder and its files are writable and that the drive has free space. Reopen the project and try the edit again."
                }),
                "{verb}"
            );
        }
        assert_eq!(fs::read(&journal).unwrap(), journal_before);
        assert_eq!(fs::read(&cache).unwrap(), cache_before);
        let after = post("project.state", json!({}));
        assert_eq!(after["result"], before["result"], "{after}");
        let log = fs::read_to_string(&log_path).unwrap();
        assert!(
            !log.contains(MARKER),
            "the engine log disclosed the project path"
        );
        assert!(
            log.lines().any(|line| {
                line.contains("Could not save timeline edit")
                    && line.contains(&op_id)
                    && line.contains("PermissionDenied")
            }),
            "missing operation-bound I/O diagnostic"
        );

        linked["expected_project_origin_sha256"] = json!(format!("sha256:{}", "0".repeat(64)));
        let refused = post("edit.insert_linked", linked);
        assert_eq!(
            refused["error"],
            json!({
                "code": "conflict",
                "message": "This edit belongs to a different project.",
                "cause": "Cut could not match the edit to the open project.",
                "suggested_action": "Return to the project where you started the edit and try again."
            })
        );

        let locked = post("edit.track_lock", json!({"track": "a1t", "on": true}));
        assert_eq!(locked["ok"], true, "{locked}");
        let refused = post(
            "edit.insert_linked",
            json!({"asset": "a1", "at_ms": 0, "video_track": "v1", "audio_track": "a1t"}),
        );
        assert_eq!(
            refused["error"],
            json!({
                "code": "conflict",
                "message": "Track is locked",
                "cause": "Track 'a1t' is locked.",
                "suggested_action": "Call edit.track_lock with {track:\"a1t\", on:false}, or choose a clip on another track."
            })
        );
    });
    let _ = child.kill();
    let _ = child.wait();
    if let Err(failure) = outcome {
        std::panic::resume_unwind(failure);
    }
}

#[test]
fn recover_rejects_an_unsafe_staging_root_without_exposing_its_path() {
    use record_recovery::{
        CaptureRoot, CaptureStart, ManifestOwner, RecoveryReceipt, RecoveryState,
    };
    use serde_json::json;
    use std::{
        fs,
        path::Path,
        process::{Command, Stdio},
    };

    let root = tempfile::tempdir().unwrap();
    let state = tempfile::Builder::new()
        .prefix("private-recover-staging-")
        .tempdir_in(root.path())
        .unwrap();
    let marker = state.path().file_name().unwrap().to_str().unwrap();
    let stage = state.path().join("export-staging");
    #[cfg(windows)]
    {
        let target = root.path().join("junction-target");
        fs::create_dir(&target).unwrap();
        let mklink = Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&stage)
            .arg(&target)
            .output()
            .expect("create a directory junction");
        assert!(
            mklink.status.success(),
            "cannot create the test junction: {}",
            String::from_utf8_lossy(&mklink.stderr)
        );
    }
    #[cfg(not(windows))]
    fs::write(&stage, b"not a directory").unwrap();

    let name = "staging-refusal";
    let store = cut_core::ProjectStore::create(root.path(), name, None).unwrap();
    let project = store.dir.clone();
    drop(store);
    let log_path = root.path().join("engine.log");
    let mut child = Command::new(env!("CARGO_BIN_EXE_cutd"))
        .args(["serve", "--headless", "--addr", "127.0.0.1:0"])
        .env("SHELLX_CUT_HOME", state.path())
        .env("SHELLX_CUT_PROJECTS_DIR", root.path())
        .env("SHELLX_CUT_FFMPEG_AUTO", "0")
        .env("NO_COLOR", "1")
        .stdout(Stdio::null())
        .stderr(fs::File::create(&log_path).unwrap())
        .spawn()
        .expect("start cutd");
    let outcome = std::panic::catch_unwind(|| {
        let addr = wait_for_engine(state.path()).expect("wait for cutd");
        let post = |verb: &str, body: serde_json::Value| {
            http_at(
                &addr,
                "POST",
                &format!("/api/verb/{verb}"),
                Some(&body.to_string()),
                Some("application/json"),
            )
        };
        let open = post("project.open", json!({"path": project}));
        assert_eq!(open["ok"], true, "{open}");
        let id = "cap_1_2_3";
        let capture = CaptureRoot::for_project(&project)
            .unwrap()
            .create_capture_dir(id)
            .unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/first-edit-sample.mp4"),
            capture.join("source.mp4"),
        )
        .unwrap();
        let mut wav = hound::WavWriter::create(
            capture.join("system.wav"),
            hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        wav.write_sample(0i16).unwrap();
        wav.finalize().unwrap();
        ManifestOwner::begin(&capture, CaptureStart::new(id, 15_000))
            .unwrap()
            .publish_receipt(RecoveryReceipt {
                state: RecoveryState::Complete,
                recovered_segments: 0,
                lost_tail_ms: Some(0),
                lost_tail_lower_bound_ms: 0,
                lost_tail_upper_bound_ms: Some(0),
                audio_first_packet_offset_ms: None,
                source: Some("source.mp4".into()),
                note: "test fixture".into(),
            })
            .unwrap();

        let project_file = project.join("project.json");
        let ops_file = project.join("ops.jsonl");
        let before = fs::read(&project_file).unwrap();
        let ops_before = fs::read(&ops_file).unwrap();
        let reply = post("screen_record.recover", json!({"capture_id": id}));

        assert!(
            !reply.to_string().contains(marker),
            "Recover disclosed the staging marker"
        );
        let log = fs::read_to_string(&log_path).unwrap();
        assert!(
            !log.contains(marker),
            "the engine log disclosed the staging marker"
        );
        assert!(
            log.lines().any(
                |line| line.contains("Could not save recovered recording") && line.contains(id)
            ),
            "missing capture-bound staging failure log"
        );
        assert_eq!(before, fs::read(&project_file).unwrap());
        assert_eq!(ops_before, fs::read(&ops_file).unwrap());
        for saved in [&before, &ops_before] {
            assert!(!String::from_utf8_lossy(saved).contains(marker));
        }
        assert_eq!(reply["ok"], false);
        assert_eq!(
            reply["error"],
            json!({
                "code": "io",
                "message": "The recovered recording could not be saved.",
                "cause": "Cut could not write the recovered recording.",
                "suggested_action": "Keep the original recording files. Check that the project folder and Cut data folder are writable, then try Recover again."
            })
        );
    });
    let _ = child.kill();
    let _ = child.wait();
    if let Err(failure) = outcome {
        std::panic::resume_unwind(failure);
    }
}
