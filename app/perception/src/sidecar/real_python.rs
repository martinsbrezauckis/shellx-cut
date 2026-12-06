//! The last step of the Python ladder: a Python found on PATH, accepted only
//! when it really runs as Python.
//!
//! A command that is merely named `python` is not a Python: on Windows it can be
//! the Microsoft Store shortcut (`WindowsApps\python.exe`, a zero-length
//! app-execution alias that answers with a Store hint and exit 9009), and on a
//! Mac `/usr/bin/python3` may be Apple's installer stub. Each candidate is
//! therefore asked one cheap question, `python -c "import sys; print(sys.version_info[:2])"`,
//! with a short timeout; anything that does not answer with a version of Python 3
//! is skipped and the next PATH entry is tried. The answer is cached per PATH
//! value for the life of the process.
//!
//! The Python of a source build or a test run must also be new enough for the
//! bundled scripts (3.10 or newer: `local_media_io.py` uses `str | None`), so the
//! step looks for `python3.13` down to `python3.10` first and then `python3`, and
//! skips any whose version is older. Apple's own `python3` is 3.9.6.
//!
//! This step is for source builds and test runs only. An installed app (its
//! `perception` payload beside the executable) never uses a Python from PATH:
//! Cut runs captions on the Python that Install captions provisions.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// Oldest Python the bundled scripts run on.
const MIN_SOURCE_PYTHON: (u32, u32) = (3, 10);

/// Program names tried on PATH, newest first.
fn candidate_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["python.exe"]
    } else {
        &[
            "python3.13",
            "python3.12",
            "python3.11",
            "python3.10",
            "python3",
        ]
    }
}

/// The version in `output` (stdout of the probe), like `(3, 12)`, when it is a Python 3.
fn parse_python3_version(output: &str) -> Option<(u32, u32)> {
    let text = output.trim();
    let inner = text.strip_prefix('(').and_then(|t| t.strip_suffix(')'))?;
    let mut parts = inner.split(',').map(str::trim);
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    (major >= 3).then_some((major, minor))
}

/// True when `candidate` really runs as Python 3 (any 3.x).
pub fn runs_as_python(candidate: &Path) -> bool {
    python_version(candidate).is_some()
}

/// Run the probe against one candidate. None for a command that cannot start,
/// exits non-zero (the Store shortcut exits 9009), answers anything else, or
/// does not answer within the timeout; else its (major, minor) version.
fn python_version(candidate: &Path) -> Option<(u32, u32)> {
    let mut command = Command::new(candidate);
    command
        .args(["-c", "import sys; print(sys.version_info[:2])"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[allow(clippy::disallowed_methods)]
    let started = cut_media::process_start::exclusive(|| command.spawn());
    let Ok(mut child) = started else {
        return None;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut text = String::new();
                if let Some(mut out) = child.stdout.take() {
                    use std::io::Read;
                    let _ = out.read_to_string(&mut text);
                }
                return parse_python3_version(&text);
            }
            Ok(None) if started.elapsed() < PROBE_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// On a Mac, `/usr/bin/python3` without the Command Line Tools is Apple's stub:
/// running it opens an installer dialog. Never start it as a probe.
fn is_apple_installer_stub(candidate: &Path) -> bool {
    cfg!(target_os = "macos")
        && candidate.starts_with("/usr/bin")
        && !Path::new("/Library/Developer/CommandLineTools/usr/bin/python3").exists()
}

/// First PATH entry that is acceptable to `probe` (the real one in production),
/// trying `names` in order: the first name wins over a later name in an earlier folder.
pub(super) fn first_real_python(
    path_var: &OsStr,
    names: &[&str],
    probe: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    names.iter().find_map(|name| {
        std::env::split_paths(path_var)
            // A relative entry would be searched against the current folder.
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(name))
            // symlink_metadata also sees app-execution aliases, which `is_file` hides.
            .filter(|path| path.symlink_metadata().is_ok())
            .filter(|path| !is_apple_installer_stub(path))
            .find(|path| probe(path))
    })
}

/// Python 3 that is also new enough for the bundled scripts.
fn is_new_enough(candidate: &Path) -> bool {
    python_version(candidate).is_some_and(|version| version >= MIN_SOURCE_PYTHON)
}

static CACHE: Mutex<Vec<(OsString, Option<PathBuf>)>> = Mutex::new(Vec::new());

/// The Python in `path_var` that really runs, or None. Cached per PATH value.
/// Taking the PATH as a value (not reading the process environment) lets tests
/// choose a PATH without changing it for every other test.
pub(super) fn real_python_in(path_var: &OsStr) -> Option<PathBuf> {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, found)) = cache.iter().find(|(key, _)| key == path_var) {
        return found.clone();
    }
    let found = first_real_python(path_var, candidate_names(), &is_new_enough);
    cache.push((path_var.to_os_string(), found.clone()));
    found
}

