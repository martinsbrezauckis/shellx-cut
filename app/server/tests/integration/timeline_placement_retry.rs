use super::{http_at, wait_for_engine};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

const MARKER: &str = "timeline-retry-private-marker";
const VERB: &str = "edit.insert_linked";

struct PlacementEngine {
    child: Child,
    root: tempfile::TempDir,
    project: PathBuf,
    addr: String,
}

impl PlacementEngine {
    fn start() -> Self {
        let root = tempfile::Builder::new().prefix(MARKER).tempdir().unwrap();
        let mut store = cut_core::ProjectStore::create(root.path(), "placement", None).unwrap();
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
        let project = store.dir.clone();
        drop(store);
        let child = Command::new(env!("CARGO_BIN_EXE_cutd"))
            .args(["serve", "--headless", "--addr", "127.0.0.1:0"])
            .env("SHELLX_CUT_HOME", root.path().join("state"))
            .env("SHELLX_CUT_PROJECTS_DIR", root.path())
            .env("SHELLX_CUT_FFMPEG_AUTO", "0")
            .env("NO_COLOR", "1")
            .stdout(Stdio::null())
            .stderr(fs::File::create(root.path().join("engine.log")).unwrap())
            .spawn()
            .expect("start cutd");
        let mut engine = Self {
            child,
            root,
            project,
            addr: String::new(),
        };
        engine.addr = wait_for_engine(&engine.root.path().join("state")).expect("wait for cutd");
        let opened = engine.post("project.open", &json!({"path": engine.project}));
        assert_eq!(opened["ok"], true, "{opened}");
        engine
    }

    fn post(&self, verb: &str, body: &Value) -> Value {
        http_at(
            &self.addr,
            "POST",
            &format!("/api/verb/{verb}"),
            Some(&body.to_string()),
            Some("application/json"),
        )
    }

    fn mcp(&self, args: &Value) -> Value {
        let mut proxy = Command::new(env!("CARGO_BIN_EXE_cutd"))
            .arg("mcp")
            .env("SHELLX_CUT_HOME", self.root.path().join("state"))
            .env("CUTD_PROXY_ADDR", &self.addr)
            .env_remove("CUTD_PROXY_ACTOR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start MCP proxy");
        writeln!(
            proxy.stdin.take().unwrap(),
            "{}",
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "edit_insert_linked", "arguments": args}
            })
        )
        .unwrap();
        let output = proxy.wait_with_output().unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        serde_json::from_slice(&output.stdout).expect("MCP reply")
    }

    fn state(&self) -> Value {
        let reply = self.post("project.state", &json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.root.path().join("engine.log")).unwrap()
    }
}

impl Drop for PlacementEngine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn placement(request_id: &str) -> Value {
    json!({
        "request_id": request_id,
        "asset": "a1", "at_ms": 0, "video_track": "v1", "audio_track": "a1t",
        "src_range_ms": [0, 1000], "ripple": false
    })
}

