#[cfg(unix)]
#[path = "../../desktop/src-tauri/src/desktop_identity_pipe.rs"]
mod desktop_identity_pipe;
#[cfg(windows)]
#[path = "../src/desktop_identity_pipe.rs"]
mod engine_identity_pipe;
#[path = "../../desktop/src-tauri/src/spawn_gate.rs"]
#[allow(dead_code)]
mod spawn_gate;
#[cfg(windows)]
#[path = "../../desktop/src-tauri/src/windows_identity_pipe.rs"]
#[allow(dead_code)]
mod windows_identity_pipe;

use futures_util::{SinkExt, StreamExt};
use std::io::{Read, Write};
#[cfg(windows)]
use std::net::TcpListener;
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, Message},
};

fn free_loopback_addr() -> String {
    static USED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<u16>>> =
        std::sync::OnceLock::new();
    let mut used = USED.get_or_init(Default::default).lock().unwrap();
    for _ in 0..1024 {
        // A listening socket can be copied into a child forked by another test thread;
        // a probe can then connect to a listener nobody serves.
        #[cfg(unix)]
        let addr = {
            use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let flags = libc::SOCK_CLOEXEC;
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let flags = 0;
            let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | flags, 0) };
            assert!(
                fd >= 0,
                "create test socket: {}",
                std::io::Error::last_os_error()
            );
            let socket = unsafe { OwnedFd::from_raw_fd(fd) };
            assert!(
                unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } >= 0,
                "set close-on-exec: {}",
                std::io::Error::last_os_error()
            );
            let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            #[cfg(target_vendor = "apple")]
            {
                addr.sin_len = std::mem::size_of::<libc::sockaddr_in>() as _;
            }
            addr.sin_family = libc::AF_INET as _;
            addr.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
            let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
            assert_eq!(
                unsafe {
                    libc::bind(
                        socket.as_raw_fd(),
                        (&addr as *const libc::sockaddr_in).cast(),
                        len,
                    )
                },
                0,
                "bind test socket: {}",
                std::io::Error::last_os_error()
            );
            assert_eq!(
                unsafe {
                    libc::getsockname(
                        socket.as_raw_fd(),
                        (&mut addr as *mut libc::sockaddr_in).cast(),
                        &mut len,
                    )
                },
                0,
                "read test socket: {}",
                std::io::Error::last_os_error()
            );
            std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, u16::from_be(addr.sin_port))
        };
        #[cfg(windows)]
        let addr = TcpListener::bind("127.0.0.1:0")
            .expect("bind a temporary loopback port")
            .local_addr()
            .expect("read temporary loopback port");
        if used.insert(addr.port()) {
            return addr.to_string();
        }
    }
    panic!("could not select an unused test port after 1024 attempts");
}

enum OwnedChild {
    Standard(Child),
    #[cfg(windows)]
    Private(windows_identity_pipe::Child),
}

impl OwnedChild {
    fn kill(&mut self) -> std::io::Result<()> {
        match self {
            Self::Standard(child) => child.kill(),
            #[cfg(windows)]
            Self::Private(child) => child.kill(),
        }
    }

    fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        match self {
            Self::Standard(child) => child.wait(),
            #[cfg(windows)]
            Self::Private(child) => child.wait(),
        }
    }
}

struct Server(OwnedChild);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_relay_when_ready(addr: &str) -> Socket {
    loop {
        let mut request = format!("ws://{addr}/api/events")
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("Origin", format!("http://{addr}").parse().unwrap());
        match connect_async(request).await {
            Ok((socket, _)) => return socket,
            Err(tokio_tungstenite::tungstenite::Error::Io(error))
                if error.kind() == std::io::ErrorKind::ConnectionRefused =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => panic!("server websocket did not connect: {error}"),
        }
    }
}

async fn next_state(socket: &mut Socket) -> serde_json::Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = socket.next().await.unwrap().unwrap();
            let value: serde_json::Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if value["type"] == "ui_state" {
                break value;
            }
        }
    })
    .await
    .expect("UI state event")
}

async fn registration(socket: &mut Socket, desktop: bool) {
    let frame = tokio::time::timeout(Duration::from_secs(2), socket.next())
        .await
        .expect("registration acknowledgement")
        .unwrap()
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"type": "ui_registered", "desktop": desktop})
    );
}

