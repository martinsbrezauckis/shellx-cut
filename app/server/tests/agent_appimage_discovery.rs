//! End-to-end `/api/agent` discovery and effective MCP mode verification.
//!
//! Ensures:
//! - On a Linux AppImage layout built with `scripts/lib/appimage-host-stack.sh`,
//!   `GET /api/agent` reports `<AppImage> mcp` for proxy mode and marks
//!   `runtime.standalone` unavailable instead of advertising a command whose
//!   `AppRun` drops `--standalone` and silently runs in proxy mode.
//! - On non-AppImage installs (`.deb`/`.rpm`, Windows, macOS), `runtime.standalone`
//!   retains `command` + `["mcp", "--standalone"]` and running that exact
//!   advertised command against a live server refuses in standalone mode.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

cut_core::isolate_test_process!();

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_cutd_serve(
    exe: &Path,
    home: &Path,
    appimage: Option<&Path>,
    appdir: Option<&Path>,
) -> (ChildGuard, String) {
    let mut cmd = Command::new(exe);
    cmd.args(["serve", "--headless", "--addr", "127.0.0.1:0"])
        .env("SHELLX_CUT_HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    match appimage {
        Some(path) => {
            cmd.env("APPIMAGE", path);
        }
        None => {
            cmd.env_remove("APPIMAGE");
        }
    }
    match appdir {
        Some(path) => {
            cmd.env("APPDIR", path);
        }
        None => {
            cmd.env_remove("APPDIR");
        }
    }
    let child = ChildGuard(cmd.spawn().expect("spawn cutd serve"));
    let addr_file = home.join("engine.addr");
    let deadline = Instant::now() + Duration::from_secs(15);
    let addr = loop {
        if let Ok(raw) = std::fs::read_to_string(&addr_file) {
            if let Some(first) = raw.lines().next().map(str::trim).filter(|s| !s.is_empty()) {
                if TcpStream::connect(first).is_ok() {
                    break first.to_string();
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for engine.addr at {}",
            addr_file.display()
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    (child, addr)
}

fn http_get_agent(addr: &str) -> serde_json::Value {
    let mut stream = TcpStream::connect(addr).expect("connect to cutd");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let req = format!("GET /api/agent HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    stream.read_to_string(&mut raw).unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").expect("HTTP response");
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "unexpected status: {head}"
    );
    serde_json::from_str(body).expect("valid /api/agent JSON")
}

fn mcp_initialize(command: &str, args: &[String], home: &Path) -> serde_json::Value {
    let mut child = Command::new(command)
        .args(args)
        .env("SHELLX_CUT_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn MCP command");
    {
        let mut stdin = child.stdin.take().unwrap();
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "agent-appimage-discovery-test", "version": "1" }
            }
        });
        writeln!(stdin, "{req}").unwrap();
        stdin.flush().unwrap();
    }
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let _ = child.kill();
    let _ = child.wait();
    serde_json::from_str(line.trim()).expect("MCP initialize response JSON")
}

fn json_string_args(value: &serde_json::Value) -> Vec<String> {
    value
        .as_array()
        .expect("args array")
        .iter()
        .map(|item| item.as_str().expect("string arg").to_string())
        .collect()
}

