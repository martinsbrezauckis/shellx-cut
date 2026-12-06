//! Which kind of update this installation may run by itself.
//!
//! RULE (Linux; Windows and macOS always install in the app, as before)
//!   * An AppImage updates in the app, like Windows: the updater checks the
//!     feed, downloads the signed AppImage, verifies it twice and replaces the
//!     running image file in place, then restarts on the new version.
//!   * A DEB or RPM install belongs to the package manager. It checks the feed
//!     and shows the same "vX is available" notice with the official release
//!     page, but never downloads or installs anything itself.
//!   * Anything else (an unbundled run, an extracted AppImage, an AppImage the
//!     user cannot write) is link-only: unknown never self-installs.
//!
//! AppImage evidence. The bundle marker (`tauri::utils::platform::bundle_type`)
//! is patched into the binary at bundle time, but Tauri trusts the `APPIMAGE`
//! variable with only a warning, and the updater rewrites exactly the file that
//! variable names. So the in-app mode also needs the AppImage runtime's own
//! evidence: `APPIMAGE` names an absolute regular file (not a symlink) outside
//! the image's mount, `APPDIR` is an absolute folder that holds the running
//! program, and the image file and its folder are writable by this user.
//!
//! Callers: update_state.rs (`UpdateService::new`, the install refusal).
//! Deps: std, tauri (bundle marker), libc (Unix access check).

use std::ffi::OsStr;
use std::path::Path;

/// Whether this installation can update itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallMode {
    /// Download, verify and install in the app (Windows, macOS, Linux AppImage).
    InApp,
    /// Tell about the new version and link to the release page; never download.
    LinkOnly,
}

impl InstallMode {
    /// Wire form in the update snapshot (`mode`).
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            InstallMode::InApp => "in_app",
            InstallMode::LinkOnly => "link_only",
        }
    }
}

/// What the Linux rule reads, gathered once so the rule itself is testable.
pub(crate) struct LinuxEvidence<'a> {
    /// The bundle marker spelled as its `Display` (`appimage`, `deb`, `rpm`), or
    /// `None` for an unbundled binary.
    pub(crate) bundle: Option<&'a str>,
    /// `APPIMAGE`: the image file the AppImage runtime started from.
    pub(crate) appimage: Option<&'a OsStr>,
    /// `APPDIR`: where the runtime mounted (or extracted) the image.
    pub(crate) appdir: Option<&'a OsStr>,
    /// The running program (`std::env::current_exe`).
    pub(crate) exe: Option<&'a Path>,
}

/// The Linux rule (see the module comment). Fails safe: every missing or odd
/// piece of evidence gives [`InstallMode::LinkOnly`].
pub(crate) fn linux_install_mode(evidence: &LinuxEvidence<'_>) -> InstallMode {
    if evidence.bundle != Some("appimage") {
        return InstallMode::LinkOnly;
    }
    if appimage_can_replace_itself(evidence) {
        InstallMode::InApp
    } else {
        InstallMode::LinkOnly
    }
}

fn appimage_can_replace_itself(evidence: &LinuxEvidence<'_>) -> bool {
    let (Some(image), Some(appdir), Some(exe)) = (evidence.appimage, evidence.appdir, evidence.exe)
    else {
        return false;
    };
    let (image, appdir) = (Path::new(image), Path::new(appdir));
    if !image.is_absolute() || !appdir.is_absolute() {
        return false;
    }
    // The updater writes to exactly this path: it must be a plain file. A
    // symlink would make the install replace the link, not the image.
    match std::fs::symlink_metadata(image) {
        Ok(meta) if meta.file_type().is_file() => {}
        _ => return false,
    }
    let (Ok(mount), Ok(exe), Ok(image_real)) = (
        std::fs::canonicalize(appdir),
        std::fs::canonicalize(exe),
        std::fs::canonicalize(image),
    ) else {
        return false;
    };
    // The running program comes from the image's mount, and the image file is
    // not itself inside that mount (a mounted file cannot replace its mount).
    if mount == Path::new("/") || !exe.starts_with(&mount) || image_real.starts_with(&mount) {
        return false;
    }
    // The install renames the image into a backup and writes the new one in
    // its place: both need the user's write access.
    let Some(folder) = image.parent() else {
        return false;
    };
    writable(image) && writable(folder)
}