fn assert_safe_refusal(rest: &Value, mcp: &Value, error: &Value) {
    for envelope in [rest, mcp] {
        let wire = envelope.to_string();
        assert!(!wire.contains(MARKER), "{wire}");
        assert!(!wire.contains("expected value at line"), "{wire}");
        assert!(!wire.contains("os error"), "{wire}");
    }
    assert_eq!(*rest, json!({"ok": false, "error": error}));
    assert_eq!(mcp["result"]["isError"], true, "{mcp}");
    assert_eq!(mcp["result"]["structuredContent"], *rest, "{mcp}");
    let mcp_text: Value =
        serde_json::from_str(mcp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(mcp_text, *rest);
}

fn corrupt_placement_retry(
    label: &str,
    corrupt: impl FnOnce(&Path),
    expected_error: Value,
    diagnostic: &str,
) {
    let engine = PlacementEngine::start();
    let request_id = format!("placement-retry-{label}");
    let args = placement(&request_id);
    let placed = engine.post(VERB, &args);
    assert_eq!(placed["ok"], true, "{placed}");
    assert_eq!(
        engine.post(VERB, &args),
        placed,
        "a healthy receipt replays"
    );
    let receipt_dir = engine.project.join("request-receipts");
    let mut receipts = fs::read_dir(receipt_dir).unwrap();
    let receipt = receipts.next().unwrap().unwrap().path();
    assert!(receipts.next().is_none());
    let before = engine.state();
    let journal = engine.project.join("ops.jsonl");
    let journal_before = fs::read(&journal).unwrap();
    corrupt(&receipt);
    let rest = engine.post(VERB, &args);
    let mcp = engine.mcp(&args);
    println!("TIMELINE_RETRY_{label}={rest}");
    println!("TIMELINE_MCP_RETRY_{label}={mcp}");
    assert_safe_refusal(&rest, &mcp, &expected_error);
    assert_eq!(engine.post(VERB, &args), rest);
    assert_eq!(engine.state(), before);
    assert_eq!(fs::read(journal).unwrap(), journal_before);
    let log = engine.log();
    assert!(!log.contains(MARKER), "{log}");
    assert!(
        log.lines()
            .any(|line| line.contains(&request_id) && line.contains(diagnostic)),
        "{log}"
    );
}

#[test]
fn timeline_placement_retry_oversized_receipt_is_path_free() {
    corrupt_placement_retry(
        "oversized",
        |path| {
            fs::OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_len(16 * 1024 * 1024 + 1)
                .unwrap()
        },
        json!({
            "code": "io",
            "message": "mutation response receipt is larger than 16 MiB, so it was not read",
            "cause": "The saved request result exceeds the size Cut can read.",
            "suggested_action": "delete the receipt from the project's request-receipts folder, then retry the request with a new request_id"
        }),
        "Oversized",
    );
}

#[test]
fn timeline_placement_retry_malformed_receipt_is_path_free() {
    corrupt_placement_retry(
        "malformed",
        |path| fs::write(path, b"!").unwrap(),
        json!({
            "code": "io",
            "message": "mutation response receipt is corrupt",
            "cause": "The saved request result is damaged.",
            "suggested_action": "inspect the receipt and project journal before retrying"
        }),
        "Syntax",
    );
}

#[test]
fn timeline_placement_retry_journal_read_failure_uses_read_wording() {
    let engine = PlacementEngine::start();
    let args = placement("placement-retry-journal-read");
    let placed = engine.post(VERB, &args);
    assert_eq!(placed["ok"], true, "{placed}");
    let before = engine.state();
    let journal = engine.project.join("ops.jsonl");
    let hidden = engine.project.join("journal-held-for-test");
    let journal_before = fs::read(&journal).unwrap();
    fs::rename(&journal, &hidden).unwrap();
    let rest = engine.post(VERB, &args);
    let mcp = engine.mcp(&args);
    let mut uncontrolled_args = args.clone();
    uncontrolled_args
        .as_object_mut()
        .unwrap()
        .remove("request_id");
    let uncontrolled = engine.post(VERB, &uncontrolled_args);
    fs::rename(hidden, &journal).unwrap();
    println!("TIMELINE_RETRY_read={rest}");
    println!("TIMELINE_MCP_RETRY_read={mcp}");
    assert_safe_refusal(
        &rest,
        &mcp,
        &json!({
            "code": "io",
            "message": "The timeline edit could not be started.",
            "cause": "Cut could not read the project history.",
            "suggested_action": "Check that the project folder and its files are writable and that the drive has free space. Reopen the project and try the edit again."
        }),
    );
    assert_eq!(
        uncontrolled, rest,
        "resolving the next operation ID also reads history"
    );
    assert_eq!(
        engine.post(VERB, &args),
        placed,
        "the original request can replay"
    );
    assert_eq!(engine.state(), before);
    assert_eq!(fs::read(journal).unwrap(), journal_before);
}
