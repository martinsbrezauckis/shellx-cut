//! macOS `posix_spawnp` helper with `POSIX_SPAWN_CLOEXEC_DEFAULT`.
//!
//! macOS has no `pipe2(..., O_CLOEXEC)` syscall, so a pipe is inheritable for
//! the moment between `pipe()` and `FIOCLEX`, and a `std` or `tokio` start in
//! that moment copies it into the child; EOF then waits for that child, past
//! the media child's exit and process-group teardown. Two halves close that:
//! - an owned child is spawned with `POSIX_SPAWN_CLOEXEC_DEFAULT`, so it keeps
//!   only the descriptors placed in `posix_spawn_file_actions_t` (it cannot take
//!   another spawner's pipe);
//! - an owned child's pipes are created and marked inside
//!   `process_start::exclusive`, which every other start in the engine also
//!   holds, so none of them can run during that moment.
//!
//! Anonymous pipes, not FIFOs: on macOS 27.2.1 a blocking read of a freshly
//! opened FIFO sometimes never returned after every writer had closed (3 to 9
//! of 240,000 starts under concurrent creation), also with creation serialised.

use super::spawned::{StdioMode, StdioSpec};
use std::collections::BTreeMap;
use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};

extern "C" {
    fn posix_spawn_file_actions_addchdir_np(
        file_actions: *mut libc::posix_spawn_file_actions_t,
        path: *const libc::c_char,
    ) -> libc::c_int;
    fn posix_spawn_file_actions_addinherit_np(
        file_actions: *mut libc::posix_spawn_file_actions_t,
        filedes: libc::c_int,
    ) -> libc::c_int;
}

pub struct MacosChild {
    pid: libc::pid_t,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
    status: Option<ExitStatus>,
}