#[test]
fn non_appimage_standalone_command_refuses_live_server_in_effective_standalone_mode() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let cutd = PathBuf::from(env!("CARGO_BIN_EXE_cutd"));

    let (_server, addr) = spawn_cutd_serve(&cutd, &home, None, None);
    let info = http_get_agent(&addr);

    assert!(
        info["runtime"]["standalone"].get("available").is_none(),
        "non-AppImage discovery must keep standalone schema unchanged: {}",
        info["runtime"]["standalone"]
    );
    let standalone_cmd = info["runtime"]["standalone"]["command"]
        .as_str()
        .expect("non-AppImage standalone command");
    let standalone_args = json_string_args(&info["runtime"]["standalone"]["args"]);
    assert_eq!(
        std::fs::canonicalize(standalone_cmd).unwrap(),
        std::fs::canonicalize(&cutd).unwrap()
    );
    assert_eq!(standalone_args, vec!["mcp", "--standalone"]);
    assert_eq!(
        info["runtime"]["standalone"]["warning"],
        "refused while a Cut engine is running; standalone owns separate state"
    );

    // Verify the advertised proxy command connects via MCP stdio on all platforms.
    let proxy_cmd = info["runtime"]["mcp_proxy"]["command"]
        .as_str()
        .expect("non-AppImage proxy command");
    let proxy_args = json_string_args(&info["runtime"]["mcp_proxy"]["args"]);
    assert_eq!(
        std::fs::canonicalize(proxy_cmd).unwrap(),
        std::fs::canonicalize(&cutd).unwrap()
    );
    assert_eq!(proxy_args, vec!["mcp"]);
    let init = mcp_initialize(proxy_cmd, &proxy_args, &home);
    assert_eq!(init["result"]["serverInfo"]["name"], "shellx-cut");

    // Execute the exact advertised standalone command against the live server
    // to prove its effective mode is standalone (refused), never proxy.
    let output = Command::new(standalone_cmd)
        .args(&standalone_args)
        .env("SHELLX_CUT_HOME", &home)
        .stdin(Stdio::null())
        .output()
        .expect("run advertised standalone command");
    assert!(
        !output.status.success(),
        "advertised standalone command must refuse while engine is running"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--standalone refused"),
        "expected standalone refusal, got stderr={stderr}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn appimage_discovery_advertises_no_proxy_disguised_standalone_command() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let apps = temp.path().join("apps");
    let appdir = temp.path().join(".mount_CutDiscovery");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::create_dir_all(appdir.join("usr/bin")).unwrap();
    std::fs::create_dir_all(appdir.join("usr/lib")).unwrap();

    // Build an AppDir with the real appimage-host-stack.sh so AppRun matches
    // shipped AppImage argument handling (`mcp` drops all later args).
    let cutd_in_mount = appdir.join("usr/bin/cutd");
    let src_cutd = Path::new(env!("CARGO_BIN_EXE_cutd"));
    if std::fs::hard_link(src_cutd, &cutd_in_mount).is_err() {
        std::fs::copy(src_cutd, &cutd_in_mount).unwrap();
    }
    let dummy_shell = appdir.join("usr/bin/shellx-cut");
    std::fs::write(&dummy_shell, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&dummy_shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(appdir.join("usr/lib/libwebkit2gtk-4.1.so.0"), b"ELF").unwrap();

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let stack_script = repo_root.join("scripts/lib/appimage-host-stack.sh");
    let stack_status = Command::new("bash")
        .arg(&stack_script)
        .arg(&appdir)
        .status()
        .expect("run appimage-host-stack.sh");
    assert!(stack_status.success(), "appimage-host-stack.sh failed");

    // Simulated AppImage entrypoint invoking AppDir/AppRun with APPIMAGE+APPDIR.
    let appimage = apps.join("ShellX-Cut.AppImage");
    let launcher = format!(
        "#!/bin/sh\nexport APPIMAGE=\"{}\"\nexport APPDIR=\"{}\"\nexec \"{}\" \"$@\"\n",
        appimage.display(),
        appdir.display(),
        appdir.join("AppRun").display()
    );
    std::fs::write(&appimage, launcher).unwrap();
    std::fs::set_permissions(&appimage, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (_server, addr) = spawn_cutd_serve(&cutd_in_mount, &home, Some(&appimage), Some(&appdir));
    let info = http_get_agent(&addr);

    // Proxy command must point to the AppImage and connect as MCP proxy.
    let proxy_cmd = info["runtime"]["mcp_proxy"]["command"]
        .as_str()
        .expect("proxy command");
    let proxy_args = json_string_args(&info["runtime"]["mcp_proxy"]["args"]);
    assert_eq!(proxy_cmd, appimage.to_string_lossy());
    assert_eq!(proxy_args, vec!["mcp"]);
    let init = mcp_initialize(proxy_cmd, &proxy_args, &home);
    assert_eq!(init["result"]["serverInfo"]["name"], "shellx-cut");

    // If a standalone command is advertised at all, execute it to prove it
    // does NOT silently run in proxy mode against the live engine.
    if let Some(cmd) = info["runtime"]["standalone"]["command"].as_str() {
        let args = json_string_args(&info["runtime"]["standalone"]["args"]);
        let output = Command::new(cmd)
            .args(&args)
            .env("SHELLX_CUT_HOME", &home)
            .stdin(Stdio::piped())
            .output()
            .expect("run advertised standalone command");
        assert!(
            !output.status.success(),
            "AppImage advertised standalone command `{cmd} {args:?}` silently succeeded (proxy mode) instead of refusing or being marked unavailable!"
        );
    }

    let expected_reason = "the AppImage starts only the proxy (`<AppImage> mcp`); standalone needs a .deb/.rpm install or the engine binary";
    assert_eq!(info["runtime"]["standalone"]["available"], false);
    assert!(
        info["runtime"]["standalone"]["command"].is_null(),
        "AppImage runtime.standalone.command must be null, got {}",
        info["runtime"]["standalone"]["command"]
    );
    assert_eq!(info["runtime"]["standalone"]["args"], serde_json::json!([]));
    assert_eq!(info["runtime"]["standalone"]["reason"], expected_reason);
}
