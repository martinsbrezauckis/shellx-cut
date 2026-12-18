//! Private Unix callback socket for the GNOME F9 forwarder.

use std::fs;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

const SOCKET_DIRECTORY: &str = "shellx-cut-record-hotkey-v1";
const SOCKET_NAME: &str = "record-toggle.sock";
const LOCK_NAME: &str = "record-toggle.lock";
const FORWARDER_BYTE: u8 = 0xf9;

#[derive(Clone, Copy)]
struct SocketIdentity {
    dev: u64,
    ino: u64,
}

/// An advisory lock survives a crash as a harmless private file, but the
/// kernel releases the exclusive ownership. That lets a later Cut process
/// prove it is the sole owner before it considers removing a stale socket.
struct SocketLock {
    _file: File,
}

impl Drop for SocketLock {
    fn drop(&mut self) {
        // A child between fork and exec may temporarily hold this same open
        // file description. Closing our descriptor alone would leave its lock
        // held until the child execs, making an immediate retry fail.
        unsafe { libc::flock(self._file.as_raw_fd(), libc::LOCK_UN) };
    }
}

pub(crate) struct Service {
    socket_path: PathBuf,
    socket_identity: SocketIdentity,
    _lock: SocketLock,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Service {
    pub(crate) fn start<F, E>(callback: F, on_failure: E) -> Result<Self, String>
    where
        F: Fn() + Send + 'static,
        E: Fn(String) + Send + 'static,
    {
        Self::start_in(
            runtime_root()?,
            callback,
            on_failure,
            |listener, stop, alive, callback, on_failure| {
                thread::Builder::new()
                    .name("shellx-cut-record-hotkey".to_string())
                    .spawn(move || serve(listener, stop, alive, callback, on_failure))
            },
        )
    }

    fn start_in<F, E, S>(
        root: PathBuf,
        callback: F,
        on_failure: E,
        spawn: S,
    ) -> Result<Self, String>
    where
        F: Fn() + Send + 'static,
        E: Fn(String) + Send + 'static,
        S: FnOnce(
            UnixListener,
            Arc<AtomicBool>,
            Arc<AtomicBool>,
            F,
            E,
        ) -> std::io::Result<JoinHandle<()>>,
    {
        let (listener, socket_path, socket_identity, lock) = bind_owned_socket_in(&root)?;
        let stop = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(true));
        let worker = match spawn(listener, stop.clone(), alive.clone(), callback, on_failure) {
            Ok(worker) => worker,
            Err(error) => {
                remove_owned_socket(&socket_path, socket_identity);
                return Err(format!("could not start the Global F9 callback: {error}"));
            }
        };
        Ok(Self {
            socket_path,
            socket_identity,
            _lock: lock,
            stop,
            alive,
            worker: Some(worker),
        })
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
            && self
                .worker
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // The listener polls nonblocking accept. A wakeup connection here
        // could wait forever behind a full queue after the worker stops.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        remove_owned_socket(&self.socket_path, self.socket_identity);
    }
}

// A read or write timeout set after connect cannot bound admission to a
// full Linux Unix socket queue. Refuse a busy queue immediately and restore
// blocking I/O only after admission so the existing I/O timeouts still apply.
fn connect_callback(path: &Path) -> std::io::Result<UnixStream> {
    let address = socket2::SockAddr::unix(path)?;
    let socket = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)?;
    socket.set_nonblocking(true)?;
    socket.connect(&address)?;
    socket.set_nonblocking(false)?;
    Ok(socket.into())
}

pub(crate) fn forward_fixed_event() -> Result<(), String> {
    forward_fixed_event_in(runtime_root()?)
}

fn forward_fixed_event_in(root: PathBuf) -> Result<(), String> {
    let path = forwarding_socket_path(root)?;
    let mut stream = connect_callback(&path)
        .map_err(|error| format!("Global F9 callback is unavailable: {error}"))?;
    stream
        .set_write_timeout(Some(Duration::from_millis(250)))
        .map_err(|error| format!("could not bound Global F9 callback: {error}"))?;
    stream
        .write_all(&[FORWARDER_BYTE])
        .map_err(|error| format!("could not forward Global F9: {error}"))
}

