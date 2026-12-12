//! Real-process checks for the Windows engine lifecycle.
#![cfg(windows)]

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

// Exercise the desktop stop implementation with a real child process. The
// desktop's Windows child wrapper exposes the same wait and kill operations.
mod windows_identity_pipe {
    pub type Child = std::process::Child;
}
mod tools {
    pub(crate) fn appdata_tools_dir() -> Option<std::path::PathBuf> {
        None
    }
}
#[allow(dead_code)]
#[path = "../../desktop/src-tauri/src/engine_stop.rs"]
mod engine_stop;

const LIMIT: Duration = Duration::from_secs(30);

fn wait_for(label: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    loop {
        if f() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {label}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

struct OwnedProcess(windows_sys::Win32::Foundation::HANDLE);
impl OwnedProcess {
    fn open(pid: u32) -> Self {
        // SAFETY: opens only a PID produced by this test; Drop closes the handle.
        let handle = unsafe {
            OpenProcess(
                PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        assert!(
            !handle.is_null(),
            "could not open test process {pid}: {}",
            std::io::Error::last_os_error()
        );
        Self(handle)
    }
    fn exited(&self) -> bool {
        // SAFETY: self owns this valid process handle.
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
    fn kill(&self) {
        // SAFETY: this handle refers to a process started by this test.
        unsafe {
            TerminateProcess(self.0, 1);
        }
    }
}
impl Drop for OwnedProcess {
    fn drop(&mut self) {
        if !self.exited() {
            self.kill();
        }
        // SAFETY: handle belongs to this guard.
        unsafe {
            WaitForSingleObject(self.0, 5000);
            CloseHandle(self.0);
        }
    }
}

struct ChildGuard(Option<Child>);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct Parent {
    child: Child,
    pid_file: PathBuf,
    engine: Option<OwnedProcess>,
    helper_file: PathBuf,
    helper: Option<OwnedProcess>,
}
impl Drop for Parent {
    fn drop(&mut self) {
        // Obtain the engine handle before ending the parent, including on panic.
        if self.engine.is_none() {
            if let Ok(s) = fs::read_to_string(&self.pid_file) {
                if let Ok(pid) = s.trim().parse() {
                    // SAFETY: this PID was written by the engine-starting child.
                    let h = unsafe {
                        OpenProcess(
                            PROCESS_TERMINATE
                                | PROCESS_SYNCHRONIZE
                                | PROCESS_QUERY_LIMITED_INFORMATION,
                            0,
                            pid,
                        )
                    };
                    if !h.is_null() {
                        self.engine = Some(OwnedProcess(h));
                    }
                }
            }
        }
        if self.helper.is_none() {
            if let Ok(pid) = fs::read_to_string(&self.helper_file)
                .unwrap_or_default()
                .trim()
                .parse::<u32>()
            {
                // SAFETY: this PID was written by the helper started for this test.
                let h = unsafe {
                    OpenProcess(
                        PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                        0,
                        pid,
                    )
                };
                if !h.is_null() {
                    self.helper = Some(OwnedProcess(h));
                }
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn root() -> tempfile::TempDir {
    tempfile::tempdir().expect("temporary state")
}
fn free_addr() -> String {
    static USED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<u16>>> =
        std::sync::OnceLock::new();
    let mut used = USED.get_or_init(Default::default).lock().unwrap();
    for _ in 0..1024 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a temporary loopback port");
        let addr = listener.local_addr().expect("read temporary loopback port");
        if used.insert(addr.port()) {
            return addr.to_string();
        }
    }
    panic!("could not select an unused test port after 1024 attempts");
}
fn listening(addr: &str) -> bool {
    TcpStream::connect_timeout(&addr.parse().unwrap(), Duration::from_millis(100)).is_ok()
}
fn record(path: &Path) -> Option<String> {
    fs::read_to_string(path.join("engine.addr")).ok()
}
fn instance(record: &str) -> &str {
    record
        .lines()
        .find_map(|line| line.strip_prefix("instance="))
        .expect("instance line")
}
fn identity(addr: &str) -> serde_json::Value {
    let mut socket = TcpStream::connect(addr).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        socket,
        "GET /api/agent HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut raw = String::new();
    socket.read_to_string(&mut raw).unwrap();
    serde_json::from_str(raw.split_once("\r\n\r\n").unwrap().1).unwrap()
}

/// This test binary acts as a real shell parent in child mode.
#[test]
fn parent_process() {
    let Some(root) = std::env::var_os("CUT_LIFECYCLE_PARENT_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let addr = std::env::var("CUT_LIFECYCLE_ADDR").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_cutd"));
    command
        .args(["serve", "--headless", "--addr", &addr])
        .env("SHELLX_CUT_HOME", &root)
        .env_remove("CUTD_PROXY_ADDR")
        .env_remove("SHELLX_CUT_ENGINE_RUN")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if std::env::var_os("CUT_LIFECYCLE_FOLLOW").is_some() {
        command.env("SHELLX_CUT_PARENT_PID", std::process::id().to_string());
    } else {
        command.env_remove("SHELLX_CUT_PARENT_PID");
    }
    let shim = root.join("probe.cmd");
    if shim.exists() {
        command
            .env("SHELLX_CUT_FFMPEG", shim)
            .env("SHELLX_CUT_FFMPEG_AUTO", "0");
    }
    let mut engine = ChildGuard(Some(command.spawn().expect("start engine")));
    fs::write(
        root.join("engine.pid.tmp"),
        engine.0.as_ref().unwrap().id().to_string(),
    )
    .unwrap();
    fs::rename(root.join("engine.pid.tmp"), root.join("engine.pid")).unwrap();
    loop {
        if root.join("stop-request").exists() {
            let inst = record(&root)
                .map(|s| instance(&s).to_string())
                .unwrap_or_default();
            engine_stop::remember_owned_engine(&addr, &inst);
            engine_stop::stop_and_tidy(engine.0.as_mut().unwrap());
            break;
        }
        if engine.0.as_mut().unwrap().try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn start(root: &Path, addr: &str, follow: bool) -> Parent {
    let _ = fs::remove_file(root.join("engine.pid"));
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "parent_process", "--nocapture"])
        .env("CUT_LIFECYCLE_PARENT_ROOT", root)
        .env("SHELLX_CUT_HOME", root)
        .env("CUT_LIFECYCLE_ADDR", addr)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if follow {
        command.env("CUT_LIFECYCLE_FOLLOW", "1");
    } else {
        command.env_remove("CUT_LIFECYCLE_FOLLOW");
    }
    let child = command.spawn().unwrap();
    let pid_file = root.join("engine.pid");
    let mut parent = Parent {
        child,
        pid_file,
        engine: None,
        helper_file: root.join("helper.pid"),
        helper: None,
    };
    let mut pid = None;
    wait_for("engine PID", LIMIT, || {
        pid = fs::read_to_string(&parent.pid_file)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());
        pid.is_some()
    });
    parent.engine = Some(OwnedProcess::open(pid.unwrap()));
    wait_for("engine discovery and listener", LIMIT, || {
        listening(addr)
            && record(root)
                .is_some_and(|s| s.lines().next() == Some(addr) && s.contains("instance="))
    });
    parent
}
fn end_parent(parent: &mut Parent) {
    parent.child.kill().unwrap();
    parent.child.wait().unwrap();
}

#[test]
fn parent_death_stops_engine_and_clears_discovery() {
    let root = root();
    let addr = free_addr();
    let mut parent = start(root.path(), &addr, true);
    end_parent(&mut parent);
    wait_for(
        "engine to exit after parent death",
        Duration::from_secs(15),
        || parent.engine.as_ref().unwrap().exited(),
    );
    wait_for("discovery to be removed", Duration::from_secs(5), || {
        record(root.path()).is_none()
    });
    assert!(!listening(&addr), "port remains held");
}

#[test]
fn desktop_stop_removes_its_discovery_record() {
    let root = root();
    let addr = free_addr();
    let mut parent = start(root.path(), &addr, true);
    fs::write(root.path().join("stop-request"), b"stop").unwrap();
    wait_for("desktop stop to finish", LIMIT, || {
        parent.child.try_wait().unwrap().is_some()
    });
    assert!(
        parent.engine.as_ref().unwrap().exited(),
        "desktop stop left engine running"
    );
    assert!(!listening(&addr), "desktop stop left port held");
    assert!(
        record(root.path()).is_none(),
        "desktop stop left discovery file"
    );
}

#[test]
fn standalone_engine_outlives_parent() {
    let root = root();
    let addr = free_addr();
    let mut parent = start(root.path(), &addr, false);
    end_parent(&mut parent);
    let deadline = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < deadline {
        assert!(
            !parent.engine.as_ref().unwrap().exited(),
            "standalone engine exited"
        );
        assert!(listening(&addr), "standalone engine stopped listening");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(record(root.path()).is_some());
}

#[test]
fn killed_engine_record_is_replaced_by_new_instance() {
    let root = root();
    let addr = free_addr();
    let parent = start(root.path(), &addr, false);
    let old = record(root.path()).unwrap();
    parent.engine.as_ref().unwrap().kill();
    wait_for("killed engine to exit", LIMIT, || {
        parent.engine.as_ref().unwrap().exited()
    });
    assert!(!listening(&addr));
    assert_eq!(record(root.path()).as_deref(), Some(old.as_str()));
    let client = Command::new(env!("CARGO_BIN_EXE_cutd"))
        .arg("mcp")
        .env("SHELLX_CUT_HOME", root.path())
        .env_remove("CUTD_PROXY_ADDR")
        .env_remove("SHELLX_CUT_PARENT_PID")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start discovery client");
    let mut client = ChildGuard(Some(client));
    // A prestarted proxy does no discovery until the first call.
    let call = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":"project_list","arguments":{}}});
    writeln!(client.0.as_mut().unwrap().stdin.take().unwrap(), "{call}").unwrap();
    wait_for("discovery client to exit", LIMIT, || {
        client.0.as_mut().unwrap().try_wait().unwrap().is_some()
    });
    let client = client.0.take().unwrap().wait_with_output().unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&client.stdout).unwrap();
    assert_eq!(
        reply["result"]["structuredContent"]["error"]["message"],
        "Cut's engine is not open or could not prove it is Cut. Open Cut and retry."
    );
    drop(parent);
    // Keep an unrelated listener on a stale recorded address. The dead
    // run cannot reserve the home, even with an instance in engine.addr.
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let stale = old.replacen(&addr, &other.local_addr().unwrap().to_string(), 1);
    fs::write(root.path().join("engine.addr"), stale).unwrap();
    let proof = root.path().join("engine.adoption");
    if proof.exists() {
        fs::remove_file(proof).unwrap();
    }
    let next_addr = free_addr();
    let next = start(root.path(), &next_addr, false);
    let new = record(root.path()).unwrap();
    assert_ne!(instance(&old), instance(&new));
    assert_eq!(new.lines().next(), Some(next_addr.as_str()));
    drop(next);
}

#[test]
fn published_identity_matches_engine_process() {
    let root = root();
    let addr = free_addr();
    let parent = start(root.path(), &addr, false);
    let record = record(root.path()).unwrap();
    let response = identity(&addr);
    let pid: u64 = fs::read_to_string(root.path().join("engine.pid"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(response["product"], "ShellX Cut");
    assert_eq!(response["process_id"], pid);
    assert_eq!(response["instance"], instance(&record));
    drop(parent);
}

#[test]
fn killed_engine_takes_its_real_probe_with_it() {
    let root = root();
    let addr = free_addr();
    let pid_path = root.path().join("helper.pid");
    let script = format!("@echo off\r\npowershell.exe -NoProfile -NonInteractive -Command \"$PID | Set-Content -LiteralPath '{}' ; Start-Sleep -Seconds 300\"\r\n", pid_path.display().to_string().replace('\'', "''"));
    fs::write(root.path().join("probe.cmd"), script).unwrap();
    let mut parent = start(root.path(), &addr, false);
    // This process is a sibling of the engine, outside its job.
    let bystander = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!(
            "Start-Sleep -Seconds 300 # {}",
            root.path().display()
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start unrelated bystander");
    let mut bystander = ChildGuard(Some(bystander));
    let address = addr.clone();
    let request = std::thread::spawn(move || {
        if let Ok(mut socket) = TcpStream::connect(&address) {
            let body = r#"{"refresh":true}"#;
            let _ = write!(socket, "POST /api/verb/system.doctor HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let mut response = String::new();
            let _ = socket.read_to_string(&mut response);
        }
    });
    let mut pid = None;
    wait_for("the engine's real probe helper", LIMIT, || {
        pid = fs::read_to_string(&pid_path)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());
        pid.is_some()
    });
    parent.helper = Some(OwnedProcess::open(pid.unwrap()));
    assert!(
        !parent.helper.as_ref().unwrap().exited(),
        "probe helper exited before engine"
    );
    assert!(
        bystander.0.as_mut().unwrap().try_wait().unwrap().is_none(),
        "bystander exited before engine"
    );
    parent.engine.as_ref().unwrap().kill();
    wait_for(
        "helper to exit with killed engine",
        Duration::from_secs(15),
        || parent.helper.as_ref().unwrap().exited(),
    );
    assert!(
        bystander.0.as_mut().unwrap().try_wait().unwrap().is_none(),
        "unrelated bystander was stopped"
    );
    drop(parent);
    request.join().unwrap();
}

cut_core::isolate_test_process!();