impl MacosChild {
    pub fn id(&self) -> u32 {
        self.pid as u32
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.status {
            return Ok(Some(status));
        }
        let mut raw = 0;
        loop {
            let pid = unsafe { libc::waitpid(self.pid, &mut raw, libc::WNOHANG) };
            if pid == 0 {
                return Ok(None);
            }
            if pid == self.pid {
                let status = ExitStatus::from_raw(raw);
                self.status = Some(status);
                return Ok(Some(status));
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        if let Some(status) = self.status {
            return Ok(status);
        }
        let mut raw = 0;
        loop {
            let pid = unsafe { libc::waitpid(self.pid, &mut raw, 0) };
            if pid == self.pid {
                let status = ExitStatus::from_raw(raw);
                self.status = Some(status);
                return Ok(status);
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    pub fn kill(&mut self) -> io::Result<()> {
        if self.status.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "cannot kill exited process",
            ));
        }
        if unsafe { libc::kill(self.pid, libc::SIGKILL) } == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

struct SpawnFileActions(MaybeUninit<libc::posix_spawn_file_actions_t>);

impl SpawnFileActions {
    fn new() -> io::Result<Self> {
        let mut inner = MaybeUninit::uninit();
        cvt_nz(unsafe { libc::posix_spawn_file_actions_init(inner.as_mut_ptr()) })?;
        Ok(Self(inner))
    }

    fn as_mut_ptr(&mut self) -> *mut libc::posix_spawn_file_actions_t {
        self.0.as_mut_ptr()
    }

    fn as_ptr(&self) -> *const libc::posix_spawn_file_actions_t {
        self.0.as_ptr()
    }
}

impl Drop for SpawnFileActions {
    fn drop(&mut self) {
        unsafe {
            libc::posix_spawn_file_actions_destroy(self.0.as_mut_ptr());
        }
    }
}

struct SpawnAttr(MaybeUninit<libc::posix_spawnattr_t>);

impl SpawnAttr {
    fn new() -> io::Result<Self> {
        let mut inner = MaybeUninit::uninit();
        cvt_nz(unsafe { libc::posix_spawnattr_init(inner.as_mut_ptr()) })?;
        Ok(Self(inner))
    }

    fn as_mut_ptr(&mut self) -> *mut libc::posix_spawnattr_t {
        self.0.as_mut_ptr()
    }

    fn as_ptr(&self) -> *const libc::posix_spawnattr_t {
        self.0.as_ptr()
    }
}

impl Drop for SpawnAttr {
    fn drop(&mut self) {
        unsafe {
            libc::posix_spawnattr_destroy(self.0.as_mut_ptr());
        }
    }
}

struct PreparedStream {
    child_fd: Option<OwnedFd>,
    parent_fd: Option<OwnedFd>,
    inherit: bool,
}

pub fn spawn_command(
    command: &Command,
    stdio: StdioSpec,
    process_group: Option<libc::pid_t>,
    clean_env: bool,
) -> io::Result<MacosChild> {
    let cwd = command.get_current_dir();
    let program = resolve_program_for_cwd(command.get_program(), cwd)?;
    let argv = build_argv(&program, command.get_args())?;
    let envp = build_envp(command, clean_env)?;

    let mut dev_null: Option<OwnedFd> = None;
    let stdin_stream = prepare_stream(stdio.stdin, true, &mut dev_null)?;
    let stdout_stream = prepare_stream(stdio.stdout, false, &mut dev_null)?;
    let stderr_stream = prepare_stream(stdio.stderr, false, &mut dev_null)?;

    let mut file_actions = SpawnFileActions::new()?;
    apply_stream(&mut file_actions, &stdin_stream, libc::STDIN_FILENO)?;
    apply_stream(&mut file_actions, &stdout_stream, libc::STDOUT_FILENO)?;
    apply_stream(&mut file_actions, &stderr_stream, libc::STDERR_FILENO)?;

    if let Some(dir) = cwd {
        let c_dir = cstring_from_os(dir.as_os_str())?;
        cvt_nz(unsafe {
            posix_spawn_file_actions_addchdir_np(file_actions.as_mut_ptr(), c_dir.as_ptr())
        })?;
    }

    let mut attr = SpawnAttr::new()?;
    let mut flags: libc::c_short =
        (libc::POSIX_SPAWN_CLOEXEC_DEFAULT | libc::POSIX_SPAWN_SETSIGDEF) as libc::c_short;
    if let Some(pgroup) = process_group {
        flags |= libc::POSIX_SPAWN_SETPGROUP as libc::c_short;
        cvt_nz(unsafe { libc::posix_spawnattr_setpgroup(attr.as_mut_ptr(), pgroup) })?;
    }

    let mut default_set = MaybeUninit::<libc::sigset_t>::uninit();
    cvt(unsafe { libc::sigemptyset(default_set.as_mut_ptr()) })?;
    cvt(unsafe { libc::sigaddset(default_set.as_mut_ptr(), libc::SIGPIPE) })?;
    cvt_nz(unsafe {
        libc::posix_spawnattr_setsigdefault(attr.as_mut_ptr(), default_set.as_ptr())
    })?;
    cvt_nz(unsafe { libc::posix_spawnattr_setflags(attr.as_mut_ptr(), flags) })?;

    let argv_ptrs: Vec<*mut libc::c_char> = argv
        .iter()
        .map(|arg| arg.as_ptr().cast_mut())
        .chain(std::iter::once(std::ptr::null_mut()))
        .collect();
    let envp_ptrs: Vec<*mut libc::c_char> = envp
        .iter()
        .map(|entry| entry.as_ptr().cast_mut())
        .chain(std::iter::once(std::ptr::null_mut()))
        .collect();

    let mut pid: libc::pid_t = 0;
    let rc = unsafe {
        libc::posix_spawnp(
            &mut pid,
            argv[0].as_ptr(),
            file_actions.as_ptr(),
            attr.as_ptr(),
            argv_ptrs.as_ptr(),
            envp_ptrs.as_ptr(),
        )
    };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc));
    }

    drop(stdin_stream.child_fd);
    drop(stdout_stream.child_fd);
    drop(stderr_stream.child_fd);
    drop(dev_null);

    Ok(MacosChild {
        pid,
        stdin: stdin_stream.parent_fd.map(ChildStdin::from),
        stdout: stdout_stream.parent_fd.map(ChildStdout::from),
        stderr: stderr_stream.parent_fd.map(ChildStderr::from),
        status: None,
    })
}

fn prepare_stream(
    mode: StdioMode,
    child_reads: bool,
    dev_null: &mut Option<OwnedFd>,
) -> io::Result<PreparedStream> {
    match mode {
        StdioMode::Inherit => Ok(PreparedStream {
            child_fd: None,
            parent_fd: None,
            inherit: true,
        }),
        StdioMode::Null => {
            let null_fd = match dev_null {
                Some(existing) => duplicate_cloexec_ge_3(existing.as_fd())?,
                None => {
                    let opened = open_dev_null()?;
                    let copy = duplicate_cloexec_ge_3(opened.as_fd())?;
                    *dev_null = Some(opened);
                    copy
                }
            };
            Ok(PreparedStream {
                child_fd: Some(null_fd),
                parent_fd: None,
                inherit: false,
            })
        }
        StdioMode::Piped => {
            let (read_end, write_end) = cloexec_pipe()?;
            let (parent_fd, child_fd) = if child_reads {
                (write_end, read_end)
            } else {
                (read_end, write_end)
            };
            Ok(PreparedStream {
                child_fd: Some(child_fd),
                parent_fd: Some(parent_fd),
                inherit: false,
            })
        }
    }
}

fn apply_stream(
    file_actions: &mut SpawnFileActions,
    stream: &PreparedStream,
    target_fd: libc::c_int,
) -> io::Result<()> {
    if let Some(fd) = &stream.child_fd {
        cvt_nz(unsafe {
            libc::posix_spawn_file_actions_adddup2(
                file_actions.as_mut_ptr(),
                fd.as_raw_fd(),
                target_fd,
            )
        })?;
    } else if stream.inherit && unsafe { libc::fcntl(target_fd, libc::F_GETFD) } != -1 {
        cvt_nz(unsafe {
            posix_spawn_file_actions_addinherit_np(file_actions.as_mut_ptr(), target_fd)
        })?;
    }
    Ok(())
}

/// An anonymous pipe, made and marked close-on-exec while no other start in
/// this process is running (see the module comment).
fn cloexec_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    crate::process_start::exclusive(|| {
        let mut fds = [0 as libc::c_int; 2];
        cvt(unsafe { libc::pipe(fds.as_mut_ptr()) })?;
        let read_end = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let write_end = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        set_cloexec(&read_end)?;
        set_cloexec(&write_end)?;
        Ok((ensure_fd_ge_3(read_end)?, ensure_fd_ge_3(write_end)?))
    })
}

