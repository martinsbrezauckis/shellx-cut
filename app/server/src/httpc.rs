//! httpc.rs — minimal loopback HTTP/1.1 client (no extra dependency).
//!
//! Role: lets `cutd mcp` and `cutd verb` PROXY to a running `cutd serve` on
//! the engine recorded in this home. The address and instance are public.
//! A fresh proof binds a single command to its authenticated TCP stream.

mod connection;

use cut_core::{error_codes, CutError};
use std::time::Instant;

#[cfg(test)]
use std::{
    io::{Read, Write},
    net::TcpStream,
    time::Duration,
};

#[path = "adoption_acl.rs"]
pub(crate) mod adoption_acl;

/// The default server address verbs are proxied to.
pub const SERVER_ADDR: &str = "127.0.0.1:6161";

/// Path of the engine-address discovery file. `cutd serve` writes its bound
/// addr here on start so `cutd mcp` / `cutd verb` reach it even on a FALLBACK
/// port (when :6161 was held by another process and the Tauri shell picked an
/// OS-assigned port). An explicit `SHELLX_CUT_HOME` keeps test launches in
/// their attempt state; ordinary launches use the app-data root so a separate
/// MCP process can find the same server. The OS temp dir is the last fallback.
#[cfg(test)]
fn discovery_path() -> Option<std::path::PathBuf> {
    // Tests run in parallel in ONE process, so the override is thread-local (env
    // vars are process-global). A unit test never resolves the person's real
    // engine.addr: without its own override it gets a path in a per-process temp
    // folder that nobody writes (so it reads "no engine recorded"). A guard test
    // pins this.
    Some(
        TEST_DISCOVERY_PATH
            .with(|c| c.borrow().clone())
            .unwrap_or_else(|| {
                std::env::temp_dir()
                    .join(format!("cutd-unit-test-state-{}", std::process::id()))
                    .join("engine.addr")
            }),
    )
}

#[cfg(not(test))]
fn discovery_path() -> Option<std::path::PathBuf> {
    discovery_path_for(
        std::env::var_os("SHELLX_CUT_HOME").as_deref(),
        cut_media::toolpath::appdata_tools_dir().and_then(|p| p.parent().map(|x| x.to_path_buf())),
        &std::env::temp_dir(),
    )
}

fn discovery_path_for(
    cut_home: Option<&std::ffi::OsStr>,
    appdata_root: Option<std::path::PathBuf>,
    temp_root: &std::path::Path,
) -> Option<std::path::PathBuf> {
    if let Some(home) = cut_home.filter(|home| !home.is_empty()) {
        let root = std::path::PathBuf::from(home);
        if !root.is_absolute()
            || !root.is_dir()
            || root
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return None;
        }
        return Some(root.join("engine.addr"));
    }
    Some(
        appdata_root
            .unwrap_or_else(|| temp_root.to_path_buf())
            .join("engine.addr"),
    )
}

#[cfg(test)]
thread_local! {
    /// Per-test override of [`discovery_path`] (see its comment) — `None` in production.
    static TEST_DISCOVERY_PATH: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
    /// Per-test stand-in for `CUTD_PROXY_ADDR` (the real environment variable is
    /// never read in a unit test).
    static TEST_PROXY_ENV: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };

}

/// The product name an engine reports on `/api/agent` and a client requires
/// before it sends a verb.
pub const PRODUCT_NAME: &str = "ShellX Cut";

/// Prefix of the second line of `engine.addr`.
const INSTANCE_KEY: &str = "instance=";
const ADOPTION_FILE: &str = "engine.adoption";
const ADOPTION_DOMAIN: &[u8] = b"shellx-cut/engine-adoption/v1\0";

/// Per-process secret used to prove to the desktop shell that a running
/// engine is genuinely Cut's own instance. Never serialized on HTTP endpoints.
fn adoption_secret() -> Option<&'static [u8; 32]> {
    static SECRET: std::sync::OnceLock<Option<[u8; 32]>> = std::sync::OnceLock::new();
    SECRET
        .get_or_init(|| {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes).ok()?;
            Some(bytes)
        })
        .as_ref()
}

