//! A client may write a command only on the stream that answered its fresh
//! challenge. Before proof, the only HTTP request is a bounded identity GET.
use super::{adoption_acl, discovery_path, proof_digest, ADOPTION_FILE, PRODUCT_NAME};
use cut_core::{error_codes, CutError};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub(super) const REFUSAL: &str =
    "Cut's engine is not open or could not prove it is Cut. Open Cut and retry.";
pub(super) const PROBE_LIMIT: Duration = Duration::from_secs(3);

pub(super) fn refused(reason: &str) -> CutError {
    CutError::new(error_codes::IO, REFUSAL, reason).with_suggested_action("Open Cut and retry.")
}

fn unproved() -> CutError {
    refused("The connection could not be verified. No command was sent.")
}

fn loopback(addr: &str) -> Result<SocketAddr, CutError> {
    addr.parse::<SocketAddr>()
        .ok()
        .filter(|s| s.ip().is_loopback() && s.port() != 0)
        .ok_or_else(unproved)
}

// A missing file permits a version diagnostic for a legacy engine only.
// A damaged, unreadable or inconsistent record never selects a destination.
fn private_route(addr: &str, instance: &str) -> Result<(SocketAddr, Option<[u8; 32]>), CutError> {
    let public = loopback(addr)?;
    let path = discovery_path()
        .ok_or_else(unproved)?
        .with_file_name(ADOPTION_FILE);
    let Some(text) = adoption_acl::read_private_file(&path, 8192) else {
        return match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((public, None)),
            _ => Err(unproved()),
        };
    };
    let record: serde_json::Value = serde_json::from_str(&text).map_err(|_| unproved())?;
    if record["addr"] != addr || record["instance"] != instance || instance.is_empty() {
        return Err(unproved());
    }
    let upstream = loopback(record["upstream"].as_str().ok_or_else(unproved)?)?;
    let mut key = [0; 32];
    hex::decode_to_slice(record["secret"].as_str().ok_or_else(unproved)?, &mut key)
        .map_err(|_| unproved())?;
    Ok((upstream, Some(key)))
}

// std socket timeouts apply to one system call. Recompute the remaining
// allowance on each read and each partial write, including read_to_end.
struct TimedStream {
    stream: TcpStream,
    deadline: Instant,
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(left.max(Duration::from_millis(1)))
}

impl Read for TimedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream
            .set_read_timeout(Some(remaining(self.deadline)?))?;
        let n = self.stream.read(buf)?;
        remaining(self.deadline)?;
        Ok(n)
    }
}

impl Write for TimedStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream
            .set_write_timeout(Some(remaining(self.deadline)?))?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

// Read one length-delimited reply without accepting trailing bytes as
// part of the later command response.
fn identity(stream: &mut TimedStream) -> Option<serde_json::Value> {
    const LIMIT: usize = 1 << 20;
    let mut buf = Vec::new();
    let mut chunk = [0; 4096];
    let start = loop {
        let offset = buf.len().saturating_sub(3);
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 || buf.len() + n > LIMIT {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf[offset..].windows(4).position(|w| w == b"\r\n\r\n") {
            break offset + end + 4;
        }
    };
    let mut lines = std::str::from_utf8(&buf[..start]).ok()?.lines();
    let status = lines.next()?;
    if !status.starts_with("HTTP/1.") || status.split_whitespace().nth(1)? != "200" {
        return None;
    }
    let mut length = None;
    for line in lines.filter(|line| !line.is_empty()) {
        let (key, value) = line.split_once(':')?;
        if key.eq_ignore_ascii_case("transfer-encoding") {
            return None;
        }
        if key.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return None;
            }
            length = Some(value.trim().parse::<usize>().ok()?);
        }
    }
    let total = start.checked_add(length?)?;
    let received = buf.len();
    if total > LIMIT || received > total {
        return None;
    }
    buf.resize(total, 0);
    stream.read_exact(&mut buf[received..]).ok()?;
    serde_json::from_slice(&buf[start..]).ok()
}

pub(super) struct Proved(TimedStream);

