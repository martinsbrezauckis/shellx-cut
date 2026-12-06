//! Resolve the durable executable reported by `GET /api/agent`.
//!
//! On Linux AppImage installs, `cutd` runs from a temporary mount
//! (`/tmp/.mount_*`) whose path changes on every launch, while `<AppImage> mcp`
//! dispatches to the bundled `cutd mcp` proxy. Return the AppImage file path
//! only when the AppImage runtime's `APPIMAGE` and `APPDIR` variables validate
//! against the running executable; otherwise preserve `current_exe()` so
//! `.deb`/`.rpm`, Windows, and macOS responses remain byte-identical.

use std::ffi::OsStr;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResolvedAgentExecutable {
    pub command: String,
    pub is_appimage: bool,
}

pub(super) fn resolve() -> ResolvedAgentExecutable {
    let appimage = std::env::var_os("APPIMAGE");
    let appdir = std::env::var_os("APPDIR");
    let current_exe = std::env::current_exe().ok();
    resolve_for(
        cfg!(target_os = "linux"),
        appimage.as_deref(),
        appdir.as_deref(),
        current_exe.as_deref(),
    )
}

pub(super) fn resolve_for(
    is_linux: bool,
    appimage: Option<&OsStr>,
    appdir: Option<&OsStr>,
    current_exe: Option<&Path>,
) -> ResolvedAgentExecutable {
    if is_linux {
        if let Some(image) = validated_appimage_path(appimage, appdir, current_exe) {
            return ResolvedAgentExecutable {
                command: image,
                is_appimage: true,
            };
        }
    }
    ResolvedAgentExecutable {
        command: current_exe
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|| "cutd".to_string()),
        is_appimage: false,
    }
}

