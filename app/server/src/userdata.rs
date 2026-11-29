//! Role: resolves the per-user ShellX Cut INTERNAL state root (`~/.shellx-cut`) and
//! its sub-paths — the projects INDEX (`projects.json`) and the global asset LIBRARY
//! (`library/library.json` + `library/blobs/`). This is distinct from
//! `cut_media::toolpath` (which owns the ffmpeg / python TOOLS dir): that is
//! machinery, this is user DATA. User PROJECTS themselves stay in the visible
//! `default_projects_dir()` (dispatch.rs) — only the index + library live under the
//! dotdir, so a project's physical location is irrelevant to reopening it.
//!
//! Cross-platform: `~` resolves via `USERPROFILE` on Windows, `HOME` elsewhere.
//! Every helper returns `None` when no home var is set; callers degrade gracefully
//! (the index / library features simply no-op rather than crash a headless run).
//!
//! Callers: projects_index.rs and library.rs. Dependencies: standard library only.

use std::path::{Path, PathBuf};

/// `~/.shellx-cut` — the internal app-state root (projects index + asset library).
/// `None` when no home directory env var is set.
///
/// `SHELLX_CUT_HOME` overrides the whole root: portable installs, CI, and test
/// isolation. Under `cfg(test)` the root additionally defaults to a per-process
/// temp dir so tests never append temporary projects to real user state.
pub fn shellx_cut_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SHELLX_CUT_HOME").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    #[cfg(test)]
    {
        Some(test_home())
    }
    #[cfg(not(test))]
    {
        let home = if cfg!(windows) {
            std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
        } else {
            std::env::var_os("HOME")
        };
        home.filter(|h| !h.is_empty())
            .map(|h| PathBuf::from(h).join(".shellx-cut"))
    }
}

#[path = "private_state_home.rs"]
mod private_state_home;
pub(crate) use private_state_home::create_private_state_home_at;
#[cfg(unix)]
pub(crate) use private_state_home::secure_existing_state_home_with;

/// Whether an existing source resolves inside Cut's own per-user state root.
/// An unreadable existing root is indeterminate and callers must fail closed.
pub fn state_home_contains(source: &Path) -> Result<bool, &'static str> {
    let Some(home) = shellx_cut_home() else {
        return Ok(false);
    };
    let root = match home.canonicalize() {
        Ok(root) => root,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err("Cut's data folder could not be checked"),
    };
    let candidate = source
        .canonicalize()
        .map_err(|_| "the source file location could not be checked")?;
    #[cfg(windows)]
    {
        fn normalized(path: &Path) -> Option<String> {
            let mut text = path.to_str()?.replace('/', "\\").to_lowercase();
            if let Some(rest) = text.strip_prefix("\\\\?\\unc\\") {
                text = format!("\\\\{rest}");
            } else if let Some(rest) = text.strip_prefix("\\\\?\\") {
                text = rest.to_owned();
            }
            Some(text.trim_end_matches('\\').to_owned())
        }
        let root = normalized(&root).ok_or("Cut's data folder name could not be checked")?;
        let candidate =
            normalized(&candidate).ok_or("the source file name could not be checked")?;
        Ok(candidate == root || candidate.starts_with(&format!("{root}\\")))
    }
    #[cfg(not(windows))]
    {
        Ok(candidate.starts_with(root))
    }
}

/// Process-global scratch app-state root for unit tests (crate-internal tests
/// compile with `cfg(test)`, so every `project.create` in the dispatch suite
/// lands here instead of the real registry). Keyed by pid so parallel test
/// binaries don't share state; left behind in the OS temp dir (temp cleaners
/// own it — deleting on drop would race the parallel test threads).
#[cfg(test)]
fn test_home() -> PathBuf {
    use std::sync::OnceLock;
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("shellx-cut-test-home-{}", std::process::id()));
        let _ = create_private_state_home_at(&d);
        d
    })
    .clone()
}

/// `~/.shellx-cut/projects.json` — the projects index file.
pub fn projects_index_path() -> Option<PathBuf> {
    shellx_cut_home().map(|h| h.join("projects.json"))
}

/// `~/.shellx-cut/microphone-preference.json` — the private app-local recorder
/// input preference. It stores only the selected native endpoint reference; UI
/// capability tokens are short-lived and are never persisted.
pub fn microphone_preference_path() -> Option<PathBuf> {
    shellx_cut_home().map(|h| h.join("microphone-preference.json"))
}