/// The Python a source test run uses for the bundled scripts, or the one plain
/// sentence a test prints before it skips itself. Never a silent pass: the sentence
/// names the newest version found and the version needed.
pub fn python_for_source_tests() -> Result<PathBuf, String> {
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    if let Some(found) = real_python_in(&path_var) {
        return Ok(found);
    }
    let newest = first_real_python(&path_var, candidate_names(), &runs_as_python)
        .and_then(|p| python_version(&p));
    let (need_major, need_minor) = MIN_SOURCE_PYTHON;
    Err(match newest {
        Some((major, minor)) => format!(
            "Skipped: this test needs Python {need_major}.{need_minor} or newer on PATH, and the newest found is Python {major}.{minor}."
        ),
        None => format!(
            "Skipped: this test needs Python {need_major}.{need_minor} or newer on PATH, and no Python 3 was found."
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_python_three_version_answer_counts() {
        assert!(parse_python3_version("(3, 13)\n").is_some());
        assert!(parse_python3_version("(3, 9)").is_some());
        assert!(parse_python3_version("(2, 7)").is_none());
        assert!(parse_python3_version(
            "Python was not found; run without arguments to install from the Microsoft Store"
        )
        .is_none());
        assert!(parse_python3_version("").is_none());
    }

    #[test]
    fn a_candidate_that_is_not_python_is_skipped_for_the_next_path_entry() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("store");
        let real = dir.path().join("real");
        std::fs::create_dir_all(&fake).unwrap();
        std::fs::create_dir_all(&real).unwrap();
        for d in [&fake, &real] {
            std::fs::write(d.join(candidate_names().last().unwrap()), b"x").unwrap();
        }
        let path = std::env::join_paths([&fake, &real]).unwrap();
        let probe = |p: &Path| p.starts_with(&real);
        assert_eq!(
            first_real_python(&path, candidate_names(), &probe),
            Some(real.join(candidate_names().last().unwrap()))
        );
        assert_eq!(
            first_real_python(&path, candidate_names(), &|_| false),
            None
        );
        let empty = std::env::join_paths([dir.path().join("nothing")]).unwrap();
        assert_eq!(
            first_real_python(&empty, candidate_names(), &|_| true),
            None
        );
    }

    #[test]
    fn the_newest_named_python_wins_over_a_plain_python3() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let path = std::env::join_paths([&bin]).unwrap();
        for name in candidate_names() {
            std::fs::write(bin.join(name), b"x").unwrap();
        }
        assert_eq!(
            first_real_python(&path, candidate_names(), &|_| true),
            Some(bin.join(candidate_names()[0]))
        );
    }

    #[test]
    fn a_python_older_than_three_ten_is_not_new_enough() {
        let dir = tempfile::tempdir().unwrap();
        let old = script(
            dir.path(),
            "old",
            "#!/bin/sh\necho '(3, 9)'\n",
            "@echo (3, 9)\n",
        );
        let ok = script(
            dir.path(),
            "ok",
            "#!/bin/sh\necho '(3, 10)'\n",
            "@echo (3, 10)\n",
        );
        assert!(runs_as_python(&old), "it is still a working Python 3");
        assert!(!is_new_enough(&old));
        assert!(is_new_enough(&ok));
        assert_eq!(parse_python3_version("(3, 9)"), Some((3, 9)));
        assert_eq!(parse_python3_version("(2, 7)"), None);
    }

    /// Write a small command script: a batch file on Windows, a shell script elsewhere.
    fn script(dir: &Path, name: &str, unix_body: &str, windows_body: &str) -> PathBuf {
        #[cfg(windows)]
        {
            let p = dir.join(format!("{name}.cmd"));
            std::fs::write(&p, windows_body.replace('\n', "\r\n")).unwrap();
            let _ = unix_body;
            p
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.join(format!("{name}.sh"));
            std::fs::write(&p, unix_body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            let _ = windows_body;
            p
        }
    }

    /// A command that behaves like the Windows Store shortcut (prints its hint,
    /// exits 9009) is rejected by the real probe; one that answers like Python
    /// is accepted; one that never answers is stopped at the timeout.
    #[test]
    fn the_real_probe_rejects_the_store_shortcut_and_accepts_python() {
        let dir = tempfile::tempdir().unwrap();
        let stub = script(
            dir.path(),
            "stub",
            "#!/bin/sh\necho 'Python was not found; run without arguments to install from the Microsoft Store'\nexit 9009\n",
            "@echo Python was not found; run without arguments to install from the Microsoft Store\n@exit /b 9009\n",
        );
        let real = script(
            dir.path(),
            "real",
            "#!/bin/sh\necho '(3, 12)'\n",
            "@echo (3, 12)\n",
        );
        assert!(!runs_as_python(&stub));
        assert!(runs_as_python(&real));
        assert!(!runs_as_python(&dir.path().join("missing")));
        #[cfg(not(windows))]
        {
            let slow = script(
                dir.path(),
                "slow",
                "#!/bin/sh\nsleep 30\necho '(3, 12)'\n",
                "",
            );
            let started = Instant::now();
            assert!(!runs_as_python(&slow));
            assert!(started.elapsed() < Duration::from_secs(15));
        }
    }
}
