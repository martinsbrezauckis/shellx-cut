//! The remembered export folder is per-user state: it lives in the state home
//! (`SHELLX_CUT_HOME`) like the recent-projects list, so an engine started with
//! an isolated home never reads or writes the person's real setting, and the
//! choice survives an engine restart in that same home.

#![cfg(unix)]

use anyhow::Context;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Engine {
    child: Child,
    addr: String,
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// A TCP connection alone can succeed against a different listener. Only
// send verbs once the engine identifies itself as the child we just started.
fn ready_addr(discovery: &Path, pid: u32) -> anyhow::Result<String> {
    let record = fs::read_to_string(discovery)?;
    let mut lines = record.lines();
    let addr: SocketAddr = lines.next().unwrap_or_default().parse()?;
    anyhow::ensure!(
        addr.ip().is_loopback() && addr.port() != 0,
        "invalid engine address"
    );
    let instance = lines
        .find_map(|line| line.strip_prefix("instance="))
        .filter(|id| !id.is_empty())
        .context("missing engine instance")?;

    let timeout = Duration::from_secs(2);
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    write!(
        stream,
        "GET /api/agent HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )?;
    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .context("missing agent response body")?;
    anyhow::ensure!(headers.starts_with("HTTP/1.1 200 "), "agent request failed");
    let info: serde_json::Value = serde_json::from_str(body)?;
    anyhow::ensure!(
        info["process_id"] == pid && info["instance"] == instance,
        "engine identity mismatch at {addr}"
    );
    Ok(addr.to_string())
}

fn start(state: &Path, home: &Path, data: &Path) -> Engine {
    // Drop kills the previous child, so its discovery file can survive a restart.
    let discovery = state.join("engine.addr");
    if let Err(error) = fs::remove_file(&discovery) {
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    }
    let child = Command::new(env!("CARGO_BIN_EXE_cutd"))
        .args(["serve", "--headless", "--addr", "127.0.0.1:0"])
        .env("SHELLX_CUT_HOME", state)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_DATA_HOME", data)
        .stdout(Stdio::null())
        .spawn()
        .expect("start cutd");
    let pid = child.id();
    let mut engine = Engine {
        child,
        addr: String::new(),
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    engine.addr = loop {
        if let Some(status) = engine.child.try_wait().expect("poll cutd") {
            panic!("cutd (pid={pid}) exited before readiness: {status}");
        }
        match ready_addr(&discovery, pid) {
            Ok(addr) => break addr,
            Err(error) if Instant::now() >= deadline => {
                panic!("cutd (pid={pid}) did not become ready: {error}");
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    engine
}

fn verb(engine: &Engine, name: &str, body: &str) -> serde_json::Value {
    let mut stream = TcpStream::connect(&engine.addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    write!(
        stream,
        "POST /api/verb/{name} HTTP/1.0\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        engine.addr,
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    serde_json::from_str(response.split_once("\r\n\r\n").expect("http body").1).expect("json")
}

fn files_named(root: &Path, name: &str, found: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && !path.is_symlink() {
            files_named(&path, name, found);
        } else if path.file_name().is_some_and(|n| n == name) {
            found.push(path);
        }
    }
}

#[test]
fn an_isolated_engine_keeps_the_export_folder_in_its_own_state_home() {
    let root = tempfile::tempdir().unwrap();
    let (state, home, data) = (
        root.path().join("state"),
        root.path().join("home"),
        root.path().join("data"),
    );
    for dir in [&state, &home, &data] {
        fs::create_dir_all(dir).unwrap();
    }
    let chosen = root.path().join("deliveries");
    fs::create_dir(&chosen).unwrap();
    fs::set_permissions(&chosen, fs::Permissions::from_mode(0o700)).unwrap();
    let chosen = chosen.canonicalize().unwrap();

    {
        let engine = start(&state, &home, &data);
        let set = verb(
            &engine,
            "project.set_output_dir",
            &format!(r#"{{"dir":{}}}"#, serde_json::json!(chosen)),
        );
        assert_eq!(set["ok"], true, "{set}");
    }
    // The file is in the state home, and nowhere else the engine could have put
    // per-user data (the home folder and the data folder stay free of it).
    let saved = state.join("export-folder.json");
    assert!(
        saved.is_file(),
        "the choice is remembered in SHELLX_CUT_HOME"
    );
    let mut elsewhere = Vec::new();
    files_named(&home, "export-folder.json", &mut elsewhere);
    files_named(&data, "export-folder.json", &mut elsewhere);
    assert!(
        elsewhere.is_empty(),
        "the real per-user places stay untouched: {elsewhere:?}"
    );

    // A new engine in the same home still has it; one in another home does not.
    let again = start(&state, &home, &data);
    let read = verb(&again, "project.get_output_dir", "{}");
    assert_eq!(read["result"]["dir"], serde_json::json!(chosen), "{read}");
    let other = root.path().join("other");
    fs::create_dir_all(&other).unwrap();
    let stranger = start(&other.join("state"), &other, &other.join("data"));
    let none = verb(&stranger, "project.get_output_dir", "{}");
    assert_eq!(none["result"]["dir"], serde_json::Value::Null, "{none}");
}

#[test]
fn a_persistence_failure_reports_an_error_and_keeps_the_prior_choice() {
    let root = tempfile::tempdir().unwrap();
    let (state, home, data) = (
        root.path().join("state"),
        root.path().join("home"),
        root.path().join("data"),
    );
    for dir in [&state, &home, &data] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();

    let first = root.path().join("first");
    let second = root.path().join("second");
    for dir in [&first, &second] {
        fs::create_dir(dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let first = first.canonicalize().unwrap();
    let second = second.canonicalize().unwrap();

    // 1. No prior choice: block export-folder.json by making it a non-empty directory.
    let saved = state.join("export-folder.json");
    fs::create_dir(&saved).unwrap();
    fs::write(saved.join("blocker"), b"busy").unwrap();
    {
        let engine = start(&state, &home, &data);
        let set_err = verb(
            &engine,
            "project.set_output_dir",
            &format!(r#"{{"dir":{}}}"#, serde_json::json!(first)),
        );
        assert_eq!(
            set_err["ok"], false,
            "expected error when save fails: {set_err}"
        );
        let status = verb(&engine, "project.get_output_dir", "{}");
        assert_eq!(
            status["result"]["dir"],
            serde_json::Value::Null,
            "in-memory choice must remain unset: {status}"
        );
    }
    {
        let again = start(&state, &home, &data);
        let status = verb(&again, "project.get_output_dir", "{}");
        assert_eq!(status["result"]["dir"], serde_json::Value::Null, "{status}");
    }
    fs::remove_dir_all(&saved).unwrap();

    // 2. Prior choice exists: persist `first`, then lock both the file and state dir.
    {
        let engine = start(&state, &home, &data);
        let set_ok = verb(
            &engine,
            "project.set_output_dir",
            &format!(r#"{{"dir":{}}}"#, serde_json::json!(first)),
        );
        assert_eq!(set_ok["ok"], true, "{set_ok}");
        assert!(saved.is_file());

        fs::set_permissions(&saved, fs::Permissions::from_mode(0o444)).unwrap();
        fs::set_permissions(&state, fs::Permissions::from_mode(0o500)).unwrap();

        let change_err = verb(
            &engine,
            "project.set_output_dir",
            &format!(r#"{{"dir":{}}}"#, serde_json::json!(second)),
        );
        assert_eq!(
            change_err["ok"], false,
            "expected error when overwriting saved folder fails: {change_err}"
        );
        let after_change = verb(&engine, "project.get_output_dir", "{}");
        assert_eq!(
            after_change["result"]["dir"],
            serde_json::json!(first),
            "in-memory choice must keep prior folder: {after_change}"
        );

        let clear_err = verb(&engine, "project.set_output_dir", "{}");
        assert_eq!(
            clear_err["ok"], false,
            "expected error when clearing saved folder fails: {clear_err}"
        );
        let after_clear = verb(&engine, "project.get_output_dir", "{}");
        assert_eq!(
            after_clear["result"]["dir"],
            serde_json::json!(first),
            "in-memory choice must keep prior folder after failed clear: {after_clear}"
        );
    }
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&saved, fs::Permissions::from_mode(0o600)).unwrap();
    {
        let again = start(&state, &home, &data);
        let status = verb(&again, "project.get_output_dir", "{}");
        assert_eq!(
            status["result"]["dir"],
            serde_json::json!(first),
            "restart readback must match prior choice: {status}"
        );
    }
}

cut_core::isolate_test_process!();
