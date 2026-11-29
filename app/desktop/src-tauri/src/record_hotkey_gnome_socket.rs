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
        let _ = UnixStream::connect(&self.socket_path);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        remove_owned_socket(&self.socket_path, self.socket_identity);
    }
}

pub(crate) fn forward_fixed_event() -> Result<(), String> {
    let path = forwarding_socket_path(runtime_root()?)?;
    let mut stream = UnixStream::connect(&path)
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
                let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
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
        match UnixStream::connect(path) {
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
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    static TEST_ROOT_SEQUENCE: AtomicUsize = AtomicUsize::new(0);

    fn private_root() -> PathBuf {
        // Unix-domain socket names have a small, platform-defined bound. Keep
        // the test-only parent concise while retaining exclusive creation.
        for _ in 0..1024 {
            let sequence = TEST_ROOT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("cut-f9-{}-{sequence}", std::process::id()));
            match fs::create_dir(&root) {
                Ok(()) => {
                    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
                    return root;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("could not create short private test root: {error}"),
            }
        }
        panic!("could not create an exclusive short private test root");
    }

    fn remove_root(root: &Path) {
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn recovers_a_private_stale_socket_but_never_a_live_one() {
        let root = private_root();
        let directory = private_directory(&root).unwrap();
        let socket_path = directory.join(SOCKET_NAME);
        assert!(
            socket_path.as_os_str().len() < 108,
            "test socket path must remain within the usual Unix-domain limit"
        );
        let stale = UnixListener::bind(&socket_path).unwrap();
        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)).unwrap();
        drop(stale);

        let (listener, current_path, identity, lock) = bind_owned_socket_in(&root).unwrap();
        assert_eq!(current_path, socket_path);
        assert!(listener.local_addr().is_ok());
        let error = match bind_owned_socket_in(&root) {
            Err(error) => error,
            Ok(_) => panic!("a live Global F9 listener must keep exclusive ownership"),
        };
        assert!(error.contains("another ShellX Cut instance owns Global F9"));
        drop(listener);
        remove_owned_socket(&socket_path, identity);
        drop(lock);
        remove_root(&root);
    }

    #[test]
    fn recovers_socket_when_inherited_listener_has_no_acceptor() {
        let root = private_root();
        let directory = private_directory(&root).unwrap();
        let path = directory.join(SOCKET_NAME);
        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let inherited = listener.try_clone().unwrap();
        drop(listener);
        assert!(UnixStream::connect(&path).is_ok());
        let (replacement, path, identity, lock) =
            bind_owned_socket_in(&root).expect("a listener held only by a child must be recovered");
        drop(replacement);
        remove_owned_socket(&path, identity);
        drop(lock);
        drop(inherited);
        remove_root(&root);
    }

    #[test]
    fn slow_answering_listener_is_not_recovered() {
        let root = private_root();
        let directory = private_directory(&root).unwrap();
        let path = directory.join(SOCKET_NAME);
        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let answered = Arc::new(AtomicBool::new(false));
        let worker_answered = answered.clone();
        let worker = thread::spawn(move || {
            thread::sleep(Duration::from_millis(220));
            listener.set_nonblocking(true).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_millis(500);
            let mut accepted = 0;
            while accepted < 2 && std::time::Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut byte = [0];
                        assert_eq!(stream.read(&mut byte).unwrap(), 0);
                        worker_answered.store(true, Ordering::Release);
                        accepted += 1;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("accept failed: {error}"),
                }
            }
        });
        let result = recover_stale_socket(&path);
        let answered_before_return = answered.load(Ordering::Acquire);
        worker.join().unwrap();
        assert!(result.unwrap_err().contains("another ShellX Cut instance"));
        assert!(
            answered_before_return,
            "ownership must be verified by an answer"
        );
        assert!(path.exists());
        remove_root(&root);
    }

    #[test]
    fn stale_socket_recovery_during_child_spawns() {
        let stop = Arc::new(AtomicBool::new(false));
        let child_stop = stop.clone();
        let spawner = thread::spawn(move || {
            while !child_stop.load(Ordering::Acquire) {
                let mut command = std::process::Command::new("/bin/true");
                assert!(crate::spawn_gate::status(&mut command).unwrap().success());
            }
        });
        let mut failures = Vec::new();
        for iteration in 0..200 {
            let root = private_root();
            let directory = private_directory(&root).unwrap();
            let path = directory.join(SOCKET_NAME);
            let stale = UnixListener::bind(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            drop(stale);
            match bind_owned_socket_in(&root) {
                Ok((listener, path, identity, lock)) => {
                    drop(listener);
                    remove_owned_socket(&path, identity);
                    drop(lock);
                }
                Err(error) => failures.push(format!("{iteration}: {error}")),
            }
            remove_root(&root);
        }
        stop.store(true, Ordering::Release);
        spawner.join().unwrap();
        assert!(
            failures.is_empty(),
            "{} of 200 failed: {failures:?}",
            failures.len()
        );
    }

    #[test]
    fn missing_runtime_directory_is_reported_without_its_private_path() {
        let root = private_root();
        let missing = root.join("private-name-that-must-not-appear");
        let error = match bind_owned_socket_in(&missing) {
            Err(error) => error,
            Ok(_) => panic!("a missing runtime directory must not create a listener"),
        };
        assert!(error.contains("could not inspect XDG_RUNTIME_DIR"));
        assert!(!error.contains("private-name-that-must-not-appear"));
        assert!(error.len() < 256);
        remove_root(&root);
    }

    #[test]
    fn missing_runtime_setting_is_reported_in_an_isolated_process() {
        const CHILD: &str = "CUT_F9_MISSING_RUNTIME_TEST";
        if std::env::var_os(CHILD).is_some() {
            let error = runtime_root().unwrap_err();
            assert_eq!(error, "XDG_RUNTIME_DIR is required for GNOME global F9.");
            return;
        }
        // Test children start through the shell's spawn gate like every other process start (the source guard reads this file).
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "record_hotkey::gnome::socket::tests::missing_runtime_setting_is_reported_in_an_isolated_process",
            ])
            .env(CHILD, "1")
            .env_remove("XDG_RUNTIME_DIR");
        let output = crate::spawn_gate::output(&mut command).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }

    #[test]
    fn accept_error_log_is_short_and_contains_no_private_path() {
        const CHILD: &str = "CUT_F9_LOG_TEST";
        if std::env::var_os(CHILD).is_some() {
            serve_with_accept(
                || Err(std::io::Error::from_raw_os_error(libc::EACCES)),
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(true)),
                || {},
                |_| {},
            );
            return;
        }
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "record_hotkey::gnome::socket::tests::accept_error_log_is_short_and_contains_no_private_path",
                "--nocapture",
            ])
            .env(CHILD, "1");
        let output = crate::spawn_gate::output(&mut command).unwrap();
        assert!(output.status.success());
        let log = String::from_utf8(output.stderr).unwrap();
        assert!(log.contains("Permission denied"));
        assert!(log.len() < 256);
        assert!(!log.contains('/'));
    }

    #[test]
    fn killed_owner_leaves_a_socket_that_the_next_owner_recovers() {
        const CHILD_ROOT: &str = "CUT_F9_CRASH_TEST_ROOT";
        if let Some(root) = std::env::var_os(CHILD_ROOT) {
            let root = PathBuf::from(root);
            let _owned = bind_owned_socket_in(&root).unwrap();
            fs::write(root.join("ready"), b"ready").unwrap();
            thread::sleep(Duration::from_secs(30));
            return;
        }
        let root = private_root();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "record_hotkey::gnome::socket::tests::killed_owner_leaves_a_socket_that_the_next_owner_recovers",
            ])
            .env(CHILD_ROOT, &root);
        let mut child = crate::spawn_gate::spawn(&mut command).unwrap();
        for _ in 0..200 {
            if root.join("ready").exists() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let ready = root.join("ready").exists();
        if ready {
            assert!(bind_owned_socket_in(&root).is_err());
        }
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(ready, "owner process did not become ready");
        let (listener, path, identity, lock) = bind_owned_socket_in(&root).unwrap();
        drop(listener);
        remove_owned_socket(&path, identity);
        drop(lock);
        remove_root(&root);
    }

    #[test]
    fn spawn_failure_removes_the_bound_socket_and_releases_the_lock() {
        let root = private_root();
        let socket_path = root.join(SOCKET_DIRECTORY).join(SOCKET_NAME);
        let error = match Service::start_in(
            root.clone(),
            || {},
            |_| {},
            |_listener, _stop, _alive, _callback, _on_failure| {
                Err(std::io::Error::other("synthetic thread failure"))
            },
        ) {
            Err(error) => error,
            Ok(_) => panic!("the synthetic worker start must fail"),
        };
        assert!(error.contains("synthetic thread failure"));
        assert!(!socket_path.exists());
        let (listener, path, identity, lock) = bind_owned_socket_in(&root).unwrap();
        drop(listener);
        remove_owned_socket(&path, identity);
        drop(lock);
        remove_root(&root);
    }

    #[test]
    fn forwarder_requires_the_exact_private_endpoint_and_reaches_the_listener() {
        let root = private_root();
        let calls = Arc::new(AtomicUsize::new(0));
        let callback_calls = calls.clone();
        let service = Service::start_in(
            root.clone(),
            move || {
                callback_calls.fetch_add(1, Ordering::SeqCst);
            },
            |_| {},
            |listener, stop, alive, callback, on_failure| {
                thread::Builder::new()
                    .spawn(move || serve(listener, stop, alive, callback, on_failure))
            },
        )
        .unwrap();
        let path = forwarding_socket_path(root.clone()).unwrap();
        assert_eq!(path, root.join(SOCKET_DIRECTORY).join(SOCKET_NAME));
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(forwarding_socket_path(root.clone()).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let mut stream = UnixStream::connect(&path).unwrap();
        stream.write_all(&[FORWARDER_BYTE]).unwrap();
        drop(stream);
        for _ in 0..20 {
            if calls.load(Ordering::SeqCst) == 1 {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(service.is_alive());
        drop(service);
        remove_root(&root);
    }

    #[test]
    fn unexpected_accept_failure_retires_and_releases_the_owned_listener_for_retry() {
        let root = private_root();
        let reason = Arc::new(std::sync::Mutex::new(None));
        let reported = reason.clone();
        let service = Service::start_in(
            root.clone(),
            || panic!("no shortcut callback should run after failed accept"),
            move |error| *reported.lock().unwrap() = Some(error),
            |_listener, stop, alive, callback, on_failure| {
                thread::Builder::new().spawn(move || {
                    serve_with_accept(
                        || Err(std::io::Error::from_raw_os_error(libc::EMFILE)),
                        stop,
                        alive,
                        callback,
                        on_failure,
                    )
                })
            },
        )
        .unwrap();
        for _ in 0..20 {
            if service.worker.as_ref().unwrap().is_finished() && reason.lock().unwrap().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(!service.is_alive());
        assert!(service.worker.as_ref().unwrap().is_finished());
        assert!(reason
            .lock()
            .unwrap()
            .as_deref()
            .unwrap()
            .contains("Too many open files"));
        drop(service);
        let retry = Service::start_in(
            root.clone(),
            || {},
            |_| {},
            |listener, stop, alive, callback, on_failure| {
                thread::Builder::new()
                    .spawn(move || serve(listener, stop, alive, callback, on_failure))
            },
        )
        .unwrap();
        assert!(retry.is_alive());
        drop(retry);
        remove_root(&root);
    }

    #[test]
    fn retry_releases_ownership_even_if_a_child_inherits_the_lock_descriptor() {
        let root = private_root();
        let service = Service::start_in(
            root.clone(),
            || {},
            |_| {},
            |listener, stop, alive, callback, on_failure| {
                thread::Builder::new()
                    .spawn(move || serve(listener, stop, alive, callback, on_failure))
            },
        )
        .unwrap();
        // A fork temporarily holds the same open file description until exec.
        let inherited = service._lock._file.try_clone().unwrap();
        assert!(bind_owned_socket_in(&root).is_err());
        drop(service);
        let (listener, path, identity, lock) = bind_owned_socket_in(&root).unwrap();
        drop(listener);
        remove_owned_socket(&path, identity);
        drop(lock);
        drop(inherited);
        remove_root(&root);
    }

    #[test]
    fn a_stopped_owned_listener_cannot_leave_the_published_capability_enabled() {
        use super::super::super::{capability, Capability, RecordHotkeyState, Runtime};

        let root = private_root();
        let service = Service::start_in(
            root.clone(),
            || {},
            |_| {},
            |_listener, _stop, _alive, _callback, _on_failure| thread::Builder::new().spawn(|| {}),
        )
        .unwrap();
        for _ in 0..20 {
            if service.worker.as_ref().unwrap().is_finished() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(service.worker.as_ref().unwrap().is_finished());

        let state = RecordHotkeyState {
            capability: std::sync::Mutex::new(Capability::gnome("configured", true, None)),
            runtime: std::sync::Mutex::new(Runtime {
                service: Some(service),
            }),
        };
        for published in ["configured", "observed"] {
            *state.capability.lock().unwrap() = Capability::gnome(published, true, None);
            let actual = capability(&state);
            assert_eq!(
                actual.state, "disabled",
                "stale {published} after worker exit"
            );
            assert!(!actual.enabled);
            assert_eq!(actual.scope, "focused_only");
        }
        drop(state);
        remove_root(&root);
    }
}