fn validated_appimage_path(
    appimage: Option<&OsStr>,
    appdir: Option<&OsStr>,
    current_exe: Option<&Path>,
) -> Option<String> {
    let (Some(image_os), Some(appdir_os), Some(exe)) = (appimage, appdir, current_exe) else {
        return None;
    };
    if image_os.is_empty() || appdir_os.is_empty() {
        return None;
    }
    let image_str = image_os.to_str()?;
    let image = Path::new(image_str);
    let appdir = Path::new(appdir_os);
    if !image.is_absolute() || !appdir.is_absolute() {
        return None;
    }
    // Accept only an existing regular file (not a symlink or directory).
    match std::fs::symlink_metadata(image) {
        Ok(meta) if meta.file_type().is_file() => {}
        _ => return None,
    }
    let (Ok(mount), Ok(exe_real), Ok(image_real)) = (
        std::fs::canonicalize(appdir),
        std::fs::canonicalize(exe),
        std::fs::canonicalize(image),
    ) else {
        return None;
    };
    // The running cutd must live inside the reported AppImage mount, and the
    // image file itself must sit outside that mount.
    if mount == Path::new("/") || !exe_real.starts_with(&mount) || image_real.starts_with(&mount) {
        return None;
    }
    Some(image_str.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Layout {
        _root: tempfile::TempDir,
        image: PathBuf,
        mount: PathBuf,
        mounted_exe: PathBuf,
        outside_exe: PathBuf,
        inside_image: PathBuf,
        outside_dir: PathBuf,
    }

    impl Layout {
        fn new() -> Self {
            let root = tempfile::tempdir().expect("tempdir");
            let apps = root.path().join("apps");
            let mount = root.path().join(".mount_CutUnit");
            let mounted_exe = mount.join("usr/bin/cutd");
            let outside_dir = root.path().join("usr/bin");
            let outside_exe = outside_dir.join("cutd");
            let image = apps.join("ShellX-Cut.AppImage");
            let inside_image = mount.join("ShellX-Cut.AppImage");
            std::fs::create_dir_all(&apps).unwrap();
            std::fs::create_dir_all(mounted_exe.parent().unwrap()).unwrap();
            std::fs::create_dir_all(&outside_dir).unwrap();
            std::fs::write(&image, b"appimage").unwrap();
            std::fs::write(&mounted_exe, b"cutd").unwrap();
            std::fs::write(&outside_exe, b"deb-cutd").unwrap();
            std::fs::write(&inside_image, b"inside").unwrap();
            Self {
                _root: root,
                image,
                mount,
                mounted_exe,
                outside_exe,
                inside_image,
                outside_dir,
            }
        }
    }

    #[test]
    fn valid_appimage_is_used_only_on_linux_and_invalid_inputs_fall_back() {
        let layout = Layout::new();
        let exe_str = layout.mounted_exe.to_string_lossy().into_owned();
        let image_str = layout.image.to_string_lossy().into_owned();

        assert_eq!(
            resolve_for(
                true,
                Some(layout.image.as_os_str()),
                Some(layout.mount.as_os_str()),
                Some(&layout.mounted_exe),
            ),
            ResolvedAgentExecutable {
                command: image_str,
                is_appimage: true,
            }
        );
        // Windows and macOS ignore APPIMAGE/APPDIR even if present and valid.
        assert_eq!(
            resolve_for(
                false,
                Some(layout.image.as_os_str()),
                Some(layout.mount.as_os_str()),
                Some(&layout.mounted_exe),
            ),
            ResolvedAgentExecutable {
                command: exe_str.clone(),
                is_appimage: false,
            }
        );

        let missing = layout.outside_dir.join("missing.AppImage");
        let cases: Vec<(Option<&OsStr>, Option<&OsStr>, Option<&Path>, String, &str)> = vec![
            (
                None,
                None,
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "both absent",
            ),
            (
                None,
                Some(layout.mount.as_os_str()),
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "APPIMAGE absent",
            ),
            (
                Some(layout.image.as_os_str()),
                None,
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "APPDIR absent",
            ),
            (
                Some(OsStr::new("")),
                Some(layout.mount.as_os_str()),
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "APPIMAGE empty",
            ),
            (
                Some(layout.image.as_os_str()),
                Some(OsStr::new("")),
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "APPDIR empty",
            ),
            (
                Some(OsStr::new("ShellX-Cut.AppImage")),
                Some(layout.mount.as_os_str()),
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "APPIMAGE relative",
            ),
            (
                Some(layout.image.as_os_str()),
                Some(OsStr::new(".mount_CutUnit")),
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "APPDIR relative",
            ),
            (
                Some(missing.as_os_str()),
                Some(layout.mount.as_os_str()),
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "APPIMAGE missing",
            ),
            (
                Some(layout.outside_dir.as_os_str()),
                Some(layout.mount.as_os_str()),
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "APPIMAGE is directory",
            ),
            (
                Some(layout.image.as_os_str()),
                Some(OsStr::new("/")),
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "APPDIR is root",
            ),
            (
                Some(layout.image.as_os_str()),
                Some(layout.mount.as_os_str()),
                Some(&layout.outside_exe),
                layout.outside_exe.to_string_lossy().into_owned(),
                "deb/rpm exe outside APPDIR",
            ),
            (
                Some(layout.inside_image.as_os_str()),
                Some(layout.mount.as_os_str()),
                Some(&layout.mounted_exe),
                exe_str.clone(),
                "APPIMAGE inside APPDIR",
            ),
            (
                Some(layout.image.as_os_str()),
                Some(layout.mount.as_os_str()),
                None,
                "cutd".to_string(),
                "missing current_exe",
            ),
        ];
        for (appimage, appdir, exe, expected, label) in cases {
            assert_eq!(
                resolve_for(true, appimage, appdir, exe),
                ResolvedAgentExecutable {
                    command: expected,
                    is_appimage: false,
                },
                "case: {label}"
            );
        }

        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let symlink_image = layout.outside_dir.join("link.AppImage");
            std::os::unix::fs::symlink(&layout.image, &symlink_image).unwrap();
            assert_eq!(
                resolve_for(
                    true,
                    Some(symlink_image.as_os_str()),
                    Some(layout.mount.as_os_str()),
                    Some(&layout.mounted_exe),
                ),
                ResolvedAgentExecutable {
                    command: exe_str.clone(),
                    is_appimage: false,
                },
                "APPIMAGE symlink"
            );
            let bad_utf8 = OsStr::from_bytes(b"/tmp/\xff.AppImage");
            assert_eq!(
                resolve_for(
                    true,
                    Some(bad_utf8),
                    Some(layout.mount.as_os_str()),
                    Some(&layout.mounted_exe),
                ),
                ResolvedAgentExecutable {
                    command: exe_str,
                    is_appimage: false,
                },
                "APPIMAGE non-utf8"
            );
        }
    }
}
