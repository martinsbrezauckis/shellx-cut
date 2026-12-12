//! The OS holds the capability's exact origin for the entire shell lifetime.
//! A fresh challenge on each new upstream connection precedes ALL browser
//! traffic, including reloads, scripts, media, HTTP keep-alive and WebSockets.
//! Never reconnect on behalf of an existing stream.
use crate::engine_adoption::{self, AdoptionRecord, AdoptionVerdict};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const UNAVAILABLE: &str = "Cut could not verify its editor connection. Close Cut and try again.";
pub(super) const NOTICE: &str = "Another program is using Cut’s usual port. For connected agents, use the address shown in Cut’s Agent control settings.";

struct Origin {
    // The grant retains the same registered listener as the accept task.
    socket: Arc<tokio::net::TcpListener>,
    target: Arc<Mutex<Arc<AdoptionRecord>>>,
}
static ORIGIN: OnceLock<Origin> = OnceLock::new();

pub(super) fn pinned_address() -> Option<String> {
    Some(ORIGIN.get()?.socket.local_addr().ok()?.to_string())
}

pub(super) fn reserve(addr: &str) -> Result<Arc<tokio::net::TcpListener>, String> {
    if let Some(origin) = ORIGIN.get() {
        return Ok(origin.socket.clone());
    }
    let socket = bind(addr)
        .or_else(|error| {
            if matches!(
                error.kind(),
                std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
            ) {
                bind("127.0.0.1:0")
            } else {
                Err(error)
            }
        })
        .map_err(|_| UNAVAILABLE.to_owned())?;
    socket
        .set_nonblocking(true)
        .map_err(|_| UNAVAILABLE.to_owned())?;
    // Register the original socket on the runtime before any permission is
    // granted. In particular, never accept via a duplicate Winsock handle.
    tauri::async_runtime::block_on(async {
        tokio::net::TcpListener::from_std(socket)
            .map(Arc::new)
            .map_err(|_| UNAVAILABLE.to_owned())
    })
}

pub(super) fn install(
    socket: Arc<tokio::net::TcpListener>,
    record: AdoptionRecord,
) -> Result<String, String> {
    let addr = socket.local_addr().map_err(|_| UNAVAILABLE)?.to_string();
    let url = format!("http://{addr}/");
    if let Some(origin) = ORIGIN.get() {
        // Only a new child, identified on the launch pipe, may replace a
        // stopped child on restart. Never re-read a record during forwarding.
        if pinned_address().as_ref() != Some(&addr) || record.addr != addr {
            return Err(UNAVAILABLE.into());
        }
        *origin.target.lock().map_err(|_| UNAVAILABLE)? = Arc::new(record);
        return Ok(url);
    }
    let target = Arc::new(Mutex::new(Arc::new(record)));
    let listener = socket.clone();
    ORIGIN
        .set(Origin {
            socket,
            target: target.clone(),
        })
        .map_err(|_| UNAVAILABLE)?;
    tauri::async_runtime::spawn(async move {
        let slots = Arc::new(tokio::sync::Semaphore::new(256));
        loop {
            let Ok((mut client, _)) = listener.accept().await else {
                #[cfg(test)]
                eprintln!("editor connection accept failed");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            #[cfg(test)]
            eprintln!("editor connection accepted");
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let Ok(engine) = target.lock().map(|record| record.clone()) else {
                return;
            };
            tokio::spawn(async move {
                let _slot = slot;
                let Ok(Some(mut connection)) =
                    tokio::time::timeout(Duration::from_secs(3), authenticate(&engine)).await
                else {
                    return;
                };
                #[cfg(test)]
                eprintln!("editor connection proved");
                let _ = tokio::io::copy_bidirectional(&mut client, &mut connection).await;
            });
        }
    });
    Ok(url)
}

pub(super) fn owns(url: &str) -> bool {
    pinned_address().is_some_and(|addr| url == format!("http://{addr}/"))
}

// Axum's JSON identity response has an explicit length. Consume just that
// bounded response. No unauthenticated bytes go in either direction.
async fn authenticate(record: &AdoptionRecord) -> Option<TcpStream> {
    let mut stream = TcpStream::connect(record.upstream.parse::<std::net::SocketAddr>().ok()?)
        .await
        .ok()?;
    if stream.peer_addr().ok()?.to_string() != record.upstream {
        return None;
    }
    stream.set_nodelay(true).ok()?;
    let nonce = engine_adoption::new_challenge().ok()?;
    let request = format!(
        "GET /api/agent?challenge={nonce}&transport=1 HTTP/1.1\r\nHost: {}\r\n\r\n",
        record.upstream
    );
    stream.write_all(request.as_bytes()).await.ok()?;
    let mut bytes = Vec::new();
    let mut buf = [0; 4096];
    loop {
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 || bytes.len() + n > 32768 {
            return None;
        }
        bytes.extend_from_slice(&buf[..n]);
        let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") else {
            continue;
        };
        let headers = std::str::from_utf8(&bytes[..end]).ok()?;
        let mut length = None;
        for (key, value) in headers.lines().filter_map(|line| line.split_once(':')) {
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
        let total = (end + 4).checked_add(length?)?;
        if total > 32768 || bytes.len() > total {
            return None;
        }
        let received = bytes.len();
        bytes.resize(total, 0);
        stream.read_exact(&mut bytes[received..]).await.ok()?;
        let raw = std::str::from_utf8(&bytes).ok()?;
        return matches!(
            engine_adoption::verify_agent_response(&nonce, raw, record, env!("CARGO_PKG_VERSION")),
            AdoptionVerdict::Verified { .. }
        )
        .then_some(stream);
    }
}

#[cfg(not(windows))]
fn bind(addr: &str) -> std::io::Result<TcpListener> {
    TcpListener::bind(addr)
}

#[cfg(windows)]
fn bind(addr: &str) -> std::io::Result<TcpListener> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{setsockopt, SOL_SOCKET, SO_EXCLUSIVEADDRUSE};
    let address = addr
        .parse::<std::net::SocketAddr>()
        .map_err(std::io::Error::other)?;
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None)?;
    let enabled = 1i32.to_ne_bytes();
    // SAFETY: socket and the four-byte BOOL both outlive this synchronous call.
    if unsafe {
        setsockopt(
            socket.as_raw_socket() as _,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            enabled.as_ptr(),
            enabled.len() as i32,
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error());
    }
    socket.bind(&address.into())?;
    socket.listen(128)?;
    Ok(socket.into())
}
