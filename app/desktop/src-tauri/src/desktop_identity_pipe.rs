//! One-use delivery of the desktop relay identity to an owned engine.
#[cfg(unix)]
use std::io::{self, Write};
#[cfg(unix)]
use std::process::{Child, Command};

#[cfg(unix)]
const PIPE_ENV: &str = "SHELLX_CUT_DESKTOP_RELAY_PIPE";
#[cfg(unix)]
const PORT_PIPE_ENV: &str = "SHELLX_CUT_DESKTOP_PORT_PIPE";

#[cfg(unix)]
#[allow(dead_code)]
pub fn spawn(command: &mut Command, identity: &str) -> io::Result<Child> {
    spawn_inner(command, identity, false).map(|(child, _)| child)
}

#[cfg(unix)]
#[allow(dead_code)]
pub(crate) fn spawn_with_port_pipe(
    command: &mut Command,
    identity: &str,
) -> io::Result<(Child, std::io::PipeReader)> {
    let (child, port_reader) = spawn_inner(command, identity, true)?;
    Ok((
        child,
        port_reader.expect("port pipe requested must return reader"),
    ))
}

#[cfg(unix)]
fn spawn_inner(
    command: &mut Command,
    identity: &str,
    with_port_pipe: bool,
) -> io::Result<(Child, Option<std::io::PipeReader>)> {
    // On macOS std creates pipe ends before setting close-on-exec. Hold the
    // shell's spawn gate across that gap; Linux uses atomic pipe2(O_CLOEXEC).
    let (reader, mut writer) = crate::spawn_gate::with_gate(std::io::pipe)?;
    let port_pipe = if with_port_pipe {
        Some(crate::spawn_gate::with_gate(std::io::pipe)?)
    } else {
        None
    };
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let fd = reader.as_raw_fd();
        let port_fd = port_pipe.as_ref().map(|(_, writer)| writer.as_raw_fd());
        // Determine the limit before fork; the child closure uses only fcntl.
        let limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
        let limit = if limit > 0 {
            limit.min(i32::MAX as _) as i32
        } else {
            1024
        };
        command.env(PIPE_ENV, fd.to_string());
        if let Some(port_fd) = port_fd {
            command.env(PORT_PIPE_ENV, port_fd.to_string());
        } else {
            command.env_remove(PORT_PIPE_ENV);
        }
        // SAFETY: fcntl is async-signal-safe; this only changes the forked child.
        unsafe {
            command.pre_exec(move || {
                for other in 3..limit {
                    let flags = libc::fcntl(other, libc::F_GETFD);
                    if flags >= 0 {
                        let keep_open = other == fd || port_fd == Some(other);
                        let flags = if keep_open {
                            flags & !libc::FD_CLOEXEC
                        } else {
                            flags | libc::FD_CLOEXEC
                        };
                        if libc::fcntl(other, libc::F_SETFD, flags) < 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                }
                Ok(())
            });
        }
    }
    let child = crate::spawn_gate::spawn(command);
    drop(reader);
    let port_reader = port_pipe.map(|(port_reader, port_writer)| {
        drop(port_writer);
        port_reader
    });
    let mut child = child?;
    if let Err(error) = writer.write_all(identity.as_bytes()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    drop(writer);
    Ok((child, port_reader))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::sync::atomic::{AtomicBool, Ordering};

    const RACE_CHILD: &str = "CUT_PIPE_RACE_CHILD";
    const BASELINE: &str = "CUT_PIPE_BASELINE";
    const ISOLATED: &str = "CUT_PIPE_TEST_ISOLATED";

    // Run the control and the race without sibling test threads or their FDs.
    // The marker also makes a zero-tests helper invocation fail explicitly.
    fn isolated(name: &str) -> bool {
        if std::env::var_os(ISOLATED).is_some() {
            return true;
        }
        let limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
        let limit = if limit > 0 {
            limit.min(i32::MAX as _) as i32
        } else {
            1024
        };
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", name, "--nocapture"])
            .env(ISOLATED, "1");
        // SAFETY: only async-signal-safe fcntl calls run between fork and exec.
        unsafe {
            command.pre_exec(move || {
                for fd in 3..limit {
                    let flags = libc::fcntl(fd, libc::F_GETFD);
                    if flags >= 0 && libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let output = crate::spawn_gate::output(&mut command).expect("isolated pipe test");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("isolated pipe test completed"),
            "isolated test failed or did not run: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        println!("isolated pipe test completed");
        false
    }

    fn pipe_identity(fd: i32) -> Option<String> {
        let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(fd, info.as_mut_ptr()) } != 0 {
            return None;
        }
        let info = unsafe { info.assume_init() };
        (info.st_mode & libc::S_IFMT == libc::S_IFIFO)
            .then(|| format!("{}:{}", info.st_dev, info.st_ino))
    }

    fn descriptors() -> impl Iterator<Item = i32> {
        let dir = if cfg!(target_os = "linux") {
            "/proc/self/fd"
        } else {
            "/dev/fd"
        };
        std::fs::read_dir(dir)
            .expect("descriptor directory")
            .filter_map(|entry| {
                entry
                    .expect("descriptor entry")
                    .file_name()
                    .to_string_lossy()
                    .parse::<i32>()
                    .ok()
            })
            .filter(|fd| *fd > 2)
    }

    // Keep each baseline pipe alive so its inode cannot be reused during the test.
    fn baseline() -> (String, Vec<OwnedFd>) {
        let mut held = Vec::new();
        let mut identities = Vec::new();
        for fd in descriptors() {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            if flags < 0 || flags & libc::FD_CLOEXEC != 0 || pipe_identity(fd).is_none() {
                continue;
            }
            let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
            if copy < 0 {
                continue;
            }
            let copy = unsafe { OwnedFd::from_raw_fd(copy) };
            if let Some(identity) = pipe_identity(copy.as_raw_fd()) {
                identities.push(identity);
                held.push(copy);
            }
        }
        (identities.join(","), held)
    }

    fn child(baseline: &str) -> std::process::Output {
        crate::spawn_gate::output(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "desktop_identity_pipe::tests::ordinary_child_has_no_extra_pipe_end",
                ])
                .env(RACE_CHILD, "1")
                .env(BASELINE, baseline),
        )
        .expect("ordinary child")
    }

    #[test]
    fn ordinary_child_has_no_extra_pipe_end() {
        if std::env::var_os(RACE_CHILD).is_none() {
            return;
        }
        let baseline = std::env::var(BASELINE).expect("pipe baseline");
        for fd in descriptors() {
            if let Some(identity) = pipe_identity(fd) {
                assert!(
                    baseline.split(',').any(|known| known == identity),
                    "extra pipe fd {fd}"
                );
            }
        }
    }

    #[test]
    fn unlisted_pipe_is_detected() {
        if !isolated("desktop_identity_pipe::tests::unlisted_pipe_is_detected") {
            return;
        }
        let (baseline, _held) = baseline();
        assert!(
            baseline.is_empty(),
            "isolated control inherited an extra pipe"
        );
        let mut fds = [-1; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let reader = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let _writer = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        let output = child(&baseline);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!output.status.success(), "unlisted pipe was accepted");
        assert!(
            stdout.contains(&format!("extra pipe fd {}", reader.as_raw_fd())),
            "{stdout}"
        );
        println!("isolated pipe test completed");
    }

    #[test]
    fn concurrent_pipe_creation_does_not_leak_to_ordinary_children() {
        if !isolated("desktop_identity_pipe::tests::concurrent_pipe_creation_does_not_leak_to_ordinary_children") { return; }
        let (baseline, _held) = baseline();
        assert!(baseline.is_empty(), "isolated race inherited an extra pipe");
        let running = AtomicBool::new(true);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while running.load(Ordering::Relaxed) {
                    let pair = crate::spawn_gate::with_gate(std::io::pipe).unwrap();
                    drop(pair);
                    std::thread::yield_now();
                }
            });
            let mut failure = None;
            for _ in 0..300 {
                let output = child(&baseline);
                if !output.status.success() {
                    failure = Some(String::from_utf8_lossy(&output.stdout).into_owned());
                    break;
                }
            }
            running.store(false, Ordering::Relaxed);
            if let Some(output) = failure {
                panic!("child inherited a pipe: {output}");
            }
        });
        println!("isolated pipe test completed");
    }
}
