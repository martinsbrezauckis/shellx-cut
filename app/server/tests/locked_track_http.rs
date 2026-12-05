//! The HTTP refusal exposes the same actionable lock details as core.
use cut_core::{Actor, Asset, ProjectStore};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn post(addr: &str, verb: &str, args: Value) -> Value {
    let body = args.to_string();
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    write!(stream, "POST /api/verb/{verb} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1.trim()).unwrap()
}

#[test]
fn locked_clip_refusal_is_actionable_over_http() {
    let root = tempfile::tempdir().unwrap();
    let mut project = ProjectStore::create(root.path(), "locked", None).unwrap();
    project
        .record_import(
            None,
            Asset {
                full_file_digest: None,
                path: "/testdata/clip.mp4".into(),
                hash: "sha256:test".into(),
                probe: Some(json!({"duration_ms":10000})),
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
            Actor::system(),
            None,
        )
        .unwrap();
    project
        .apply(
            "edit.insert",
            json!({"asset":"a1","track":"v1","at_ms":0}),
            Actor::system(),
            None,
        )
        .unwrap();
    project
        .apply(
            "edit.track_lock",
            json!({"track":"v1","on":true}),
            Actor::system(),
            None,
        )
        .unwrap();
    let project_dir = project.dir.clone();
    drop(project);
    let state = root.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let stderr_path = root.path().join("server.stderr");
    let stderr_file = std::fs::File::create(&stderr_path).unwrap();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_cutd"))
            .args(["serve", "--headless", "--addr", "127.0.0.1:0"])
            .env("SHELLX_CUT_HOME", &state)
            .env("XDG_DATA_HOME", root.path().join("data"))
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_file))
            .spawn()
            .unwrap(),
    );
    let mut addr = None;
    for _ in 0..200 {
        if let Some(status) = server.0.try_wait().unwrap() {
            panic!(
                "server exited {status}: {}",
                std::fs::read_to_string(&stderr_path).unwrap_or_default()
            );
        }
        if let Ok(discovery) = std::fs::read_to_string(state.join("engine.addr")) {
            let candidate = discovery.lines().next().unwrap_or("");
            if TcpStream::connect(candidate).is_ok() {
                addr = Some(candidate.to_owned());
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let addr = addr.unwrap_or_else(|| {
        panic!(
            "server did not start: {}",
            std::fs::read_to_string(&stderr_path).unwrap_or_default()
        )
    });
    let opened = post(&addr, "project.open", json!({"path":project_dir}));
    assert_eq!(opened["ok"], true, "{opened}");
    let response = post(&addr, "edit.grade", json!({"clip":"c1","brightness":0.2}));
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(response["error"]["code"], "conflict");
    assert_eq!(response["error"]["cause"], "Track 'v1' is locked.");
    let action = response["error"]["suggested_action"].as_str().unwrap();
    assert!(
        action.contains("edit.track_lock")
            && action.contains("v1")
            && action.contains("on:false")
            && action.contains("another track")
    );
}