fn serve<F, E>(
    listener: UnixListener,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    callback: F,
    on_failure: E,
) where
    F: Fn(),
    E: Fn(String),
{
    serve_with_accept(|| listener.accept(), stop, alive, callback, on_failure);
}

fn serve_with_accept<F, E, A>(
    mut accept: A,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    callback: F,
    on_failure: E,
) where
    F: Fn(),
    E: Fn(String),
    A: FnMut() -> std::io::Result<(UnixStream, std::os::unix::net::SocketAddr)>,
{
    while !stop.load(Ordering::Acquire) {
        match accept() {
            Ok((mut stream, _)) => {
                if stream
                    .set_read_timeout(Some(Duration::from_millis(250)))
                    .is_err()
                {
                    continue;
                }
                let mut byte = [0_u8; 1];
                let valid = stream.read_exact(&mut byte).is_ok()
                    && byte[0] == FORWARDER_BYTE
                    && stream.read(&mut [0_u8; 1]).unwrap_or(1) == 0;
                if valid && !stop.load(Ordering::Acquire) {
                    callback();
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) if stop.load(Ordering::Acquire) => break,
            Err(error) => {
                eprintln!("[shellx-cut] Global F9 callback stopped: {error}");
                alive.store(false, Ordering::Release);
                on_failure(error.to_string());
                break;
            }
        }
    }
}

fn runtime_root() -> Result<PathBuf, String> {
    let configured = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| "XDG_RUNTIME_DIR is required for GNOME global F9.".to_string())?;
    let link = fs::symlink_metadata(&configured)
        .map_err(|error| format!("could not inspect XDG_RUNTIME_DIR: {error}"))?;
    if link.file_type().is_symlink() {
        return Err("XDG_RUNTIME_DIR must be a physical directory, not a symlink.".to_string());
    }
    let path = configured
        .canonicalize()
        .map_err(|error| format!("could not resolve physical XDG_RUNTIME_DIR: {error}"))?;
    validate_private_directory(&path, "XDG_RUNTIME_DIR")?;
    Ok(path)
}

fn validate_private_directory(path: &Path, label: &str) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("could not inspect {label}: {error}"))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err(format!(
            "{label} is not a private directory owned by this user."
        ));
    }
    Ok(())
}

fn private_directory(root: &Path) -> Result<PathBuf, String> {
    let directory = root.join(SOCKET_DIRECTORY);
    match fs::create_dir(&directory) {
        Ok(()) => {
            if let Err(error) = fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)) {
                let _ = fs::remove_dir(&directory);
                return Err(format!(
                    "could not protect Global F9 runtime directory: {error}"
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(format!(
                "could not create Global F9 runtime directory: {error}"
            ))
        }
    }
    validate_private_directory(&directory, "Global F9 runtime directory")?;
    Ok(directory)
}

fn validate_private_socket(path: &Path) -> Result<SocketIdentity, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("could not inspect Global F9 callback socket: {error}"))?;
    if !metadata.file_type().is_socket()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err("Global F9 callback socket is not private to this user.".to_string());
    }
    Ok(SocketIdentity {
        dev: metadata.dev(),
        ino: metadata.ino(),
    })
}

