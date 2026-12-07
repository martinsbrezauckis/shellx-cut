//! Completion grace is distinct from process-stop grace.
use super::*;
use std::time::Duration;

fn exited_child() -> ManagedChild {
    #[cfg(unix)]
    let mut command = std::process::Command::new("sh");
    #[cfg(unix)]
    command.args(["-c", "exit 0"]);
    #[cfg(windows)]
    let mut command = std::process::Command::new("cmd");
    #[cfg(windows)]
    command.args(["/c", "exit 0"]);
    let control = super::super::OwnedProcessControl::bounded(Duration::from_secs(30), || false);
    let mut child = ManagedChild::spawn(&mut command, control, "late reader").unwrap();
    assert!(child.wait("late reader").unwrap().success());
    child
}

// Test hook: delay the reader's EOF/result longer than both old 250 ms waits,
// without relying on load. The child is already gone before we start this.
struct LateEof(Receiver<()>);
impl Read for LateEof {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        self.0.recv().unwrap();
        thread::sleep(Duration::from_millis(750));
        Ok(0)
    }
}

#[test]
fn exited_child_allows_late_pipe_reader_results() {
    let mut child = exited_child();
    for lines in [false, true] {
        let (tx, rx) = mpsc::sync_channel(1);
        let reader = if lines {
            read_capped_lines(LateEof(rx), 32, None)
        } else {
            read_capped(LateEof(rx), 32)
        };
        tx.send(()).unwrap();
        assert_eq!(
            finish_reader(reader, &mut child, "late reader").unwrap(),
            b""
        );
    }
}

#[test]
fn exited_child_allows_late_progress_reader_completion() {
    let mut child = exited_child();
    let (tx, rx) = mpsc::sync_channel(1);
    let progress = read_progress(LateEof(rx));
    tx.send(()).unwrap();
    finish_progress(progress, &mut child, 0, &|_| {}).unwrap();
}

#[cfg(unix)]
#[test]
fn outside_process_holding_a_pipe_is_still_a_bounded_error() {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};

    let mut child = exited_child();
    for progress in [false, true] {
        let (input, output) = UnixStream::pair().unwrap();
        // Spawned independently, not in ManagedChild's process group. Eight
        // seconds bounds even a regression to an unbounded completion wait.
        let mut holder = Command::new("sleep")
            .arg("8")
            .stdout(Stdio::from(OwnedFd::from(output)))
            .spawn()
            .unwrap();
        let started = Instant::now();
        let result = if progress {
            finish_progress(read_progress(input), &mut child, 0, &|_| {})
        } else {
            finish_reader(read_capped(input, 32), &mut child, "held pipe").map(|_| ())
        };
        let elapsed = started.elapsed();
        let _ = holder.kill();
        holder.wait().unwrap();
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(error.to_string().contains("did not close"));
        assert!(elapsed < Duration::from_secs(7), "elapsed: {elapsed:?}");
    }
}

/// Leaf probe shared by the mixed-spawner tests: exits 42 when any descriptor
/// from 3 up is a pipe or FIFO, i.e. when the child inherited a pipe end.
/// Lists only the descriptors that are open (`/dev/fd`), so it covers every
/// number and costs little; a checked macOS and Linux control finds a FIFO on
/// descriptor 200 and a pipe on 9, and nothing without one.
#[cfg(unix)]
const INHERITED_PIPE_PROBE: &str = "for f in /dev/fd/*; do n=${f##*/}; \
if [ \"$n\" -ge 3 ] && [ -p \"$f\" ]; then exit 42; fi; done; exit 0";

/// The rig keeps 48 media spawns in flight; each holds several descriptors, and
/// the macOS default soft limit of 256 runs out (EMFILE) long before any leak
/// shows. Raise the soft limit toward the hard one for this test process only.
#[cfg(unix)]
fn raise_open_file_limit() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit/setrlimit read and write a valid local struct.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            let wanted: libc::rlim_t = 4096;
            if limit.rlim_cur < wanted {
                limit.rlim_cur = wanted.min(limit.rlim_max);
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            }
        }
    }
}

