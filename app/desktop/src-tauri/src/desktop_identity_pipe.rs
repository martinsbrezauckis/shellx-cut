//! One-use delivery of the desktop relay identity to an owned engine.
#[cfg(unix)]
use std::io::{self, Write};
#[cfg(unix)]
use std::process::{Child, Command};

#[cfg(unix)]
const PIPE_ENV: &str = "SHELLX_CUT_DESKTOP_RELAY_PIPE";

#[cfg(unix)]
pub fn spawn(command: &mut Command, identity: &str) -> io::Result<Child> {
    // On macOS std creates pipe ends before setting close-on-exec. Hold the
    // shell's spawn gate across that gap; Linux uses atomic pipe2(O_CLOEXEC).
    let (reader, mut writer) = crate::spawn_gate::with_gate(std::io::pipe)?;
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let fd = reader.as_raw_fd();
        // Determine the limit before fork; the child closure uses only fcntl.
        let limit = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
        let limit = if limit > 0 {
            limit.min(i32::MAX as _) as i32
        } else {
            1024
        };
        command.env(PIPE_ENV, fd.to_string());
        // SAFETY: fcntl is async-signal-safe; this only changes the forked child.
        unsafe {
            command.pre_exec(move || {
                for other in 3..limit {
                    let flags = libc::fcntl(other, libc::F_GETFD);
                    if flags >= 0 {
                        let flags = if other == fd {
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
    let mut child = child?;
    if let Err(error) = writer.write_all(identity.as_bytes()) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    drop(writer);
    Ok(child)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    const RACE_CHILD: &str = "CUT_PIPE_RACE_CHILD";

    #[test]
    fn ordinary_child_has_no_extra_pipe_end() {
        if std::env::var_os(RACE_CHILD).is_none() {
            return;
        }
        let fd_dir = if cfg!(target_os = "linux") {
            "/proc/self/fd"
        } else {
            "/dev/fd"
        };
        for entry in std::fs::read_dir(fd_dir).expect("descriptor directory") {
            let entry = entry.expect("descriptor entry");
            let Ok(fd) = entry.file_name().to_string_lossy().parse::<i32>() else {
                continue;
            };
            if fd <= 2 {
                continue;
            }
            let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
            if unsafe { libc::fstat(fd, info.as_mut_ptr()) } == 0 {
                let info = unsafe { info.assume_init() };
                assert_ne!(
                    info.st_mode & libc::S_IFMT,
                    libc::S_IFIFO,
                    "extra pipe fd {fd}"
                );
            }
        }
    }

    #[test]
    fn concurrent_pipe_creation_does_not_leak_to_ordinary_children() {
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
                let output = crate::spawn_gate::output(
                    Command::new(std::env::current_exe().unwrap())
                        .args([
                            "--exact",
                            "desktop_identity_pipe::tests::ordinary_child_has_no_extra_pipe_end",
                        ])
                        .env(RACE_CHILD, "1"),
                )
                .expect("ordinary child");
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
    }
}