fn hmac_sha256(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for (index, &byte) in key.iter().enumerate() {
        ipad[index] ^= byte;
        opad[index] ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    outer.finalize().into()
}

/// Compute a nonce-bound HMAC-SHA256 proof for `GET /api/agent?challenge=...`.
pub fn adoption_proof(addr: &str, challenge: &str) -> Option<String> {
    if addr.is_empty()
        || challenge.len() < 32
        || challenge.len() > 128
        || !challenge.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some(hex::encode(proof_digest(
        adoption_secret()?,
        instance_id(),
        addr,
        challenge,
    )))
}

fn proof_digest(secret: &[u8; 32], instance: &str, addr: &str, challenge: &str) -> [u8; 32] {
    let mut message = Vec::with_capacity(
        ADOPTION_DOMAIN.len() + instance.len() + addr.len() + challenge.len() + 2,
    );
    message.extend_from_slice(ADOPTION_DOMAIN);
    message.extend_from_slice(instance.as_bytes());
    message.push(0);
    message.extend_from_slice(addr.as_bytes());
    message.push(0);
    message.extend_from_slice(challenge.as_bytes());
    hmac_sha256(secret, &message)
}

/// A random value fixed for the life of this process. The engine writes it into
/// `engine.addr` at start and returns it from `/api/agent`, so a client can tell
/// this engine from another program, or from an older engine that reused the
/// port, even when the product name and version match.
pub fn instance_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let mut bytes = [0u8; 16];
        if getrandom::fill(&mut bytes).is_err() {
            // No system randomness: fall back to values that still differ per
            // process start (time and pid) rather than an empty identity.
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default();
            bytes[..8].copy_from_slice(&(now as u64).to_le_bytes());
            bytes[8..12].copy_from_slice(&std::process::id().to_le_bytes());
        }
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    })
}

/// What `engine.addr` holds: the bound address on the first line, then
/// `instance=<id>`. A file written before the instance line existed holds the
/// address alone.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DiscoveryRecord {
    addr: String,
    instance: Option<String>,
}

fn parse_record(text: &str) -> Option<DiscoveryRecord> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let addr = lines.next()?.to_string();
    let instance = lines
        .find_map(|line| line.strip_prefix(INSTANCE_KEY))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    Some(DiscoveryRecord { addr, instance })
}

/// The address the caller NAMED through `CUTD_PROXY_ADDR`, if any.
#[cfg(test)]
fn proxy_env() -> Option<String> {
    TEST_PROXY_ENV.with(|c| c.borrow().clone())
}

#[cfg(not(test))]
fn proxy_env() -> Option<String> {
    std::env::var("CUTD_PROXY_ADDR")
        .ok()
        .filter(|addr| !addr.is_empty())
}

/// Contained Chat MCP processes may have a disposable HOME. Give only
/// Cut's child the original discovery directory, never the proof key.
pub(crate) fn chat_discovery_home() -> String {
    discovery_path()
        .and_then(|path| path.parent().map(std::path::Path::to_path_buf))
        .filter(|home| home.is_absolute() && home != &std::env::temp_dir())
        .and_then(|home| home.into_os_string().into_string().ok())
        .unwrap_or_default()
}

/// Record the bound address and this engine's instance for proxy discovery
/// (best effort). A missing or mismatched pair disables proxy requests.
pub fn publish_listener(addr: &str, upstream: &str) {
    publish(addr, instance_id(), upstream);
}

fn write_adoption_record(
    discovery_path: &std::path::Path,
    addr: &str,
    instance: &str,
    upstream: &str,
) {
    if discovery_path.file_name() != Some(std::ffi::OsStr::new("engine.addr")) {
        return;
    }
    let Some(secret) = adoption_secret() else {
        return;
    };
    if discovery_path.parent().is_none() {
        return;
    }
    let adoption_path = discovery_path.with_file_name(ADOPTION_FILE);
    let payload = serde_json::json!({
        "addr": addr,
        "instance": instance,
        "secret": hex::encode(secret),
        "upstream": upstream,
    })
    .to_string();
    let _ = adoption_acl::write_private_file(&adoption_path, payload.as_bytes());
}

#[cfg(test)]
fn write_discovery(addr: &str) {
    publish_listener(addr, addr);
}

#[cfg(test)]
fn write_discovery_record(addr: &str, instance: &str) {
    publish(addr, instance, addr);
}

fn publish(addr: &str, instance: &str, upstream: &str) {
    let Some(path) = discovery_path() else { return };
    if let Some(parent) = path.parent() {
        if parent != std::env::temp_dir() {
            let _ = crate::userdata::create_private_state_home_at(parent);
        } else {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let _ = std::fs::write(&path, format!("{addr}\n{INSTANCE_KEY}{instance}\n"));
    write_adoption_record(&path, addr, instance, upstream);
}

/// Remove the discovery file on graceful shutdown (best-effort), unless a
/// newer engine has already rewritten it with its own instance.
pub fn clear_discovery() {
    let Some(path) = discovery_path() else { return };
    let ours = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| parse_record(&text))
        .is_none_or(|record| {
            record
                .instance
                .as_deref()
                .is_none_or(|i| i == instance_id())
        });
    if ours {
        let _ = std::fs::remove_file(&path);
    }
    if path.file_name() == Some(std::ffi::OsStr::new("engine.addr")) {
        let adoption = path.with_file_name(ADOPTION_FILE);
        let adoption_ours = std::fs::read_to_string(&adoption)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|v| {
                v.get("instance")
                    .and_then(|s| s.as_str())
                    .map(|s| s == instance_id())
            })
            .unwrap_or(false);
        if adoption_ours {
            let _ = std::fs::remove_file(adoption);
        }
    }
}