/// SEC204-01: a child started by another spawner in the process (here a
/// `std::process::Command`, which sets no close-on-exec default on macOS,
/// started under `process_start::exclusive` like every shipped one) must never
/// hold a media pipe end. A stress run of thousands of process starts:
/// run it alone (rig `media-pipe-mixed-standard-stress`), so neither its load
/// disturbs timing tests nor pipes made by other tests are counted.
#[cfg(unix)]
#[test]
#[ignore = "stress run: thousands of process starts"]
fn media_pipes_never_reach_standard_command_children() {
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Barrier;

    raise_open_file_limit();
    // Measured without the start lock (pipe() + FIOCLEX, plain starts) on a
    // 10-core Mac with these numbers: 15 to 33 of 16,000 children took a
    // media pipe. Owned
    // media spawns sleep in their wait poll, so many creators are needed to
    // keep pipe creation busy; no extra CPU load (it starved sibling tests).
    const CREATORS: usize = 48;
    const CHECKERS: usize = 8;
    const CHECKS: usize = 16_000;
    let stop = AtomicBool::new(false);
    let next = AtomicUsize::new(0);
    let leaks = AtomicUsize::new(0);
    let barrier = Barrier::new(CREATORS + CHECKERS);
    let started = Instant::now();
    thread::scope(|scope| {
        for _ in 0..CREATORS {
            scope.spawn(|| {
                barrier.wait();
                while !stop.load(Ordering::Relaxed) {
                    let control =
                        super::super::OwnedProcessControl::bounded(Duration::from_secs(60), || {
                            false
                        });
                    let output = super::super::run_owned_command(
                        &mut Command::new("true"),
                        &control,
                        "media pipe creator",
                    )
                    .expect("media pipe creator");
                    assert!(output.status.success());
                }
            });
        }
        for _ in 0..CHECKERS {
            scope.spawn(|| {
                barrier.wait();
                // Stops the creators even if this checker panics.
                struct StopOnDrop<'a>(&'a AtomicBool);
                impl Drop for StopOnDrop<'_> {
                    fn drop(&mut self) {
                        self.0.store(true, Ordering::Relaxed);
                    }
                }
                let _stop = StopOnDrop(&stop);
                while next.fetch_add(1, Ordering::Relaxed) < CHECKS {
                    // Null stdio: the checker itself creates no pipe, so any
                    // pipe its child holds is a media pipe.
                    let mut command = Command::new("/bin/sh");
                    command
                        .args(["-c", INHERITED_PIPE_PROBE])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    let status = crate::process_start::exclusive(|| command.spawn())
                        .and_then(|mut child| child.wait())
                        .expect("standard checker");
                    match status.code() {
                        Some(0) => {}
                        Some(42) => {
                            leaks.fetch_add(1, Ordering::Relaxed);
                        }
                        other => panic!("probe ended unexpectedly: {other:?}"),
                    }
                }
            });
        }
    });
    let leaked = leaks.load(Ordering::Relaxed);
    println!(
        "MIXED_STANDARD checks={CHECKS} leaks={leaked} seconds={}",
        started.elapsed().as_secs()
    );
    assert_eq!(
        leaked, 0,
        "{leaked} of {CHECKS} standard children held a media pipe"
    );
}

#[cfg(unix)]
fn open_fifo_fds(only_inheritable: bool) -> Vec<libc::c_int> {
    let mut fds = Vec::new();
    for fd in 3..256 {
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut stat) } == 0
            && (stat.st_mode & libc::S_IFMT) == libc::S_IFIFO
        {
            if only_inheritable {
                let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
                if flags < 0 || (flags & libc::FD_CLOEXEC) != 0 {
                    continue;
                }
            }
            fds.push(fd);
        }
    }
    fds
}

#[cfg(unix)]
fn parse_ignored_fds(raw: Option<&std::ffi::OsStr>) -> Vec<libc::c_int> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    raw.to_str()
        .expect("UTF-8 fd ignore list")
        .split(',')
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<libc::c_int>().expect("valid ignored fd"))
        .collect()
}