#[cfg(unix)]
fn writable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c_path` is a valid NUL-terminated string that lives for the call;
    // `access` only reads it.
    unsafe { libc::access(c_path.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(not(unix))]
fn writable(_path: &Path) -> bool {
    false
}

/// This process's install mode. Windows and macOS keep their in-app updater
/// unchanged; Linux applies [`linux_install_mode`] to the live evidence.
pub(crate) fn detect() -> InstallMode {
    if !cfg!(target_os = "linux") {
        return InstallMode::InApp;
    }
    let bundle = tauri::utils::platform::bundle_type().map(|bundle| bundle.to_string());
    let appimage = std::env::var_os("APPIMAGE");
    let appdir = std::env::var_os("APPDIR");
    let exe = std::env::current_exe().ok();
    let mode = linux_install_mode(&LinuxEvidence {
        bundle: bundle.as_deref(),
        appimage: appimage.as_deref(),
        appdir: appdir.as_deref(),
        exe: exe.as_deref(),
    });
    eprintln!(
        "[shellx-cut] updater: install mode {} (bundle {})",
        mode.as_str(),
        bundle.as_deref().unwrap_or("none")
    );
    mode
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// A fresh folder with `Cut.AppImage` and a mount folder holding the
    /// running program, shaped like the AppImage runtime leaves them.
    struct Layout {
        root: PathBuf,
        image: PathBuf,
        mount: PathBuf,
        exe: PathBuf,
    }

    impl Layout {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("cut-install-mode-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let image = root.join("apps/Cut.AppImage");
            let mount = root.join(".mount_CutAbc");
            let exe = mount.join("usr/bin/shellx-cut");
            std::fs::create_dir_all(image.parent().unwrap()).unwrap();
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(&image, b"\x7fELF image").unwrap();
            std::fs::write(&exe, b"\x7fELF app").unwrap();
            Layout {
                root,
                image,
                mount,
                exe,
            }
        }

        fn mode(&self, bundle: Option<&str>) -> InstallMode {
            linux_install_mode(&LinuxEvidence {
                bundle,
                appimage: Some(self.image.as_os_str()),
                appdir: Some(self.mount.as_os_str()),
                exe: Some(&self.exe),
            })
        }
    }

    impl Drop for Layout {
        fn drop(&mut self) {
            let folder = self.image.parent().unwrap();
            let _ = std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755));
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_running_appimage_updates_in_the_app() {
        let layout = Layout::new("appimage");
        assert_eq!(layout.mode(Some("appimage")), InstallMode::InApp);
    }

    #[test]
    fn deb_rpm_and_unbundled_runs_never_install_themselves() {
        let layout = Layout::new("packages");
        // Even with a stray APPIMAGE/APPDIR in the environment.
        for bundle in [Some("deb"), Some("rpm"), None, Some("unknown")] {
            assert_eq!(layout.mode(bundle), InstallMode::LinkOnly, "{bundle:?}");
        }
    }

    #[test]
    fn an_appimage_without_the_runtime_evidence_is_link_only() {
        let layout = Layout::new("evidence");
        let image = layout.image.as_os_str();
        let mount = layout.mount.as_os_str();
        let exe = layout.exe.as_path();
        let outside = layout.root.join("apps");
        let cases: [(Option<&OsStr>, Option<&OsStr>, Option<&Path>); 6] = [
            (None, Some(mount), Some(exe)),
            (Some(image), None, Some(exe)),
            (Some(image), Some(mount), None),
            (Some(OsStr::new("Cut.AppImage")), Some(mount), Some(exe)),
            // The program does not run from the mount the variables name.
            (Some(image), Some(outside.as_os_str()), Some(exe)),
            // The image file is missing.
            (
                Some(OsStr::new("/nonexistent/Cut.AppImage")),
                Some(mount),
                Some(exe),
            ),
        ];
        for (appimage, appdir, exe) in cases {
            let mode = linux_install_mode(&LinuxEvidence {
                bundle: Some("appimage"),
                appimage,
                appdir,
                exe,
            });
            assert_eq!(
                mode,
                InstallMode::LinkOnly,
                "{appimage:?} {appdir:?} {exe:?}"
            );
        }
    }

    #[test]
    fn a_symlinked_image_is_link_only() {
        let layout = Layout::new("symlink");
        let link = layout.root.join("apps/link.AppImage");
        std::os::unix::fs::symlink(&layout.image, &link).unwrap();
        let mode = linux_install_mode(&LinuxEvidence {
            bundle: Some("appimage"),
            appimage: Some(link.as_os_str()),
            appdir: Some(layout.mount.as_os_str()),
            exe: Some(&layout.exe),
        });
        assert_eq!(mode, InstallMode::LinkOnly);
    }

    #[test]
    fn an_image_the_user_cannot_replace_is_link_only() {
        // Root ignores permission bits; the case only means something for a user.
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let layout = Layout::new("readonly");
        let folder = layout.image.parent().unwrap();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert_eq!(layout.mode(Some("appimage")), InstallMode::LinkOnly);
    }

    #[test]
    fn the_snapshot_spells_the_modes() {
        assert_eq!(InstallMode::InApp.as_str(), "in_app");
        assert_eq!(InstallMode::LinkOnly.as_str(), "link_only");
    }
}