fn read_record() -> Option<DiscoveryRecord> {
    parse_record(&std::fs::read_to_string(discovery_path()?).ok()?)
}

/// Resolve the address again on every call. No unrecorded default port
/// can prove it belongs to this user. An explicit Chat destination can
/// never silently switch to another address.
fn verified_connection() -> Result<(String, connection::Proved), CutError> {
    let deadline = Instant::now() + connection::PROBE_LIMIT;
    let record = read_record().ok_or_else(|| connection::refused("Cut has no recorded engine."))?;
    let instance = record
        .instance
        .filter(|v| !v.is_empty())
        .ok_or_else(|| connection::refused("Cut has no recorded engine instance."))?;
    if let Some(named) = proxy_env() {
        if named != record.addr {
            let error =
                connection::refused("The named address differs from Cut's recorded address.");
            // Preserve the suggestion for a bad explicit override. No command
            // or authorization is ever sent to the alternative.
            if connection::prove(&record.addr, &instance, deadline).is_ok() {
                return Err(error.with_suggested_action(format!(
                    "To use the verified engine at {}, unset CUTD_PROXY_ADDR and retry.",
                    record.addr
                )));
            }
            return Err(error);
        }
    }
    let stream = connection::prove(&record.addr, &instance, deadline)?;
    Ok((record.addr, stream))
}

pub fn locate() -> Option<String> {
    verified_connection().ok().map(|(addr, _)| addr)
}

/// Address hint for the Chat launcher. The proxy always verifies for itself.
pub fn server_addr() -> String {
    locate().unwrap_or_else(|| SERVER_ADDR.to_owned())
}

/// POST /api/verb/{name} with a JSON body; returns the parsed envelope.
/// Blocking — callers are the (already blocking) MCP stdio loop and the CLI.
pub fn post_verb(name: &str, args: &serde_json::Value) -> Result<serde_json::Value, CutError> {
    post_verb_with_bearer(name, args, None)
}

/// A private Chat proxy passes only its short-lived restricted grant. The
/// external CLI/MCP credential selection is handled by the later connection
/// policy; this helper does not read or fall back to those credentials.
pub fn post_verb_with_bearer(
    name: &str,
    args: &serde_json::Value,
    bearer: Option<&str>,
) -> Result<serde_json::Value, CutError> {
    let authorization = if let Some(bearer) = bearer {
        // A Chat grant belongs to the engine named by this turn. Never use
        // engine discovery if the contained child lost its named address.
        if proxy_env().is_none() {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "the private Chat connection has no engine address",
                "CUTD_PROXY_ADDR is missing from the contained child",
            )
            .with_suggested_action("Start a new Agent Chat turn in Cut."));
        }
        if bearer.len() != 64 || !bearer.as_bytes().iter().all(u8::is_ascii_hexdigit) {
            return Err(CutError::new(
                error_codes::INVALID_ARGS,
                "the private Chat connection is invalid",
                "the private grant has an invalid shape",
            )
            .with_suggested_action("Start a new Agent Chat turn in Cut."));
        }
        format!("Authorization: Bearer {bearer}\r\n")
    } else {
        String::new()
    };
    // Agent Chat assigns every spawned MCP proxy a unique, informational actor
    // identity. Keep it out of the request unless it is a bounded header-safe
    // value; malformed inherited environment must never enable header injection.
    let actor_header = std::env::var("CUTD_PROXY_ACTOR")
        .ok()
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 160
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_' | '.' | '/'))
        })
        .map(|value| format!("X-Cut-Actor: {value}\r\n"))
        .unwrap_or_default();
    let (_, peer) = verified_connection()?;
    let addr = peer.peer()?;
    let body = args.to_string();
    let request = format!(
        "POST /api/verb/{name} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n{authorization}{actor_header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    parse_body(&peer.post_verb(name, &request)?)
}