#[cfg(unix)]
#[test]
fn concurrent_owned_spawns_never_inherit_each_others_pipes() {
    use std::process::Command;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};

    const PROBE_DRIVER_ENV: &str = "SHELLX_CUT_MEDIA_PIPE_LEAK_DRIVER";
    const PROBE_LEAF_ENV: &str = "SHELLX_CUT_MEDIA_PIPE_LEAK_LEAF";
    const PROBE_IGNORE_ENV: &str = "SHELLX_CUT_MEDIA_PIPE_LEAK_IGNORE";

    if std::env::var_os(PROBE_LEAF_ENV).is_some() {
        let ignored = parse_ignored_fds(std::env::var_os(PROBE_IGNORE_ENV).as_deref());
        let leaked: Vec<_> = open_fifo_fds(false)
            .into_iter()
            .filter(|fd| !ignored.contains(fd))
            .collect();
        if !leaked.is_empty() {
            eprintln!("LEAKED_PIPE_FDS={leaked:?}");
            std::process::exit(42);
        }
        return;
    }

    let current_exe = std::env::current_exe().expect("current test binary");
    if std::env::var_os(PROBE_DRIVER_ENV).is_none() {
        let mut command = Command::new(&current_exe);
        command
            .args([
                "--exact",
                "ffmpeg::process::pipes::pipe_tests::concurrent_owned_spawns_never_inherit_each_others_pipes",
                "--nocapture",
            ])
            .env(PROBE_DRIVER_ENV, "1")
            .env_remove(PROBE_IGNORE_ENV);
        let control = super::super::OwnedProcessControl::bounded(Duration::from_secs(60), || false);
        let output = super::super::run_owned_command(&mut command, &control, "pipe leak driver")
            .expect("run pipe leak driver");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "pipe leak driver failed ({:?}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status
        );
        return;
    }

    // Record pipe descriptors already inherited by the driver (for example
    // CI runner IPC pipes) so leaf probes ignore only those baseline fds and
    // still catch any pipe created during the concurrent spawns.
    let ignore_value = open_fifo_fds(true)
        .into_iter()
        .map(|fd| fd.to_string())
        .collect::<Vec<_>>()
        .join(",");

    const CREATOR_THREADS: usize = 4;
    const CHECKER_THREADS: usize = 4;
    const CHECKER_SPAWNS: usize = 800;

    let stop = Arc::new(AtomicBool::new(false));
    let next_spawn = Arc::new(AtomicUsize::new(0));
    let leaks = Arc::new(AtomicUsize::new(0));
    let barrier = Barrier::new(CREATOR_THREADS + CHECKER_THREADS);

    thread::scope(|scope| {
        for _ in 0..CREATOR_THREADS {
            let stop = stop.clone();
            let barrier = &barrier;
            scope.spawn(move || {
                let control =
                    super::super::OwnedProcessControl::bounded(Duration::from_secs(60), || false);
                barrier.wait();
                while !stop.load(Ordering::Relaxed) {
                    let mut command = Command::new("true");
                    let output =
                        super::super::run_owned_command(&mut command, &control, "pipe creator")
                            .expect("spawn pipe creator");
                    assert!(output.status.success());
                }
            });
        }
        for _ in 0..CHECKER_THREADS {
            let stop = stop.clone();
            let next_spawn = next_spawn.clone();
            let leaks = leaks.clone();
            let current_exe = &current_exe;
            let ignore_value = &ignore_value;
            let barrier = &barrier;
            scope.spawn(move || {
                let control =
                    super::super::OwnedProcessControl::bounded(Duration::from_secs(60), || false);
                barrier.wait();
                loop {
                    if next_spawn.fetch_add(1, Ordering::Relaxed) >= CHECKER_SPAWNS {
                        stop.store(true, Ordering::Relaxed);
                        break;
                    }
                    let mut command = Command::new(current_exe);
                    command
                        .args([
                            "--exact",
                            "ffmpeg::process::pipes::pipe_tests::concurrent_owned_spawns_never_inherit_each_others_pipes",
                            "--nocapture",
                        ])
                        .env(PROBE_LEAF_ENV, "1")
                        .env(PROBE_IGNORE_ENV, ignore_value);
                    let output =
                        super::super::run_owned_command(&mut command, &control, "pipe leak leaf")
                            .expect("spawn pipe leak leaf");
                    if output.status.code() == Some(42) {
                        leaks.fetch_add(1, Ordering::Relaxed);
                        eprintln!(
                            "inherited pipe fd detected: {}",
                            String::from_utf8_lossy(&output.stderr).trim()
                        );
                    } else {
                        assert!(
                            output.status.success(),
                            "leaf probe failed unexpectedly: {:?}\n{}",
                            output.status,
                            String::from_utf8_lossy(&output.stderr)
                        );
                    }
                }
            });
        }
    });

    let leaked_count = leaks.load(Ordering::Acquire);
    assert_eq!(
        leaked_count, 0,
        "concurrent owned spawns inherited another thread's pipe {leaked_count} times out of {CHECKER_SPAWNS} spawns"
    );
}

#[cfg(unix)]
#[test]
fn with_clean_env_hides_parent_environment_variables() {
    let mut command = std::process::Command::new("/usr/bin/env");
    command.env_clear();
    command.env("CUT_CLEAN_ENV_ONLY", "present");
    let control = super::super::OwnedProcessControl::bounded(Duration::from_secs(10), || false)
        .with_clean_env(true);
    let output = super::super::run_owned_command(&mut command, &control, "clean env")
        .expect("run /usr/bin/env with clean env");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines, ["CUT_CLEAN_ENV_ONLY=present"]);
}

#[cfg(unix)]
#[test]
fn relative_program_with_current_dir_runs_through_owned_spawn() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let bin_dir = temp.path().join("sub/bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let script = bin_dir.join("hello");
    std::fs::write(&script, "#!/bin/sh\nprintf 'ok-cwd'\n").unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o700);
    std::fs::set_permissions(&script, perms).unwrap();

    let mut command = std::process::Command::new("./sub/bin/hello");
    command.current_dir(temp.path());
    let control = super::super::OwnedProcessControl::bounded(Duration::from_secs(10), || false);
    let output = super::super::run_owned_command(&mut command, &control, "relative cwd program")
        .expect("run relative program with current_dir");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ok-cwd");
}