/// `~/.shellx-cut/export-folder.json` — the remembered export folder (an app-wide
/// preference). It lives in the state home like every other per-user state file,
/// so `SHELLX_CUT_HOME` (tests, a second instance, a portable install) moves it
/// with the rest and never touches the person's real setting.
pub fn export_folder_path() -> Option<PathBuf> {
    shellx_cut_home().map(|h| h.join("export-folder.json"))
}

/// `~/.shellx-cut/library` — the global asset library dir.
pub fn library_dir() -> Option<PathBuf> {
    shellx_cut_home().map(|h| h.join("library"))
}

/// `~/.shellx-cut/library/library.json` — the asset manifest.
pub fn library_manifest_path() -> Option<PathBuf> {
    library_dir().map(|d| d.join("library.json"))
}

/// `~/.shellx-cut/library/blobs` — content-addressed copies of opt-in library
/// assets (the "Copy into library (portable)" path).
pub fn library_blobs_dir() -> Option<PathBuf> {
    library_dir().map(|d| d.join("blobs"))
}

/// `~/.shellx-cut/library/posters` — cached single-frame poster / waveform
/// thumbnails for library items (see `http::serve_library_poster`). Path+mtime
/// keyed, so it is a pure derived cache (safe to delete; rebuilt on demand).
pub fn library_posters_dir() -> Option<PathBuf> {
    library_dir().map(|d| d.join("posters"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn existing_writable_state_home_is_repaired() {
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("cut-home");
        std::fs::create_dir(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o775)).unwrap();
        create_private_state_home_at(&home).unwrap();
        assert_eq!(
            std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn existing_state_home_readable_by_others_is_made_private() {
        for mode in [0o755, 0o750, 0o711, 0o701, 0o770] {
            let parent = tempfile::tempdir().unwrap();
            let home = parent.path().join("cut-home");
            std::fs::create_dir(&home).unwrap();
            std::fs::write(home.join("kept.json"), b"kept").unwrap();
            std::fs::set_permissions(&home, std::fs::Permissions::from_mode(mode)).unwrap();
            create_private_state_home_at(&home).unwrap();
            assert_eq!(
                std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
                0o700,
                "{mode:o}"
            );
            assert_eq!(std::fs::read(home.join("kept.json")).unwrap(), b"kept");
        }
    }

    #[test]
    fn a_readable_state_home_that_cannot_be_made_private_is_refused() {
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("cut-home");
        std::fs::create_dir(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
        let uid = unsafe { libc::geteuid() };
        assert_eq!(
            secure_existing_state_home_with(&home, uid, |_, _| Err(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied
            ))),
            Err("state home permissions cannot be set")
        );
        assert_eq!(
            secure_existing_state_home_with(&home, uid.wrapping_add(1), |_, _| panic!(
                "another user's folder was changed"
            )),
            Err("state home is shared with another user")
        );
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert_eq!(
            secure_existing_state_home_with(&home, uid, |_, _| panic!(
                "read-only folder was changed"
            )),
            Err("state home is read-only")
        );
        assert_eq!(
            std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
            0o555
        );
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            secure_existing_state_home_with(&home, uid, |_, _| panic!(
                "a private folder was changed"
            )),
            Ok(())
        );
    }

    #[test]
    fn private_and_invalid_existing_homes_are_untouched() {
        use std::os::unix::fs::symlink;
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        create_private_state_home_at(&home).unwrap();
        assert_eq!(
            std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let file = parent.path().join("file");
        std::fs::write(&file, b"keep").unwrap();
        assert!(create_private_state_home_at(&file).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"keep");
        let link = parent.path().join("link");
        symlink(&home, &link).unwrap();
        assert!(create_private_state_home_at(&link).is_err());
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn new_state_home_is_private_without_changing_its_parent() {
        let parent = tempfile::tempdir().unwrap();
        std::fs::set_permissions(parent.path(), std::fs::Permissions::from_mode(0o775)).unwrap();
        let home = parent.path().join("cut-home");
        create_private_state_home_at(&home).unwrap();
        assert_eq!(
            std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(parent.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o775
        );
    }
}
