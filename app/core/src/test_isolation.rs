//! One test-process-wide isolation of every per-user location.
//!
//! A unit test must never read or write the person's real ShellX Cut: the state
//! folder with `engine.addr`, the recent-projects list and asset library, the
//! downloaded tools folder (FFmpeg, Python sidecar) and the provider CLIs'
//! install dirs. They all derive from `SHELLX_CUT_HOME`, `HOME`, `USERPROFILE`,
//! `LOCALAPPDATA`, `APPDATA` and `XDG_DATA_HOME`, so the test binary points them
//! at one temp folder before `main` runs (see [`isolate_test_process!`]).
//! Child processes a test starts inherit it. PATH and every variable the person
//! or the check script set for a test (`SHELLX_CUT_FFMPEG*`, `RUSTUP_HOME`, ...)
//! are left alone.

use std::path::PathBuf;

/// Marker the isolation sets; a process that has it is already isolated.
pub const MARKER: &str = "SHELLX_CUT_TEST_ISOLATED";

/// Point every per-user location at a per-process temp folder. Idempotent.
/// Call it only before other threads run (the registered hook does).
pub fn install_for_this_process() {
    if std::env::var_os(MARKER).is_some() {
        return;
    }
    // rustup and cargo find their toolchains through HOME: pin them to the real
    // location first so tests that start `rustc` still work.
    let real_home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if let Some(real_home) = real_home {
        let real_home = PathBuf::from(real_home);
        for (key, leaf) in [("RUSTUP_HOME", ".rustup"), ("CARGO_HOME", ".cargo")] {
            if std::env::var_os(key).is_none() {
                std::env::set_var(key, real_home.join(leaf));
            }
        }
    }
    let root = std::env::temp_dir().join(format!("cut-test-process-{}", std::process::id()));
    let user = root.join("user");
    let state = root.join("state");
    for dir in [&user, &state] {
        let _ = std::fs::create_dir_all(dir);
    }
    // Source approvals use the same private key as job temporaries. Keep the
    // isolated test home private even when the host's umask permits group writes.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700));
    }
    std::env::set_var("SHELLX_CUT_HOME", &state);
    std::env::set_var("HOME", &user);
    std::env::set_var("USERPROFILE", &user);
    std::env::set_var("LOCALAPPDATA", user.join("AppData").join("Local"));
    std::env::set_var("APPDATA", user.join("AppData").join("Roaming"));
    std::env::set_var("XDG_DATA_HOME", user.join(".local").join("share"));
    std::env::set_var("SHELLX_CUT_AGENT_SEARCH", "path");
    std::env::set_var(MARKER, "1");
}

/// The folders a test process must never touch, for a guard test: true when
/// `path` lies under the per-process isolation root.
pub fn is_isolated_path(path: &std::path::Path) -> bool {
    path.starts_with(std::env::temp_dir()) && path.to_string_lossy().contains("cut-test-process-")
}

/// Identity of a directory this process created: `(volume serial number, file
/// index)` on Windows, `(device, inode)` on unix. `None` for a link, a junction
/// or a non-directory, so a replaced path is never taken for the original.
///
/// The body between the `identity-copy` markers exists three times, because
/// the two recorder crates do not depend on `cut-core` and so cannot share it:
/// here, in `test_home` of `app/recorder/record-capture/src/lib.rs` and in
/// `test_home` of `app/recorder/record-recovery/src/lib.rs`. Keep them equal.
/// A source check keeps the three copies equal.
pub fn directory_identity(path: &std::path::Path) -> Option<(u64, u64)> {
    // identity-copy:begin (byte-equal in the three files named in the doc comment above)
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem as win;
        // Open the folder itself (never what a junction points to) and ask the
        // file system who it is: volume serial number and file index. The
        // creation time is NOT an identity: NTFS tunnelling hands a folder that
        // is deleted and created again under the same name the old time.
        let handle = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(win::FILE_FLAG_BACKUP_SEMANTICS | win::FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        // SAFETY: the handle is owned by `handle` and stays open for the call;
        // the out-struct is plain data we own.
        let info = unsafe {
            let mut info: win::BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            if win::GetFileInformationByHandle(handle.as_raw_handle() as _, &mut info) == 0 {
                return None;
            }
            info
        };
        if info.dwFileAttributes & win::FILE_ATTRIBUTE_REPARSE_POINT != 0
            || info.dwFileAttributes & win::FILE_ATTRIBUTE_DIRECTORY == 0
        {
            return None;
        }
        Some((
            u64::from(info.dwVolumeSerialNumber),
            (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        ))
    }
    // identity-copy:end
}

/// Register [`install_for_this_process`] to run when the test binary loads,
/// before `main` and before any test thread. Use once per crate, in test cfg:
/// `cut_core::isolate_test_process!();`
#[macro_export]
macro_rules! isolate_test_process {
    () => {
        #[cfg(test)]
        mod __isolate_test_process {
            static OWNED_HOME: std::sync::OnceLock<(u32, std::path::PathBuf, (u64, u64))> =
                std::sync::OnceLock::new();

            extern "C" fn cleanup() {
                let Some((pid, home, pinned)) = OWNED_HOME.get() else {
                    return;
                };
                if *pid != std::process::id() {
                    return;
                }
                // The path must still be the directory this process created: a
                // test that replaced it (or swapped in a link) keeps its data.
                if $crate::test_isolation::directory_identity(home) != Some(*pinned) {
                    return;
                }
                match std::fs::remove_dir_all(home) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        use std::io::Write;
                        let _ = writeln!(std::io::stderr(), "test home cleanup failed: {error}");
                    }
                    _ => {}
                }
            }

            extern "C" fn init() {
                let home =
                    std::env::temp_dir().join(format!("cut-test-process-{}", std::process::id()));
                // Only remove a directory this process created itself. Inherited
                // isolation belongs to the parent; an existing PID path may be stale.
                let owned = std::env::var_os($crate::test_isolation::MARKER).is_none()
                    && std::fs::create_dir(&home).is_ok();
                $crate::test_isolation::install_for_this_process();
                let pinned = if owned {
                    $crate::test_isolation::directory_identity(&home)
                } else {
                    None
                };
                if let Some(pinned) = pinned {
                    let _ = OWNED_HOME.set((std::process::id(), home, pinned));
                    extern "C" {
                        fn atexit(callback: extern "C" fn()) -> i32;
                    }
                    // SAFETY: cleanup has C ABI and remains valid for the process lifetime.
                    assert_eq!(unsafe { atexit(cleanup) }, 0, "register test home cleanup");
                }
            }
            #[cfg_attr(
                any(target_os = "linux", target_os = "android", target_os = "freebsd"),
                link_section = ".init_array"
            )]
            #[cfg_attr(target_os = "macos", link_section = "__DATA,__mod_init_func")]
            #[cfg_attr(windows, link_section = ".CRT$XCU")]
            #[used]
            static INIT: extern "C" fn() = init;
        }
    };
}
