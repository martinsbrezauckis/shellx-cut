//! Private transport to this shell's spawned child. No capture command lives here.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

pub(crate) const ENV_BRIDGE_SECRET: &str = "SHELLX_CUT_REGION_BRIDGE_SECRET";
pub(crate) const ENV_DESKTOP_EPOCH: &str = "SHELLX_CUT_REGION_DESKTOP_EPOCH";
pub(crate) const ENV_CUTD_EPOCH: &str = "SHELLX_CUT_REGION_CUTD_EPOCH";
pub(crate) const ENV_DESKTOP_PID: &str = "SHELLX_CUT_REGION_DESKTOP_PID";

const BRIDGE_PATH: &str = "/api/private/foreground-region-selection";
const MAX_RESPONSE_BYTES: u64 = 1_048_576;
const BRIDGE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(crate) struct ForegroundRegionBridge {
    pub(crate) addr: String,
    secret: String,
    desktop_epoch: String,
    cutd_epoch: String,
    child_pid: Option<u32>,
    // One foreground picker / handoff at a time; clones share the pending value.
    pub(crate) session: Arc<tokio::sync::Mutex<BridgeSession>>,
}

#[derive(Default)]
pub(crate) struct BridgeSession {
    pub(crate) pending: Option<String>,
    pub(crate) picker: Option<(String, u64)>,
    generation: u64,
}

impl BridgeSession {
    pub(crate) fn begin_picker(&mut self) -> Result<(String, u64), String> {
        self.generation = self.generation.checked_add(1).ok_or_else(unavailable)?;
        let claim = random_hex("region_picker_", 32)?;
        self.picker = Some((claim.clone(), self.generation));
        Ok((claim, self.generation))
    }
}

impl ForegroundRegionBridge {
    pub(crate) fn for_spawned_child(addr: String) -> Result<Self, String> {
        let socket = addr.parse::<SocketAddr>().map_err(|_| unavailable())?;
        // Port 0 is the placeholder for "let the engine pick": the desktop
        // asks for it when the default port is busy (for example TIME_WAIT
        // sockets of the previous engine right after a quick quit and reopen)
        // and writes the engine's real port into `addr` once it reports it.
        // `submit` refuses to connect while the port is still 0.
        if !socket.ip().is_loopback() {
            return Err(unavailable());
        }
        Ok(Self {
            addr,
            secret: random_hex("region_bridge_", 32)?,
            desktop_epoch: random_hex("desktop_epoch_", 32)?,
            cutd_epoch: random_hex("cutd_epoch_", 32)?,
            child_pid: None,
            session: Arc::new(tokio::sync::Mutex::new(BridgeSession::default())),
        })
    }

    pub(crate) fn bind_spawned_child(&mut self, child_pid: u32) -> Result<(), String> {
        if child_pid == 0 || self.child_pid.is_some() {
            return Err(unavailable());
        }
        self.child_pid = Some(child_pid);
        Ok(())
    }

    pub(crate) fn apply_to_child(&self, command: &mut std::process::Command) {
        command
            .env(ENV_BRIDGE_SECRET, &self.secret)
            .env(ENV_DESKTOP_EPOCH, &self.desktop_epoch)
            .env(ENV_CUTD_EPOCH, &self.cutd_epoch)
            .env(ENV_DESKTOP_PID, std::process::id().to_string());
    }

    pub(crate) async fn request(&self, operation: Value) -> Result<Value, String> {
        let bridge = self.clone();
        tauri::async_runtime::spawn_blocking(move || bridge.submit(operation))
            .await
            .map_err(|_| unavailable())?
    }

    fn submit(&self, operation: Value) -> Result<Value, String> {
        let child_pid = self.child_pid.ok_or_else(unavailable)?;
        let request_id = random_hex("region_request_", 32)?;
        let body = serde_json::to_vec(&json!({
            "request_id": request_id,
            "desktop_epoch": self.desktop_epoch,
            "cutd_epoch": self.cutd_epoch,
            "operation": operation,
        }))
        .map_err(|_| unavailable())?;
        let socket = self.addr.parse::<SocketAddr>().map_err(|_| unavailable())?;
        if !socket.ip().is_loopback() || socket.port() == 0 {
            return Err(unavailable());
        }
        let mut stream =
            TcpStream::connect_timeout(&socket, BRIDGE_TIMEOUT).map_err(|_| unavailable())?;
        stream
            .set_read_timeout(Some(BRIDGE_TIMEOUT))
            .map_err(|_| unavailable())?;
        stream
            .set_write_timeout(Some(BRIDGE_TIMEOUT))
            .map_err(|_| unavailable())?;
        let request = format!(
            "POST {BRIDGE_PATH} HTTP/1.1\r\n\
             Host: {}\r\n\
             Content-Type: application/json\r\n\
             Content-Length: {}\r\n\
             X-ShellX-Cut-Region-Bridge: {}\r\n\
             X-ShellX-Cut-Desktop-Epoch: {}\r\n\
             X-ShellX-Cut-Cutd-Epoch: {}\r\n\
             X-ShellX-Cut-Cutd-Pid: {child_pid}\r\n\
             Connection: close\r\n\r\n",
            self.addr,
            body.len(),
            self.secret,
            self.desktop_epoch,
            self.cutd_epoch,
        );
        stream
            .write_all(request.as_bytes())
            .and_then(|_| stream.write_all(&body))
            .map_err(|_| unavailable())?;
        let mut raw = Vec::new();
        Read::by_ref(&mut stream)
            .take(MAX_RESPONSE_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(|_| unavailable())?;
        if raw.len() as u64 > MAX_RESPONSE_BYTES {
            return Err(unavailable());
        }
        decode_response(&raw)
    }
}

fn decode_response(raw: &[u8]) -> Result<Value, String> {
    let raw = std::str::from_utf8(raw).map_err(|_| unavailable())?;
    if raw
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        != Some("200")
    {
        return Err(unavailable());
    }
    let (_, body) = raw.split_once("\r\n\r\n").ok_or_else(unavailable)?;
    let reply: Value = serde_json::from_str(body).map_err(|_| unavailable())?;
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        // Never forward an untyped response that might contain a native ID or
        // ticket in an error. The private server has no durable error output.
        return Err(
            match reply.pointer("/error/cause").and_then(Value::as_str) {
                Some("an active recording owns the capture source") => {
                    "Stop and save the current recording before choosing or changing an area."
                }
                Some("another native area picker owns this recording service") => {
                    "Finish choosing the current area, or press Escape, then try again."
                }
                _ => {
                    "The selected area could not be used. Choose the area again in the desktop app."
                }
            }
            .to_string(),
        );
    }
    reply.get("result").cloned().ok_or_else(unavailable)
}

pub(crate) fn unavailable() -> String {
    "Choose the area in the desktop app connected to its own recording service. Reopen Cut if the connection stopped.".to_string()
}

fn random_hex(prefix: &str, bytes: usize) -> Result<String, String> {
    let mut random = vec![0_u8; bytes];
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    let mut value = String::with_capacity(prefix.len() + bytes * 2);
    value.push_str(prefix);
    for byte in random {
        use std::fmt::Write as _;
        write!(value, "{byte:02x}").expect("writing to String cannot fail");
    }
    Ok(value)
}