pub(super) fn prove(addr: &str, instance: &str, deadline: Instant) -> Result<Proved, CutError> {
    let (socket, key) = private_route(addr, instance)?;
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce).map_err(|_| unproved())?;
    let challenge = hex::encode(nonce);
    let timeout = remaining(deadline)
        .map_err(|_| unproved())?
        .min(Duration::from_secs(1));
    let stream = TcpStream::connect_timeout(&socket, timeout)
        .map_err(|_| refused("Nothing answered at the recorded engine address."))?;
    let peer = stream.peer_addr().map_err(|_| unproved())?;
    if peer != socket {
        return Err(unproved());
    }
    let mut stream = TimedStream { stream, deadline };
    // A recorded older engine can only produce an upgrade hint. Never
    // disclose a verb, actor, argument or grant in this exchange.
    let get = format!("GET /api/agent?challenge={challenge}&transport=1 HTTP/1.1\r\nHost: {peer}\r\nConnection: keep-alive\r\n\r\n");
    stream.write_all(get.as_bytes()).map_err(|_| unproved())?;
    let info = identity(&mut stream).ok_or_else(unproved)?;
    if info["product"] != PRODUCT_NAME {
        return Err(unproved());
    }
    let version = info["version"].as_str().ok_or_else(unproved)?;
    if version != env!("CARGO_PKG_VERSION") {
        // Do not echo arbitrary text from an unverified peer.
        if version.len() <= 32
            && version.split('.').count() == 3
            && version
                .split('.')
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(CutError::new(
                error_codes::IO,
                "Cut's engine is a different version. Close it, open the updated Cut and retry.",
                format!("The connection reported v{version}. No command was sent."),
            )
            .with_suggested_action("Close the old engine, open the updated Cut and retry."));
        }
        return Err(unproved());
    }
    if info["instance"] != instance {
        return Err(refused(
            "The engine instance differs from the one recorded by Cut.",
        ));
    }
    let mut actual = [0; 32];
    hex::decode_to_slice(
        info["adoption_proof"].as_str().ok_or_else(unproved)?,
        &mut actual,
    )
    .map_err(|_| unproved())?;
    let expected = proof_digest(
        &key.ok_or_else(unproved)?,
        instance,
        &peer.to_string(),
        &challenge,
    );
    let difference = expected
        .iter()
        .zip(actual)
        .fold(0u8, |diff, (a, b)| diff | (a ^ b));
    if difference != 0 || Instant::now() >= deadline {
        return Err(unproved());
    }
    Ok(Proved(stream))
}

impl Proved {
    pub(super) fn peer(&self) -> Result<SocketAddr, CutError> {
        self.0.stream.peer_addr().map_err(|_| unproved())
    }

    // Consume this connection exactly once. An I/O error after sending
    // may mean the operation ran, so never retry it on another listener.
    pub(super) fn post(self, request: &str) -> Result<Vec<u8>, CutError> {
        self.post_before(request, Instant::now() + Duration::from_secs(120))
    }

    pub(super) fn post_verb(self, name: &str, request: &str) -> Result<Vec<u8>, CutError> {
        #[cfg(target_os = "linux")]
        if name == "screen_record.resume" {
            return self.post_portal_resume(request);
        }
        let _ = name;
        self.post(request)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn post_portal_resume(self, request: &str) -> Result<Vec<u8>, CutError> {
        self.post_before(request, Instant::now() + Duration::from_secs(175))
    }

    fn post_before(mut self, request: &str, end: Instant) -> Result<Vec<u8>, CutError> {
        self.0.deadline = end.min(Instant::now() + Duration::from_secs(10));
        self.0.write_all(request.as_bytes()).map_err(|e| {
            CutError::new(error_codes::IO, "sending the command failed", e.to_string())
                .with_suggested_action("Check the current project state before retrying the command, because it may already have been received.")
        })?;
        self.0.deadline = end;
        let mut buf = Vec::new();
        self.0.read_to_end(&mut buf).map_err(|e| {
            CutError::new(error_codes::IO, "reading the command reply failed", e.to_string())
                .with_suggested_action("Check the current project state before retrying the command, because it may already have run.")
        })?;
        Ok(buf)
    }
}