/// Split headers/body and parse the body as JSON (handles the chunked case
/// defensively by stripping chunk-size lines when detected).
fn parse_body(raw: &[u8]) -> Result<serde_json::Value, CutError> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text.split_once("\r\n\r\n").ok_or_else(|| {
        CutError::new(
            error_codes::IO,
            "the reply could not be read",
            "the response has no header and body separator",
        ).with_suggested_action("Check the current project state before retrying, and report the unreadable reply if it continues.")
    })?;
    let body = if head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        // Concatenate chunk payloads (sizes are hex lines between payloads).
        let mut out = String::new();
        let mut rest = body;
        while let Some((size_line, after)) = rest.split_once("\r\n") {
            let Ok(size) = usize::from_str_radix(size_line.trim(), 16) else {
                break;
            };
            if size == 0 {
                break;
            }
            out.push_str(&after[..size.min(after.len())]);
            rest = after.get(size + 2..).unwrap_or("");
        }
        out
    } else {
        body.to_string()
    };
    serde_json::from_str(body.trim()).map_err(|e| {
        CutError::new(
            error_codes::IO,
            "the reply could not be read",
            e.to_string(),
        ).with_suggested_action("Check the current project state before retrying, and report the unreadable reply if it continues.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_uses_attempt_state_before_user_appdata_and_keeps_desktop_fallbacks() {
        let attempt_home = std::env::current_dir().unwrap();
        let user_appdata = attempt_home.join("different-user-appdata");
        let user_temp = attempt_home.join("different-user-temp");
        assert_eq!(
            discovery_path_for(
                Some(attempt_home.as_os_str()),
                Some(user_appdata.clone()),
                &user_temp,
            ),
            Some(attempt_home.join("engine.addr")),
        );
        assert_eq!(
            discovery_path_for(None, Some(user_appdata.clone()), &user_temp),
            Some(user_appdata.join("engine.addr")),
        );
        assert_eq!(
            discovery_path_for(None, None, &user_temp),
            Some(user_temp.join("engine.addr")),
        );
    }

    #[test]
    fn invalid_explicit_discovery_home_never_falls_back_into_user_appdata() {
        let root = std::env::current_dir().unwrap();
        let user_appdata = root.join("different-user-appdata");
        for invalid in [
            std::path::PathBuf::from("relative-home"),
            root.join("missing-discovery-home"),
            root.join("..").join("invalid-discovery-home"),
        ] {
            assert_eq!(
                discovery_path_for(Some(invalid.as_os_str()), Some(user_appdata.clone()), &root),
                None,
                "invalid home {invalid:?} must not select user AppData",
            );
        }
    }

    #[test]
    fn unreachable_server_error_names_a_stale_discovery_file() {
        let path = isolate("dead");
        write_discovery("127.0.0.1:1");
        let err = post_verb("project.state", &serde_json::json!({})).unwrap_err();
        assert_eq!(err.message, connection::REFUSAL);
        assert!(err.cause.contains("recorded engine address"));
        assert_eq!(err.suggested_action.as_deref(), Some("Open Cut and retry."));
        release(&path);
    }

    #[test]
    fn stale_note_only_for_a_dead_recorded_address() {
        let path = isolate("stale-note");
        let error = || post_verb("project.state", &serde_json::json!({})).unwrap_err();
        assert!(!error().cause.contains("Nothing answered"));
        let peer = FakePeer::start("{}");
        write_discovery(&peer.addr);
        assert!(!error().cause.contains("Nothing answered"));
        write_discovery("127.0.0.1:1");
        assert!(error().cause.contains("Nothing answered"));
        release(&path);
    }

    /// A loopback "peer" for the tests. `agent` is the full reply to
    /// `GET /api/agent` (`None` = answer with something that is not HTTP). It
    /// serves several requests per connection and records every byte it
    /// receives, so a test can prove a verb body never reached it.
    struct FakePeer {
        addr: String,
        raw: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl FakePeer {
        fn start(agent_json: &str) -> Self {
            Self::start_with(Some(agent_json.to_string()))
        }

        fn start_with(agent_json: Option<String>) -> Self {
            Self::serve(agent_json, false)
        }

        fn genuine() -> Self {
            let engine = Self::serve(Some(engine_json(instance_id())), true);
            write_discovery(&engine.addr);
            engine
        }

        fn serve(agent_json: Option<String>, signed: bool) -> Self {
            use std::sync::atomic::Ordering;
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap().to_string();
            let raw = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (raw2, stop2) = (raw.clone(), stop.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop2.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut stream) = stream else { continue };
                    let (raw3, mut body) = (raw2.clone(), agent_json.clone());
                    std::thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(1500)));
                        let mut pending: Vec<u8> = Vec::new();
                        let mut buf = [0u8; 4096];
                        loop {
                            let n = stream.read(&mut buf).unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            raw3.lock().unwrap().extend_from_slice(&buf[..n]);
                            pending.extend_from_slice(&buf[..n]);
                            // Answer the identity request as soon as its head is in.
                            let text = String::from_utf8_lossy(&pending).into_owned();
                            if text.starts_with("GET /api/agent") && text.contains("\r\n\r\n") {
                                pending.clear();
                                if signed {
                                    let target = text.split_whitespace().nth(1).unwrap();
                                    let challenge = target
                                        .split_once("challenge=")
                                        .unwrap()
                                        .1
                                        .split('&')
                                        .next()
                                        .unwrap();
                                    let mut info: serde_json::Value =
                                        serde_json::from_str(body.as_ref().unwrap()).unwrap();
                                    info["adoption_proof"] = serde_json::json!(adoption_proof(
                                        &stream.local_addr().unwrap().to_string(),
                                        challenge
                                    )
                                    .unwrap());
                                    body = Some(info.to_string());
                                }
                                let reply = match &body {
                                    Some(json) => format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json}",
                                        json.len()
                                    ),
                                    None => "garbage that is not http\r\n\r\n".to_string(),
                                };
                                let _ = stream.write_all(reply.as_bytes());
                            } else if text.starts_with("POST ") && text.contains("\r\n\r\n") {
                                let reply = "{\"ok\":true,\"result\":{}}";
                                let _ = write!(
                                    stream,
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                                    reply.len()
                                );
                                break;
                            }
                        }
                    });
                }
            });
            Self { addr, raw, stop }
        }

        /// Everything the peer has received, as text.
        fn received(&self) -> String {
            String::from_utf8_lossy(&self.raw.lock().unwrap()).into_owned()
        }

        /// Whether any verb request (or its body) reached the peer.
        fn saw_verb(&self) -> bool {
            let all = self.received();
            all.contains("/api/verb") || all.contains("/secret/project")
        }
    }

    impl Drop for FakePeer {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = TcpStream::connect(&self.addr); // wake the accept loop
        }
    }

    fn isolate(name: &str) -> std::path::PathBuf {
        let tmp = std::env::temp_dir().join(format!(
            "engine.addr.{name}.{:?}.{}",
            std::thread::current().id(),
            std::process::id()
        ));
        let tmp = tmp.join("engine.addr");
        TEST_DISCOVERY_PATH.with(|c| *c.borrow_mut() = Some(tmp.clone()));
        tmp
    }

    fn release(tmp: &std::path::Path) {
        let _ = std::fs::remove_file(tmp);
        let _ = std::fs::remove_file(tmp.with_file_name(ADOPTION_FILE));
        let _ = std::fs::remove_dir(tmp.parent().unwrap());
        TEST_DISCOVERY_PATH.with(|c| *c.borrow_mut() = None);
        TEST_PROXY_ENV.with(|c| *c.borrow_mut() = None);
    }

    fn engine_json(instance: &str) -> String {
        format!(
            "{{\"product\":\"ShellX Cut\",\"version\":\"{}\",\"instance\":\"{instance}\"}}",
            env!("CARGO_PKG_VERSION")
        )
    }

    /// The file keeps the address on its first line and the instance on the
    /// second; a file from an older engine (address alone) still reads.
    #[test]
    fn engine_addr_holds_the_address_then_the_instance_and_old_files_still_read() {
        assert_eq!(
            parse_record("127.0.0.1:6161\ninstance=abc\n"),
            Some(DiscoveryRecord {
                addr: "127.0.0.1:6161".into(),
                instance: Some("abc".into())
            })
        );
        assert_eq!(
            parse_record("127.0.0.1:6161\n"),
            Some(DiscoveryRecord {
                addr: "127.0.0.1:6161".into(),
                instance: None
            })
        );
        assert_eq!(parse_record("  \n"), None);
    }

    /// THE bug: a stale `engine.addr` plus another local program on that port.
    /// The verb (project paths, content) must not reach that program.
    #[test]
    fn a_verb_is_not_sent_to_a_program_that_is_not_the_engine() {
        let tmp = isolate("stranger");
        let stranger = FakePeer::start("{\"hello\":\"i am something else\"}");
        write_discovery(&stranger.addr);
        let error = post_verb(
            "project.open",
            &serde_json::json!({"path": "/secret/project"}),
        )
        .expect_err("a stranger must not receive the verb");
        assert_eq!(error.message, connection::REFUSAL);
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Open Cut and retry.")
        );
        assert!(
            !stranger.saw_verb(),
            "only the identity request may reach it: {:?}",
            stranger.received()
        );
        release(&tmp);
    }

    /// An engine of this product and version, but not the instance engine.addr
    /// names (an older engine reused the port): also refused.
    #[test]
    fn a_different_engine_instance_on_the_recorded_port_is_refused() {
        let tmp = isolate("instance");
        let other = FakePeer::start(&engine_json("older-instance"));
        write_discovery_record(&other.addr, "the-recorded-instance");
        let error = post_verb("project.state", &serde_json::json!({}))
            .expect_err("a different instance must not receive the verb");
        assert!(error.cause.contains("engine instance differs"));
        assert!(!other.saw_verb());
        release(&tmp);
    }

    /// A different version of the product is refused too (the shell's rule).
    #[test]
    fn a_different_product_version_is_refused() {
        let tmp = isolate("version");
        let old = FakePeer::start(
            "{\"product\":\"ShellX Cut\",\"version\":\"0.0.1\",\"instance\":\"x\"}",
        );
        write_discovery_record(&old.addr, "x");
        let error = post_verb("project.state", &serde_json::json!({})).unwrap_err();
        assert!(error.cause.contains("v0.0.1"), "{error:?}");
        assert!(!old.saw_verb());
        release(&tmp);
    }

    /// Only the genuine engine with its matching discovery pair receives the verb.
    #[test]
    fn the_recorded_engine_receives_the_verb() {
        let tmp = isolate("genuine");
        let engine = FakePeer::genuine();
        assert_eq!(locate(), Some(engine.addr.clone()));
        let reply = post_verb("project.state", &serde_json::json!({})).expect("verb delivered");
        assert_eq!(reply["ok"], true);
        assert!(engine.received().contains("POST /api/verb/project.state"));
        // A file written before the instance line existed: address alone.
        std::fs::write(&tmp, format!("{}\n", engine.addr)).unwrap();
        assert_eq!(locate(), None);
        release(&tmp);
    }

    /// Identity answer without an instance while engine.addr names one: refused.
    #[test]
    fn a_peer_that_reports_no_instance_is_refused_when_the_file_names_one() {
        let tmp = isolate("noinstance");
        let peer = FakePeer::start(&format!(
            "{{\"product\":\"ShellX Cut\",\"version\":\"{}\"}}",
            env!("CARGO_PKG_VERSION")
        ));
        write_discovery_record(&peer.addr, "the-recorded-instance");
        let error = post_verb(
            "project.open",
            &serde_json::json!({"path": "/secret/project"}),
        )
        .expect_err("a peer without the instance must not receive the verb");
        assert_eq!(error.message, connection::REFUSAL);
        assert!(!peer.saw_verb(), "{:?}", peer.received());
        release(&tmp);
    }

    /// Identity answer with a wrong instance: the verb body is never written.
    #[test]
    fn a_peer_with_the_wrong_instance_never_receives_the_verb_body() {
        let tmp = isolate("wronginstance");
        let peer = FakePeer::start(&engine_json("not-the-recorded-one"));
        write_discovery_record(&peer.addr, "the-recorded-instance");
        let result = post_verb(
            "project.open",
            &serde_json::json!({"path": "/secret/project"}),
        );
        assert!(result.is_err());
        assert!(!peer.saw_verb(), "{:?}", peer.received());
        release(&tmp);
    }

    /// A listener that does not speak HTTP at all: the verb body is never written.
    #[test]
    fn a_listener_that_is_not_http_never_receives_the_verb_body() {
        let tmp = isolate("nothttp");
        let peer = FakePeer::start_with(None);
        write_discovery_record(&peer.addr, "x");
        let result = post_verb(
            "project.open",
            &serde_json::json!({"path": "/secret/project"}),
        );
        let error = result.expect_err("a non-HTTP listener must not receive the verb");
        assert_eq!(error.message, connection::REFUSAL);
        assert!(!peer.saw_verb(), "{:?}", peer.received());
        release(&tmp);
    }

    /// No listener at the recorded address: an error, and no verb goes anywhere.
    #[test]
    fn with_no_listener_the_verb_is_reported_as_not_sent() {
        let tmp = isolate("nolistener");
        write_discovery_record("127.0.0.1:1", "x");
        let error = post_verb(
            "project.open",
            &serde_json::json!({"path": "/secret/project"}),
        )
        .expect_err("nothing listens");
        assert_eq!(error.message, connection::REFUSAL);
        release(&tmp);
    }

    /// GUARD: a unit test must never resolve the person's real `engine.addr`, and
    /// never reach the default port, where an installed engine may be running.
    /// (Seven tests once sent verbs, including a project change, to a live
    /// engine because the default port was a fallback candidate.)
    #[test]
    fn a_unit_test_never_resolves_the_real_engine_addr_or_the_default_port() {
        let real = discovery_path_for(
            std::env::var_os("SHELLX_CUT_HOME").as_deref(),
            cut_media::toolpath::appdata_tools_dir()
                .and_then(|p| p.parent().map(|x| x.to_path_buf())),
            &std::env::temp_dir(),
        );
        let used = discovery_path();
        assert_ne!(
            used, real,
            "a test process resolved the real per-user state folder"
        );
        assert_eq!(locate(), None);
        assert_eq!(
            proxy_env(),
            None,
            "a test must not read the real CUTD_PROXY_ADDR"
        );
    }

    /// GUARD: every per-user location the engine reads or writes resolves inside
    /// the test process's own temp folder (set before `main` by
    /// `cut_core::isolate_test_process!`): the state home (engine.addr, recent
    /// projects, library), the downloaded tools folder (FFmpeg, Python sidecar),
    /// the user's home and the provider CLI search.
    #[test]
    fn every_per_user_location_resolves_inside_the_test_process_folder() {
        use cut_core::test_isolation::is_isolated_path;
        let inside = |what: &str, path: Option<std::path::PathBuf>| {
            let path = path.unwrap_or_else(|| panic!("{what} is unresolved"));
            assert!(
                is_isolated_path(&path),
                "{what} resolves outside the test folder: {path:?}"
            );
        };
        inside("state home", crate::userdata::shellx_cut_home());
        inside(
            "recent projects list",
            crate::userdata::projects_index_path(),
        );
        inside("tools folder", cut_media::toolpath::appdata_tools_dir());
        inside(
            "HOME",
            std::env::var_os("HOME").map(std::path::PathBuf::from),
        );
        inside(
            "USERPROFILE",
            std::env::var_os("USERPROFILE").map(std::path::PathBuf::from),
        );
        inside(
            "SHELLX_CUT_HOME",
            std::env::var_os("SHELLX_CUT_HOME").map(std::path::PathBuf::from),
        );
        assert_eq!(
            std::env::var("SHELLX_CUT_AGENT_SEARCH").as_deref(),
            Ok("path")
        );
    }

    /// An address the caller NAMED that is not this engine is an error that names
    /// both facts; the verb goes to neither program.
    #[test]
    fn a_named_address_that_is_not_the_engine_is_an_error_naming_the_running_engine() {
        let tmp = isolate("named");
        let stranger = FakePeer::start("{\"hello\":\"other\"}");
        let engine = FakePeer::genuine();
        TEST_PROXY_ENV.with(|c| *c.borrow_mut() = Some(stranger.addr.clone()));
        let error = post_verb(
            "project.open",
            &serde_json::json!({"path": "/secret/project"}),
        )
        .expect_err("a named address that fails the identity check is an error");
        assert_eq!(error.message, connection::REFUSAL);
        let action = error.suggested_action.clone().unwrap_or_default();
        assert!(
            action.contains(&engine.addr) && action.contains("unset CUTD_PROXY_ADDR"),
            "{error:?}"
        );
        assert!(!stranger.saw_verb() && !engine.saw_verb());
        release(&tmp);
    }

    /// A named address with nothing listening is an error too: the verb does not
    /// quietly go to the engine that does run.
    #[test]
    fn a_named_address_with_no_listener_does_not_fall_back_to_another_engine() {
        let tmp = isolate("namedgone");
        let engine = FakePeer::genuine();
        TEST_PROXY_ENV.with(|c| *c.borrow_mut() = Some("127.0.0.1:1".to_string()));
        let error = post_verb(
            "project.open",
            &serde_json::json!({"path": "/secret/project"}),
        )
        .expect_err("a dead named address is an error");
        assert_eq!(error.message, connection::REFUSAL);
        assert!(error
            .suggested_action
            .unwrap_or_default()
            .contains(&engine.addr));
        assert!(!engine.saw_verb());
        release(&tmp);
    }

    /// Without an explicit address use Cut's current proved engine.
    #[test]
    fn with_no_address_named_the_recorded_engine_is_used() {
        let tmp = isolate("default");
        let engine = FakePeer::genuine();
        post_verb("project.state", &serde_json::json!({})).expect("delivered");
        assert!(engine.received().contains("POST /api/verb/project.state"));
        release(&tmp);
    }

    /// With an explicit SHELLX_CUT_HOME the default port is not a fallback: an
    /// isolated client must not send verbs to the person's own engine. The engine
    /// its own engine.addr names is still found.
    #[test]
    fn an_isolated_state_home_does_not_fall_back_to_the_default_port() {
        let tmp = isolate("isolated");
        let installed = FakePeer::start(&engine_json("installed"));
        assert!(!tmp.exists());
        let error = post_verb(
            "project.open",
            &serde_json::json!({"path": "/secret/project"}),
        )
        .expect_err("no engine in the isolated home");
        assert_eq!(error.message, connection::REFUSAL);
        assert!(!installed.saw_verb());
        assert_eq!(locate(), None);
        let own = FakePeer::genuine();
        assert_eq!(locate(), Some(own.addr.clone()));
        release(&tmp);
    }

    /// A stale record yields the default Chat address hint only. The client
    /// never posts to that address without a current proof.
    #[test]
    fn discovery_roundtrip_and_liveness_fallback() {
        // Isolate the discovery file to THIS thread so a parallel test can't race us
        // (was flaky in the full suite, passed in isolation). Unique per thread id.
        let tmp = isolate("roundtrip");

        let engine = FakePeer::genuine();
        let addr = engine.addr.clone();
        assert_eq!(read_record().unwrap().addr, addr);
        assert_eq!(
            server_addr(),
            addr,
            "a live discovery addr is used by the proxy"
        );

        drop(engine); // stop the engine stand-in

        // Stale: an address NOTHING listens on must fall back to the default. Don't reuse
        // the just-freed ephemeral port — a parallel `:0` test can be assigned it, and then
        // the liveness probe would see it as "live" (THE flake). A fixed LOW port (127.0.0.1:1)
        // is outside the ephemeral range and effectively never listening, so the probe is
        // deterministically refused.
        write_discovery("127.0.0.1:1");
        assert_eq!(locate(), None);
        assert_eq!(
            server_addr(),
            SERVER_ADDR,
            "stale discovery falls back to the default port"
        );

        // Isolated file → just remove it and clear the override (no real file touched).
        release(&tmp);
    }

    #[cfg(windows)]
    #[test]
    fn windows_write_adoption_record_sets_protected_owner_only_dacl() {
        let dir = tempfile::tempdir().unwrap();
        let discovery = dir.path().join("engine.addr");
        TEST_DISCOVERY_PATH.with(|c| *c.borrow_mut() = Some(discovery));
        let grant = std::process::Command::new("icacls")
            .arg(dir.path())
            .args(["/grant", "*S-1-1-0:(OI)(CI)(R)"])
            .output()
            .unwrap();
        assert!(
            grant.status.success(),
            "icacls failed: {}",
            String::from_utf8_lossy(&grant.stderr)
        );
        write_discovery_record("127.0.0.1:6161", "win-acl-inst");
        let adoption_path = dir.path().join(ADOPTION_FILE);
        assert!(adoption_path.is_file());
        assert!(
            adoption_acl::read_private_file(&adoption_path, 8192).is_some(),
            "cutd engine.adoption must use an explicit protected DACL that ignores inherited Everyone read"
        );
        TEST_DISCOVERY_PATH.with(|c| *c.borrow_mut() = None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_write_adoption_record_strips_inheritable_acl() {
        use std::os::fd::AsRawFd;
        let dir = tempfile::tempdir().unwrap();
        let discovery = dir.path().join("engine.addr");
        TEST_DISCOVERY_PATH.with(|c| *c.borrow_mut() = Some(discovery));
        let grant = std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone allow read,file_inherit,directory_inherit"])
            .arg(dir.path())
            .output()
            .unwrap();
        assert!(
            grant.status.success(),
            "chmod +a failed: {}",
            String::from_utf8_lossy(&grant.stderr)
        );
        let direct = dir.path().join("direct.adoption");
        adoption_acl::write_private_file(&direct, b"{}").unwrap();
        let direct_file = std::fs::File::open(&direct).unwrap();
        assert!(
            adoption_acl::macos::fd_has_no_granting_acl(direct_file.as_raw_fd(), unsafe {
                libc::geteuid()
            },),
            "write_private_file must strip inheritable ACLs even inside an ACL-inheriting parent"
        );
        write_discovery_record("127.0.0.1:6161", "mac-acl-inst");
        let adoption_path = dir.path().join(ADOPTION_FILE);
        assert!(adoption_path.is_file());
        assert!(
            adoption_acl::read_private_file(&adoption_path, 8192).is_some(),
            "cutd must strip inheritable extended ACLs from state home and engine.adoption"
        );
        TEST_DISCOVERY_PATH.with(|c| *c.borrow_mut() = None);
    }
}