fn set_cloexec(fd: &OwnedFd) -> io::Result<()> {
    cvt(unsafe { libc::ioctl(fd.as_raw_fd(), libc::FIOCLEX) })?;
    Ok(())
}

fn ensure_fd_ge_3(fd: OwnedFd) -> io::Result<OwnedFd> {
    if fd.as_raw_fd() >= 3 {
        Ok(fd)
    } else {
        duplicate_cloexec_ge_3(fd.as_fd())
    }
}

fn duplicate_cloexec_ge_3(fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
    let dup = cvt(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) })?;
    Ok(unsafe { OwnedFd::from_raw_fd(dup) })
}

fn open_dev_null() -> io::Result<OwnedFd> {
    let fd = cvt(unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC, 0) })?;
    ensure_fd_ge_3(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn resolve_program_for_cwd(program: &OsStr, cwd: Option<&Path>) -> io::Result<OsString> {
    let bytes = program.as_bytes();
    let Some(cwd) = cwd else {
        return Ok(program.to_os_string());
    };
    let path = Path::new(program);
    // Work around the macOS posix_spawn + addchdir_np relative-executable ENOENT bug.
    if bytes.contains(&b'/') && !path.is_absolute() {
        let joined: PathBuf = if cwd.is_absolute() {
            cwd.join(path)
        } else {
            std::env::current_dir()?.join(cwd).join(path)
        };
        return Ok(joined.into_os_string());
    }
    Ok(program.to_os_string())
}

fn build_argv<'a>(
    program: &OsStr,
    args: impl Iterator<Item = &'a OsStr>,
) -> io::Result<Vec<CString>> {
    let mut argv = vec![cstring_from_os(program)?];
    for arg in args {
        argv.push(cstring_from_os(arg)?);
    }
    Ok(argv)
}

fn build_envp(command: &Command, clean_env: bool) -> io::Result<Vec<CString>> {
    let mut map: BTreeMap<OsString, OsString> = if clean_env {
        BTreeMap::new()
    } else {
        std::env::vars_os().collect()
    };
    for (key, value) in command.get_envs() {
        if key.as_bytes().contains(&0) || key.as_bytes().contains(&b'=') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid environment variable key",
            ));
        }
        match value {
            Some(val) => {
                if val.as_bytes().contains(&0) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "nul byte found in environment variable value",
                    ));
                }
                map.insert(key.to_os_string(), val.to_os_string());
            }
            None => {
                map.remove(key);
            }
        }
    }
    let mut envp = Vec::with_capacity(map.len());
    for (key, val) in map {
        let mut entry = Vec::with_capacity(key.len() + 1 + val.len() + 1);
        entry.extend_from_slice(key.as_bytes());
        entry.push(b'=');
        entry.extend_from_slice(val.as_bytes());
        envp.push(CString::new(entry).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "nul byte found in environment")
        })?);
    }
    Ok(envp)
}

fn cstring_from_os(value: &OsStr) -> io::Result<CString> {
    CString::new(value.as_bytes()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "nul byte found in provided data",
        )
    })
}

fn cvt(result: libc::c_int) -> io::Result<libc::c_int> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

fn cvt_nz(error: libc::c_int) -> io::Result<()> {
    if error == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(error))
    }
}

#[cfg(test)]
mod pipe_creation_tests {
    use super::*;

    #[test]
    fn media_pipe_ends_are_close_on_exec_and_above_the_standard_streams() {
        let (read_end, write_end) = cloexec_pipe().unwrap();
        for end in [&read_end, &write_end] {
            let flags = unsafe { libc::fcntl(end.as_raw_fd(), libc::F_GETFD) };
            assert!(flags != -1 && flags & libc::FD_CLOEXEC != 0);
            assert!(end.as_raw_fd() >= 3);
        }
    }

    #[test]
    fn a_media_pipe_is_not_made_while_another_start_is_running() {
        use std::sync::mpsc;
        use std::time::Duration;
        let (inside_tx, inside) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let starting = std::thread::spawn(move || {
            crate::process_start::exclusive(|| {
                inside_tx.send(()).unwrap();
                let _ = released.recv_timeout(Duration::from_secs(30));
            })
        });
        inside.recv_timeout(Duration::from_secs(30)).unwrap();
        let (made_tx, made) = mpsc::channel();
        let making = std::thread::spawn(move || made_tx.send(cloexec_pipe().is_ok()));
        let early = made.recv_timeout(Duration::from_millis(500));
        release.send(()).unwrap();
        starting.join().unwrap();
        assert!(early.is_err(), "a media pipe was made during another start");
        assert!(made.recv_timeout(Duration::from_secs(30)).unwrap());
        making.join().unwrap().unwrap();
    }
}
