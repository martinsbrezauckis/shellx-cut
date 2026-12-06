//! Native IPC uses inherited anonymous pipes. Values never enter command-line
//! arguments, environment variables, diagnostics or management result envelopes.
//! The worker has no async runtime and is killed AND reaped on a deadline.
use crate::{
    native, Profile, SecretKind, SecretRecord, StoreError, StoreKey, StoreNamespace, StoreResult,
};
use serde::{Deserialize, Serialize};
use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub const WORKER_ARGUMENT: &str = "__cut-connection-store-v1";
const MAX_WIRE_BYTES: u64 = 4096;
const MAX_REQUEST_BYTES: u64 = 512;
#[cfg(not(target_os = "macos"))]
const DEADLINE: Duration = Duration::from_secs(5);
// First-use Keychain consent needs time for a person to read the system prompt.
#[cfg(target_os = "macos")]
const DEADLINE: Duration = Duration::from_secs(30);

pub trait ProtectedStore {
    fn read(&self, key: &StoreKey) -> StoreResult<SecretRecord>;
    fn write(&self, key: &StoreKey, value: &SecretRecord) -> StoreResult<()>;
    fn delete(&self, key: &StoreKey) -> StoreResult<()>;
}

/// How the host starts the worker process. The engine runs every start under
/// its process start lock (`cut_media::process_start::exclusive`); this crate
/// does not link the engine, so the host passes its start in.
pub type StartProcess = fn(&mut Command) -> std::io::Result<Child>;

pub struct NativeStore {
    executable: PathBuf,
    start: StartProcess,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    operation: Operation,
    key: StoreKey,
    value: Option<Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
enum Operation {
    Read,
    Write,
    Delete,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    error: Option<StoreError>,
    value: Option<Vec<u8>>,
}

// Ensure private wire buffers are scrubbed even when native operations fail.
impl Drop for Request {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        if let Some(value) = self.value.as_mut() {
            value.zeroize();
        }
    }
}
impl Drop for Response {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        if let Some(value) = self.value.as_mut() {
            value.zeroize();
        }
    }
}

struct ReapedChild {
    child: Child,
    writer: Option<JoinHandle<std::io::Result<()>>>,
    reader: Option<JoinHandle<std::io::Result<Zeroizing<Vec<u8>>>>>,
}
impl ReapedChild {
    fn finish_writer(&mut self) -> StoreResult<()> {
        self.writer
            .take()
            .ok_or(StoreError::Unavailable)?
            .join()
            .map_err(|_| StoreError::Unavailable)?
            .map_err(|_| StoreError::Unavailable)
    }

    fn finish_reader(&mut self) -> StoreResult<Zeroizing<Vec<u8>>> {
        self.reader
            .take()
            .ok_or(StoreError::Unavailable)?
            .join()
            .map_err(|_| StoreError::Unavailable)?
            .map_err(|_| StoreError::Unavailable)
    }
}
impl Drop for ReapedChild {
    fn drop(&mut self) {
        // The worker is the sole reader/writer of these pipes. It clears their
        // inheritance before native APIs run, so kill/reap closes both pipe
        // ends and unblocks both threads. Neither thread is ever detached.
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

#[cfg(unix)]
fn prevent_pipe_inheritance() -> StoreResult<()> {
    for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO] {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
            return Err(StoreError::Unavailable);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn prevent_pipe_inheritance() -> StoreResult<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
    ] {
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(StoreError::Unavailable);
        }
    }
    Ok(())
}

impl NativeStore {
    /// The host passes its own executable; never accept an API caller's path.
    pub fn current_executable(start: StartProcess) -> StoreResult<Self> {
        Ok(Self {
            executable: std::env::current_exe().map_err(|_| StoreError::Unavailable)?,
            start,
        })
    }