fn acquire_lock(directory: &Path) -> Result<SocketLock, String> {
    let lock_path = directory.join(LOCK_NAME);
    match fs::symlink_metadata(&lock_path) {
        Ok(metadata)
            if metadata.file_type().is_symlink()
                || !metadata.is_file()
                || metadata.uid() != unsafe { libc::geteuid() }
                || metadata.mode() & 0o077 != 0 =>
        {
            return Err("Global F9 ownership lock is not private to this user.".to_string())
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "could not inspect Global F9 ownership lock: {error}"
            ))
        }
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|error| format!("could not open Global F9 ownership lock: {error}"))?;
    fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600))
        .map_err(|error| format!("could not protect Global F9 ownership lock: {error}"))?;
    let metadata = fs::symlink_metadata(&lock_path)
        .map_err(|error| format!("could not inspect Global F9 ownership lock: {error}"))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err("Global F9 ownership lock is not private to this user.".to_string());
    }
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(format!(
            "another ShellX Cut instance owns Global F9: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(SocketLock { _file: file })
}

fn recover_stale_socket(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "could not inspect existing Global F9 callback socket: {error}"
            ))
        }
    };
    let identity = validate_private_socket(path)?;
    // A forked child can briefly retain a dropped listener until exec. A
    // successful connection alone therefore does not prove anyone accepts it.
    // The listener closes an empty, half-closed connection without recording.
    // Three independent 150 ms probes allow a busy listener time to answer;
    // a normal live owner is additionally protected by the lock held above.
    for _ in 0..3 {
        match connect_callback(path) {
            Ok(mut stream) => {
                stream
                    .set_read_timeout(Some(Duration::from_millis(150)))
                    .map_err(|error| {
                        format!("could not verify existing Global F9 callback ownership: {error}")
                    })?;
                if let Err(error) = stream.shutdown(Shutdown::Write) {
                    if error.kind() == std::io::ErrorKind::ConnectionReset {
                        continue;
                    }
                    return Err(format!(
                        "could not verify existing Global F9 callback ownership: {error}"
                    ));
                }
                match stream.read(&mut [0_u8; 1]) {
                    Ok(_) => return Err("another ShellX Cut instance owns Global F9.".to_string()),
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                                | std::io::ErrorKind::ConnectionReset
                        ) =>
                    {
                        continue
                    }
                    Err(error) => {
                        return Err(format!(
                            "could not verify existing Global F9 callback ownership: {error}"
                        ))
                    }
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                ) =>
            {
                break
            }
            Err(error) => {
                return Err(format!(
                    "could not verify existing Global F9 callback ownership: {error}"
                ))
            }
        }
    }
    remove_owned_socket(path, identity);
    if fs::symlink_metadata(path).is_ok() {
        Err("could not remove the stale private Global F9 socket.".to_string())
    } else {
        Ok(())
    }
}

fn bind_owned_socket_in(
    root: &Path,
) -> Result<(UnixListener, PathBuf, SocketIdentity, SocketLock), String> {
    validate_private_directory(root, "XDG_RUNTIME_DIR")?;
    let directory = private_directory(root)?;
    let lock = acquire_lock(&directory)?;
    let socket_path = directory.join(SOCKET_NAME);
    recover_stale_socket(&socket_path)?;
    let listener = UnixListener::bind(&socket_path)
        .map_err(|error| format!("could not bind Global F9 callback socket: {error}"))?;
    if let Err(error) = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)) {
        // This process just created the endpoint below its flock-protected,
        // private directory, so no untrusted endpoint can be removed here.
        let _ = fs::remove_file(&socket_path);
        return Err(format!(
            "could not protect Global F9 callback socket: {error}"
        ));
    }
    if let Err(error) = listener.set_nonblocking(true) {
        let _ = fs::remove_file(&socket_path);
        return Err(format!(
            "could not make Global F9 callback bounded: {error}"
        ));
    }
    let socket_identity = match validate_private_socket(&socket_path) {
        Ok(identity) => identity,
        Err(error) => {
            let _ = fs::remove_file(&socket_path);
            return Err(error);
        }
    };
    Ok((listener, socket_path, socket_identity, lock))
}

fn forwarding_socket_path(root: PathBuf) -> Result<PathBuf, String> {
    validate_private_directory(&root, "XDG_RUNTIME_DIR")?;
    let directory = root.join(SOCKET_DIRECTORY);
    validate_private_directory(&directory, "Global F9 runtime directory")?;
    let path = directory.join(SOCKET_NAME);
    validate_private_socket(&path)?;
    Ok(path)
}

fn remove_owned_socket(path: &Path, expected: SocketIdentity) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if metadata.file_type().is_socket()
        && metadata.uid() == unsafe { libc::geteuid() }
        && metadata.dev() == expected.dev
        && metadata.ino() == expected.ino
    {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
#[path = "record_hotkey_gnome_socket_tests.rs"]
mod tests;