fn ui_state(addr: &str) -> serde_json::Value {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(stream, "POST /api/verb/ui.state HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

async fn wait_for_clients(addr: &str, count: u64) -> serde_json::Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let state = ui_state(addr);
            if state["result"]["ui_clients"] == count {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("client count")
}

#[tokio::test]
async fn relay_rejects_other_origins_and_unverified_update_facts() {
    let root = tempfile::tempdir().unwrap();
    let addr = free_loopback_addr();
    let identity = "a".repeat(64);
    let mut command = Command::new(env!("CARGO_BIN_EXE_cutd"));
    command
        .args(["serve", "--headless", "--addr", &addr])
        .env("SHELLX_CUT_HOME", root.path())
        .env("SHELLX_CUT_FFMPEG_AUTO", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    let owned =
        OwnedChild::Standard(desktop_identity_pipe::spawn(&mut command, &identity).unwrap());
    #[cfg(windows)]
    let log_path = root.path().join("cutd.log");
    #[cfg(windows)]
    let owned = OwnedChild::Private(
        windows_identity_pipe::spawn(
            &mut command,
            &identity,
            Some(&std::fs::File::create(&log_path).unwrap()),
        )
        .unwrap(),
    );
    let mut server = Server(owned);
    let deadline = Instant::now() + Duration::from_secs(15);
    while TcpStream::connect(&addr).is_err() {
        assert!(Instant::now() < deadline, "server did not start");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let url = format!("ws://{addr}/api/events");
    let mut wrong = url.clone().into_client_request().unwrap();
    wrong
        .headers_mut()
        .insert("Origin", "http://127.0.0.1:1".parse().unwrap());
    let error = connect_async(wrong)
        .await
        .expect_err("another origin must be refused");
    assert!(
        matches!(error, tokio_tungstenite::tungstenite::Error::Http(response) if response.status() == 403)
    );

    let (mut native, _) = connect_async(url.clone()).await.unwrap();
    native
        .send(Message::Text(r#"{"type":"ui_hello"}"#.into()))
        .await
        .unwrap();
    let refusal = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = native.next().await.unwrap().unwrap();
            let value: serde_json::Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if value.get("error").is_some() {
                break value;
            }
        }
    })
    .await
    .expect("native client refusal");
    assert_eq!(refusal["error"]["code"], "forbidden");
    assert!(refusal["error"]["suggested_action"].is_string());

    let mut request = url.clone().into_client_request().unwrap();
    request
        .headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    let (mut browser, _) = connect_async(request).await.unwrap();
    browser.send(Message::Text(r#"{"type":"ui_state","state":{"update":{"offered_version":"forged"},"panel":"timeline"}}"#.into())).await.unwrap();
    let forged = next_state(&mut browser).await;
    assert!(forged["state"].get("update").is_none());
    assert_eq!(forged["state"]["panel"], "timeline");
    assert_eq!(ui_state(&addr)["result"]["state_window"], "browser");
    browser
        .send(Message::Text(
            serde_json::json!({"type":"ui_state", "state":{
                "text":vec!["x".repeat(4_000); 17]
            }})
            .to_string(),
        ))
        .await
        .unwrap();
    let refused = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = browser.next().await.unwrap().unwrap();
            let value: serde_json::Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if value["type"] == "ui_state_error" {
                break value;
            }
        }
    })
    .await
    .expect("state push refusal frame");
    assert_eq!(refused["error"]["code"], "state_too_large");
    assert!(refused["error"]["cause"].is_string());
    assert!(refused["error"]["suggested_action"].is_string());
    assert_eq!(ui_state(&addr)["result"]["panel"], "timeline");

    let mut request = url.clone().into_client_request().unwrap();
    request
        .headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    let (mut late, _) = connect_async(request).await.unwrap();
    late.send(Message::Text(r#"{"type":"ui_hello"}"#.into()))
        .await
        .unwrap();
    registration(&mut late, false).await;
    let registered = ui_state(&addr);
    assert_eq!(registered["result"]["ui_clients"], 2);
    assert_eq!(registered["result"]["desktop_connected"], false);
    late.send(Message::Text(
        serde_json::json!({"type":"ui_hello", "desktop_identity":"wrong"}).to_string(),
    ))
    .await
    .unwrap();
    registration(&mut late, false).await;
    late.send(Message::Text(
        serde_json::json!({"type":"ui_hello", "desktop_identity":identity}).to_string(),
    ))
    .await
    .unwrap();
    registration(&mut late, true).await;
    assert_eq!(ui_state(&addr)["result"]["desktop_connected"], true);
    late.send(Message::Text(
        serde_json::json!({"type":"ui_hello", "desktop_identity":identity}).to_string(),
    ))
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(200), late.next())
            .await
            .is_err(),
        "verified socket ignores another hello"
    );
    let update_addr = addr.clone();
    let update = tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect(&update_addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let body = r#"{"operation":"read"}"#;
        write!(stream, "POST /api/verb/ui.update HTTP/1.1\r\nHost: {update_addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    });
    let frame = tokio::time::timeout(Duration::from_secs(5), late.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let command: serde_json::Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    assert_eq!(command["verb"], "ui.update");
    late.send(Message::Text(serde_json::json!({"type":"ui_command_result", "verb":"ui.update", "request_id":command["request_id"], "applied":true, "state":{}}).to_string())).await.unwrap();
    assert!(update.await.unwrap().contains("200 OK"));
    late.close(None).await.unwrap();
    wait_for_clients(&addr, 1).await;

    let mut request = url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    let (mut desktop, _) = connect_async(request).await.unwrap();
    desktop
        .send(Message::Text(
            serde_json::json!({"type":"ui_hello","desktop_identity":identity}).to_string(),
        ))
        .await
        .unwrap();
    let ack = tokio::time::timeout(Duration::from_secs(2), desktop.next())
        .await
        .expect("registration acknowledgement")
        .unwrap()
        .unwrap();
    let ack: serde_json::Value = serde_json::from_str(ack.to_text().unwrap()).unwrap();
    assert_eq!(
        ack,
        serde_json::json!({"type":"ui_registered", "desktop":true})
    );
    let registered = ui_state(&addr);
    assert_eq!(registered["result"]["ui_clients"], 2);
    assert_eq!(registered["result"]["desktop_connected"], true);
    desktop
        .send(Message::Text(
            r#"{"type":"ui_state","state":{"update":{"offered_version":"real"}}}"#.into(),
        ))
        .await
        .unwrap();
    let verified = next_state(&mut desktop).await;
    assert_eq!(verified["state"]["update"]["offered_version"], "real");
    assert_eq!(ui_state(&addr)["result"]["state_window"], "desktop");
    assert!(!verified.to_string().contains(&identity));

    browser.close(None).await.unwrap();
    wait_for_clients(&addr, 1).await;
    let mut request = format!("ws://{addr}/api/events")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    let (mut newer, _) = connect_async(request).await.unwrap();
    newer.send(Message::Text(r#"{"type":"ui_state","state":{"panel":"newer","update":{"offered_version":"forged"}}}"#.into())).await.unwrap();
    next_state(&mut newer).await;
    let observed = wait_for_clients(&addr, 2).await;
    assert_eq!(observed["result"]["state_window"], "desktop");
    assert!(
        observed["result"].get("panel").is_none(),
        "browser state must not appear under the desktop window"
    );
    assert_eq!(
        observed["result"]["update"]["offered_version"], "real",
        "ordinary state must not erase desktop update"
    );
    newer.close(None).await.unwrap();
    let observed = wait_for_clients(&addr, 1).await;
    assert_eq!(
        observed["result"]["update"]["offered_version"], "real",
        "ordinary disconnect must retain desktop update"
    );
    // Keep a browser registered so ui.state remains available after the desktop leaves.
    let mut request = format!("ws://{addr}/api/events")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    let (mut remaining, _) = connect_async(request).await.unwrap();
    remaining
        .send(Message::Text(r#"{"type":"ui_hello"}"#.into()))
        .await
        .unwrap();
    wait_for_clients(&addr, 2).await;
    desktop.close(None).await.unwrap();
    let observed = wait_for_clients(&addr, 1).await;
    assert!(
        observed["result"].get("update").is_none(),
        "desktop disconnect must drop its update"
    );
    assert_eq!(observed["result"]["state_window"], "browser");
    assert!(observed["result"].get("panel").is_none());
    assert!(observed["result"]["state_message"]
        .as_str()
        .unwrap()
        .contains("has not shared"));
    let _ = server.0.kill();
    let _ = server.0.wait();
    #[cfg(unix)]
    let mut output = String::new();
    #[cfg(unix)]
    match &mut server.0 {
        OwnedChild::Standard(child) => {
            child
                .stdout
                .take()
                .unwrap()
                .read_to_string(&mut output)
                .unwrap();
            child
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut output)
                .unwrap();
        }
    }
    #[cfg(windows)]
    let output = std::fs::read_to_string(log_path).unwrap();
    assert!(
        !output.contains(&identity),
        "server output included the identity"
    );
}

#[tokio::test]
async fn absent_or_wrong_launch_channel_cannot_claim_desktop() {
    for launch_identity in [None, Some("b".repeat(64))] {
        let root = tempfile::tempdir().unwrap();
        let addr = free_loopback_addr();
        let mut command = Command::new(env!("CARGO_BIN_EXE_cutd"));
        command
            .args(["serve", "--headless", "--addr", &addr])
            .env("SHELLX_CUT_HOME", root.path())
            .env("SHELLX_CUT_FFMPEG_AUTO", "0")
            .env_remove("SHELLX_CUT_DESKTOP_RELAY_IDENTITY")
            .env_remove("SHELLX_CUT_DESKTOP_RELAY_PIPE")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = match launch_identity {
            #[cfg(unix)]
            Some(identity) => {
                OwnedChild::Standard(desktop_identity_pipe::spawn(&mut command, &identity).unwrap())
            }
            #[cfg(windows)]
            Some(identity) => OwnedChild::Private(
                windows_identity_pipe::spawn(&mut command, &identity, None).unwrap(),
            ),
            None => OwnedChild::Standard(command.spawn().unwrap()),
        };
        let _server = Server(child);
        let mut socket =
            tokio::time::timeout(Duration::from_secs(15), connect_relay_when_ready(&addr))
                .await
                .expect("server websocket did not connect within 15 seconds");
        socket
            .send(Message::Text(
                serde_json::json!({"type":"ui_hello", "desktop_identity":"a".repeat(64)})
                    .to_string(),
            ))
            .await
            .unwrap();
        socket
            .send(Message::Text(
                r#"{"type":"ui_state","state":{"update":{"offered_version":"forged"}}}"#.into(),
            ))
            .await
            .unwrap();
        let state = next_state(&mut socket).await;
        assert!(state["state"].get("update").is_none());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn idle_launch_writer_does_not_delay_engine_or_claim_desktop() {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let root = tempfile::tempdir().unwrap();
    let addr = free_loopback_addr();
    let (reader, _idle_writer) = std::io::pipe().unwrap();
    let fd = reader.as_raw_fd();
    let mut command = Command::new(env!("CARGO_BIN_EXE_cutd"));
    command
        .args(["serve", "--headless", "--addr", &addr])
        .env("SHELLX_CUT_HOME", root.path())
        .env("SHELLX_CUT_FFMPEG_AUTO", "0")
        .env("SHELLX_CUT_DESKTOP_RELAY_PIPE", fd.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        command.pre_exec(move || {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let started = Instant::now();
    let child = command.spawn().unwrap();
    drop(reader);
    let _server = Server(OwnedChild::Standard(child));
    // The engine's channel deadline is 2 s; the rest is start-up time on a slow machine.
    while TcpStream::connect(&addr).is_err() {
        assert!(
            started.elapsed() < Duration::from_secs(8),
            "idle channel stalled startup"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut request = format!("ws://{addr}/api/events")
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", format!("http://{addr}").parse().unwrap());
    let (mut socket, _) = connect_async(request).await.unwrap();
    socket
        .send(Message::Text(
            serde_json::json!({"type":"ui_hello", "desktop_identity":"a".repeat(64)}).to_string(),
        ))
        .await
        .unwrap();
    socket
        .send(Message::Text(
            r#"{"type":"ui_state","state":{"update":{"offered_version":"forged"}}}"#.into(),
        ))
        .await
        .unwrap();
    let state = next_state(&mut socket).await;
    assert!(state["state"].get("update").is_none());
}

#[cfg(windows)]
#[tokio::test]
async fn idle_launch_writer_does_not_delay_engine_or_claim_desktop() {
    let root = tempfile::tempdir().unwrap();
    let addr = free_loopback_addr();
    let mut command = Command::new(env!("CARGO_BIN_EXE_cutd"));
    command
        .args(["serve", "--headless", "--addr", &addr])
        .env("SHELLX_CUT_HOME", root.path())
        .env("SHELLX_CUT_FFMPEG_AUTO", "0");
    let (child, _idle_writer) = windows_identity_pipe::spawn_unwritten(&mut command, None).unwrap();
    let _server = Server(OwnedChild::Private(child));
    // Creating the Windows process can wait on the launcher lock and on
    // loading a cold executable. The engine can read the idle pipe once it
    // has launched. Bound the WebSocket handshake from that point.
    let mut socket = tokio::time::timeout(Duration::from_secs(8), connect_relay_when_ready(&addr))
        .await
        .expect("idle channel stalled startup");
    socket
        .send(Message::Text(
            serde_json::json!({"type":"ui_hello", "desktop_identity":"a".repeat(64)}).to_string(),
        ))
        .await
        .unwrap();
    socket
        .send(Message::Text(
            r#"{"type":"ui_state","state":{"update":{"offered_version":"forged"}}}"#.into(),
        ))
        .await
        .unwrap();
    let state = next_state(&mut socket).await;
    assert!(state["state"].get("update").is_none());
}

#[cfg(windows)]
#[test]
fn a_later_engine_child_cannot_recover_the_launch_channel() {
    const STAGE: &str = "CUT_PIPE_TEST_STAGE";
    const PIPE: &str = "SHELLX_CUT_DESKTOP_RELAY_PIPE";
    let marker = "a".repeat(64);
    match std::env::var(STAGE).as_deref() {
        Ok("engine") => {
            use windows_sys::Win32::System::Console::{
                GetStdHandle, SetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
            };

            let handle = std::env::var(PIPE)
                .expect("launch handle")
                .parse::<usize>()
                .expect("numeric handle");
            let launch_stdin = handle as *mut std::ffi::c_void;
            assert_eq!(unsafe { GetStdHandle(STD_INPUT_HANDLE) }, launch_stdin);

            // The launcher's stdout is NUL. Naming a non-pipe must not clear
            // or close the unrelated stdin registration.
            let null = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
            assert_ne!(unsafe { SetStdHandle(STD_INPUT_HANDLE, null) }, 0);
            std::env::set_var(PIPE, (null as usize).to_string());
            assert_eq!(engine_identity_pipe::read_identity(), None);
            assert_eq!(unsafe { GetStdHandle(STD_INPUT_HANDLE) }, null);
            assert_ne!(unsafe { SetStdHandle(STD_INPUT_HANDLE, launch_stdin) }, 0);
            std::env::set_var(PIPE, handle.to_string());

            assert_eq!(engine_identity_pipe::read_identity(), Some(marker));
            assert!(
                unsafe { GetStdHandle(STD_INPUT_HANDLE) }.is_null(),
                "the engine left the consumed launch handle registered as stdin"
            );
            let mut flags = 0;
            assert_eq!(
                unsafe {
                    windows_sys::Win32::Foundation::GetHandleInformation(
                        handle as *mut std::ffi::c_void,
                        &mut flags,
                    )
                },
                0,
                "the engine kept the consumed channel open"
            );
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "a_later_engine_child_cannot_recover_the_launch_channel",
                    "--nocapture",
                ])
                .env(STAGE, "tool")
                .stdin(Stdio::inherit())
                .output()
                .expect("start a later child");
            assert!(
                output.status.success(),
                "later child failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        Ok("tool") => {
            assert!(std::env::var_os(PIPE).is_none());
            assert!(!std::env::vars_os().any(|(key, value)| {
                key.to_string_lossy().contains(&marker) || value.to_string_lossy().contains(&marker)
            }));
        }
        _ => {
            let log_path =
                std::env::temp_dir().join(format!("cut-later-child-{}.log", std::process::id()));
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "a_later_engine_child_cannot_recover_the_launch_channel",
                    "--nocapture",
                ])
                .env(STAGE, "engine");
            let log = std::fs::File::create(&log_path).unwrap();
            let mut child = windows_identity_pipe::spawn(&mut command, &marker, Some(&log))
                .expect("start engine probe");
            let status = child.wait().expect("wait for engine probe");
            drop(log);
            let output = std::fs::read_to_string(&log_path).unwrap_or_default();
            let _ = std::fs::remove_file(log_path);
            assert!(status.success(), "engine probe exited {status}: {output}");
        }
    }
}