    fn call(&self, request: Request) -> StoreResult<Response> {
        request.key.validate()?;
        let wire = Zeroizing::new(serde_json::to_vec(&request).map_err(|_| StoreError::Corrupt)?);
        if wire.len() > MAX_REQUEST_BYTES as usize {
            return Err(StoreError::Corrupt);
        }
        let mut command = Command::new(&self.executable);
        command
            .arg(WORKER_ARGUMENT)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        let mut child = ReapedChild {
            child: (self.start)(&mut command).map_err(|_| StoreError::Unavailable)?,
            writer: None,
            reader: None,
        };
        let stdin = child.child.stdin.take().ok_or(StoreError::Unavailable)?;
        let stdout = child.child.stdout.take().ok_or(StoreError::Unavailable)?;
        let started = Instant::now();
        child.writer = Some(
            std::thread::Builder::new()
                .name("cut-connection-pipe".into())
                .spawn(move || {
                    let mut stdin = stdin;
                    stdin.write_all(&wire)
                })
                .map_err(|_| StoreError::Unavailable)?,
        );
        child.reader = Some(
            std::thread::Builder::new()
                .name("cut-connection-reply".into())
                .spawn(move || {
                    let mut bytes = Zeroizing::new(Vec::new());
                    stdout.take(MAX_WIRE_BYTES + 1).read_to_end(&mut bytes)?;
                    Ok(bytes)
                })
                .map_err(|_| StoreError::Unavailable)?,
        );
        loop {
            match child
                .child
                .try_wait()
                .map_err(|_| StoreError::Unavailable)?
            {
                Some(status) if status.success() => {
                    child.finish_writer()?;
                    break;
                }
                Some(_) => return Err(StoreError::Unavailable),
                None if started.elapsed() >= DEADLINE => return Err(StoreError::Timeout),
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        let bytes = child.finish_reader()?;
        if bytes.len() as u64 > MAX_WIRE_BYTES {
            return Err(StoreError::Corrupt);
        }
        let response: Response = serde_json::from_slice(&bytes).map_err(|_| StoreError::Corrupt)?;
        if let Some(error) = response.error {
            return Err(error);
        }
        Ok(response)
    }
}

impl ProtectedStore for NativeStore {
    fn read(&self, key: &StoreKey) -> StoreResult<SecretRecord> {
        let response = self.call(Request {
            operation: Operation::Read,
            key: key.clone(),
            value: None,
        })?;
        SecretRecord::decode(response.value.as_deref().ok_or(StoreError::Corrupt)?)
    }

    fn write(&self, key: &StoreKey, value: &SecretRecord) -> StoreResult<()> {
        self.call(Request {
            operation: Operation::Write,
            key: key.clone(),
            value: Some(value.encode()),
        })
        .map(|_| ())
    }

    fn delete(&self, key: &StoreKey) -> StoreResult<()> {
        self.call(Request {
            operation: Operation::Delete,
            key: key.clone(),
            value: None,
        })
        .map(|_| ())
    }
}

/// Must run before host logging/runtime initialization. This is private native
/// pipe IPC, not a public secret-return command. Refuse interactive use.
pub fn run_worker_if_requested() -> Option<i32> {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(WORKER_ARGUMENT)) {
        return None;
    }
    if std::env::args_os().len() != 2
        || std::io::stdin().is_terminal()
        || std::io::stdout().is_terminal()
    {
        return Some(2);
    }
    std::panic::set_hook(Box::new(|_| {}));
    if prevent_pipe_inheritance().is_err() {
        return Some(2);
    }
    // A caller crash must not leave a store call or system consent prompt
    // waiting forever after the supervising process has disappeared.
    if std::thread::Builder::new()
        .name("cut-connection-deadline".into())
        .spawn(|| {
            std::thread::sleep(DEADLINE + Duration::from_secs(1));
            std::process::exit(2);
        })
        .is_err()
    {
        return Some(2);
    }
    let result = execute_worker();
    let response = match result {
        Ok(value) => Response { error: None, value },
        Err(error) => Response {
            error: Some(error),
            value: None,
        },
    };
    let wire = match serde_json::to_vec(&response) {
        Ok(bytes) => Zeroizing::new(bytes),
        Err(_) => return Some(1),
    };
    Some(if std::io::stdout().write_all(&wire).is_ok() {
        0
    } else {
        1
    })
}

fn execute_worker() -> StoreResult<Option<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    std::io::stdin()
        .take(MAX_REQUEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| StoreError::Corrupt)?;
    if bytes.len() as u64 > MAX_REQUEST_BYTES {
        return Err(StoreError::Corrupt);
    }
    let request: Request = serde_json::from_slice(&bytes).map_err(|_| StoreError::Corrupt)?;
    request.key.validate()?;
    // Bind private IPC to the independently resolved selected profile. A
    // command launched for an isolated home cannot supply the normal key.
    let profile = Profile::open(&Profile::state_home()?, StoreNamespace::from_environment()?)?;
    if request.key != profile.key(SecretKind::Cli)?
        && request.key != profile.key(SecretKind::Mcp)?
    {
        return Err(StoreError::UnsafeProfile);
    }
    native::verify_worker_parent(&request.key)?;
    match request.operation {
        Operation::Read if request.value.is_none() => {
            native::read(&request.key).map(|value| Some(value.encode()))
        }
        Operation::Write => {
            let record =
                SecretRecord::decode(request.value.as_deref().ok_or(StoreError::Corrupt)?)?;
            native::write(&request.key, &record)?;
            Ok(None)
        }
        Operation::Delete if request.value.is_none() => native::delete(&request.key).map(|_| None),
        _ => Err(StoreError::Corrupt),
    }
}
