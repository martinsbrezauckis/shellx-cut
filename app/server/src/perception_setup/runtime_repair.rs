//! Stage captions runtime replacements beside the live runtime. Keep the old
//! directory until the replacement has passed its imports and setup finishes.
use cut_core::{error_codes, CutError};
use fs2::FileExt;
use std::{
    fs,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};

const REPAIR_MARKER: &[u8] = b"shellx-cut/captions-repair/1\n";
const OWNERSHIP_MARKER: &[u8] = b"shellx-cut/captions-runtime/1\n";

pub(super) fn mark_created(runtime: &Path) -> Result<(), CutError> {
    let mut marker = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(runtime.join(".shellx-cut-owned"))
        .map_err(|e| problem("mark the new captions tools", e))?;
    marker
        .write_all(OWNERSHIP_MARKER)
        .map_err(|e| problem("mark the new captions tools", e))
}

#[derive(Debug)]
pub(super) struct RuntimeRepair {
    _lock: File,
    _global_lock: Option<File>,
    scratch: tempfile::TempDir,
    live: PathBuf,
    backup: PathBuf,
    marker: PathBuf,
    swapped: bool,
    had_old: bool,
}

fn rename_step(from: &Path, to: &Path, step: &str) -> std::io::Result<()> {
    #[cfg(test)]
    if std::env::var("SHELLX_CUT_TEST_RENAME_FAILURE").is_ok_and(|mode| {
        (mode == "begin" && step == "begin_restore")
            || (mode == "swap" && matches!(step, "swap_publish" | "swap_restore"))
            || (mode == "rollback" && step == "rollback_restore")
            || (mode == "save" && step == "swap_save")
            || (mode == "cleanup" && step == "commit_cleanup")
    }) {
        return Err(std::io::Error::other(format!(
            "injected rename failure: {step}"
        )));
    }
    let _ = step;
    fs::rename(from, to)
}

const RESTORE_FAILED: &str = "captions_restore_failed";
const SAVE_FAILED: &str = "captions_save_failed";

thread_local! {
    static PANIC_RECOVERY: std::cell::RefCell<Option<CutError>> = const { std::cell::RefCell::new(None) };
}

/// Catch the worker panic only after its guards have attempted restoration.
pub(crate) fn report_recovery_on_panic<T>(
    f: impl FnOnce() -> Result<T, CutError>,
) -> Result<T, CutError> {
    PANIC_RECOVERY.with(|slot| *slot.borrow_mut() = None);
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    let recovery = PANIC_RECOVERY.with(|slot| slot.borrow_mut().take());
    match outcome {
        Ok(result) => result,
        Err(payload) => match recovery {
            Some(error) => Err(error),
            None => std::panic::resume_unwind(payload),
        },
    }
}

fn problem(action: &str, error: impl std::fmt::Display) -> CutError {
    CutError::new(
        error_codes::IO,
        "Could not repair the captions tools.",
        format!("{action}: {error}"),
    )
    .with_suggested_action("Check the captions folder permissions and try Install captions again.")
}

fn recovery_problem(backup: &Path, action: &str, error: impl std::fmt::Display) -> CutError {
    let exists = backup.symlink_metadata().is_ok();
    let message = if exists {
        format!(
            "The previous captions tools are at {} and could not be put back.",
            backup.display()
        )
    } else {
        format!(
            "The previous captions tools could not be found at {} or put back.",
            backup.display()
        )
    };
    let suggested_action = recovery_action(backup, exists);
    CutError::new(RESTORE_FAILED, message, format!("{action}: {error}"))
        .with_suggested_action(suggested_action)
}

fn recovery_action(backup: &Path, exists: bool) -> String {
    let live = backup.with_extension("");
    let step = if exists {
        "First rename"
    } else {
        "First, if it exists, rename"
    };
    format!("{step} {} to {} (move the current folder aside first if needed). If that is not possible, choose Install captions again.", backup.display(), live.display())
}

fn previous_imports(live: &Path) -> bool {
    super::runtime_capabilities::probe_after_rollback(&super::venv_python_path(live))
}

pub(super) fn describe_rollback(mut error: CutError, verified: bool) -> CutError {
    if verified {
        error
            .message
            .push_str(" Existing captions tools were kept.");
    }
    error
}

pub(crate) fn recovery_is_live(error: &CutError) -> bool {
    error.code == SAVE_FAILED
}

pub(crate) fn is_restore_failure(error: &CutError) -> bool {
    error.code == RESTORE_FAILED || error.code == SAVE_FAILED
}

fn refuse_link(path: &Path) -> Result<(), CutError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(CutError::new(
            error_codes::SIDECAR,
            format!("The captions folder {} is a link. Cut did not change it.", path.display()),
            "A linked runtime or recovery folder is not a Cut-owned runtime directory.",
        ).with_suggested_action("Remove the link only if you are sure it is safe, or choose a different captions Python, then try again.")),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(problem("check captions folder", error)),
    }
}

/// Only the app-data default can be repaired. A selected external interpreter,
/// including a venv, is person-owned even if it has a pyvenv.cfg.
pub(super) fn target_for(python: Option<&Path>, default: &Path) -> Result<PathBuf, CutError> {
    let Some(python) = python else {
        refuse_link(default)?;
        return Ok(default.to_path_buf());
    };
    if python == super::venv_python_path(default) {
        refuse_link(default)?;
        return Ok(default.to_path_buf());
    }
    let configured = std::env::var_os(cut_perception::sidecar::ENV_PYTHON)
        .is_some_and(|value| Path::new(&value) == python);
    let (message, action) = if configured {
        ("Cut is set to use a Python chosen outside Cut (the SHELLX_CUT_PYTHON setting), and that Python cannot run captions. Cut did not change it.",
         "Fix that Python, or remove the SHELLX_CUT_PYTHON setting so Cut can install its own, then choose Install captions again.")
    } else {
        (
            "The selected Python cannot run captions. Cut did not change it.",
            "Fix that Python, then choose Install captions again.",
        )
    };
    Err(CutError::new(
        error_codes::SIDECAR,
        message,
        "The selected interpreter is outside the Cut-owned default runtime.",
    )
    .with_suggested_action(action))
}

impl RuntimeRepair {
    pub(super) fn needs_recovery(live: &Path) -> bool {
        let Some(name) = live.file_name() else {
            return false;
        };
        let mut marker = name.to_os_string();
        marker.push(".captions-repair-active");
        live.parent()
            .is_some_and(|parent| parent.join(marker).symlink_metadata().is_ok())
    }

    pub(super) fn hold_global_lock(&mut self, lock: Option<File>) {
        self._global_lock = lock;
    }

    pub(super) fn lock_only(live: &Path) -> Result<File, CutError> {
        let base = live.parent().ok_or_else(|| {
            problem(
                "find captions folder",
                "the selected runtime has no parent folder",
            )
        })?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(base.join(".captions-setup.lock"))
            .map_err(|e| problem("open setup lock", e))?;
        lock.try_lock_exclusive()
            .map_err(|e| problem("another captions setup is running", e))?;
        Ok(lock)
    }

    pub(super) fn begin(live: &Path) -> Result<Self, CutError> {
        refuse_link(live)?;
        let base = live.parent().ok_or_else(|| {
            problem(
                "find captions folder",
                "the selected runtime has no parent folder",
            )
        })?;
        let name = live
            .file_name()
            .ok_or_else(|| problem("find captions folder", "the selected runtime has no name"))?;
        let mut backup_name = name.to_os_string();
        backup_name.push(".previous");
        let mut marker_name = name.to_os_string();
        marker_name.push(".captions-repair-active");
        let lock = Self::lock_only(live)?;
        let scratch = tempfile::Builder::new()
            .prefix(".captions-repair-")
            .tempdir_in(base)
            .map_err(|e| problem("create repair folder", e))?;
        let live = live.to_path_buf();
        let backup = base.join(backup_name);
        let marker = base.join(marker_name);
        refuse_link(&backup)?;
        // Only recover a backup this installer marked. Never consume or delete
        // an unrelated user folder that happens to have the same name.
        let marker_owned = marker.symlink_metadata().is_ok_and(|m| m.is_file())
            && fs::read(&marker).is_ok_and(|contents| contents == REPAIR_MARKER);
        if backup.symlink_metadata().is_ok() {
            if !marker_owned {
                return Err(problem(
                    "previous captions folder already exists",
                    "both folders were preserved",
                ));
            }
            let interrupted = scratch.path().with_extension("interrupted");
            let had_live = live.symlink_metadata().is_ok();
            if had_live {
                fs::rename(&live, &interrupted)
                    .map_err(|e| recovery_problem(&backup, "move interrupted replacement", e))?;
            }
            rename_step(&backup, &live, "begin_restore")
                .map_err(|e| recovery_problem(&backup, "restore previous captions tools", e))?;
            let _verified = previous_imports(&live);
            if had_live {
                let _ = fs::remove_dir_all(interrupted);
            }
        }
        if marker.symlink_metadata().is_ok() {
            if !marker_owned {
                return Err(problem(
                    "captions repair marker already exists",
                    "the file was preserved",
                ));
            }
            fs::remove_file(&marker).map_err(|e| problem("clear repair marker", e))?;
        }
        Ok(Self {
            _lock: lock,
            _global_lock: None,
            scratch,
            live,
            backup,
            marker,
            swapped: false,
            had_old: false,
        })
    }

    pub(super) fn stage(&self) -> PathBuf {
        self.scratch.path().join("new-venv")
    }

    pub(super) fn swap(&mut self) -> Result<(), CutError> {
        refuse_link(&self.live)?;
        if self.backup.symlink_metadata().is_ok() {
            return Err(problem(
                "save previous captions tools",
                "the backup path already exists and was preserved",
            ));
        }
        self.had_old = self.live.symlink_metadata().is_ok();
        if self.had_old {
            let mut marker = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&self.marker)
                .map_err(|e| problem("mark captions repair", e))?;
            if let Err(e) = marker.write_all(REPAIR_MARKER) {
                let _ = fs::remove_file(&self.marker);
                return Err(problem("write captions repair marker", e));
            }
            drop(marker);
            if let Err(e) = rename_step(&self.live, &self.backup, "swap_save") {
                let _ = fs::remove_file(&self.marker);
                let message = if self.live.exists() {
                    format!(
                        "The previous captions tools are at {} and could not be moved for repair.",
                        self.live.display()
                    )
                } else {
                    format!(
                        "The previous captions tools were expected at {}, but could not be found.",
                        self.live.display()
                    )
                };
                return Err(CutError::new(SAVE_FAILED, message, format!("save previous captions tools: {e}"))
                    .with_suggested_action("Leave the current captions folder in place if it exists, check its permissions, and choose Install captions again."));
            }
        }
        if let Err(e) = rename_step(&self.stage(), &self.live, "swap_publish") {
            let mut verified = false;
            if self.had_old {
                rename_step(&self.backup, &self.live, "swap_restore").map_err(|restore| {
                    recovery_problem(&self.backup, "restore previous captions tools", restore)
                })?;
                verified = previous_imports(&self.live);
                let _ = fs::remove_file(&self.marker);
            }
            return Err(describe_rollback(
                problem("publish replacement captions tools", e),
                verified,
            ));
        }
        self.swapped = true;
        Ok(())
    }

    /// Explicitly restore the previous runtime and re-probe it before reporting preservation.
    pub(super) fn rollback(&mut self) -> Result<bool, CutError> {
        if !self.swapped {
            return Ok(false);
        }
        let failed = self.scratch.path().with_extension("failed");
        if let Err(error) = fs::rename(&self.live, &failed) {
            self.swapped = false;
            return Err(if self.had_old {
                recovery_problem(&self.backup, "move replacement out of the way", error)
            } else {
                problem("move replacement out of the way", error)
            });
        }
        self.swapped = false;
        if !self.had_old {
            let _ = fs::remove_dir_all(&failed);
            return Ok(false);
        }
        rename_step(&self.backup, &self.live, "rollback_restore").map_err(|error| {
            recovery_problem(&self.backup, "restore previous captions tools", error)
        })?;
        let verified = previous_imports(&self.live);
        let _ = fs::remove_file(&self.marker);
        let _ = fs::remove_dir_all(&failed);
        Ok(verified)
    }

    /// Commit immediately before the terminal result, without an await.
    /// If cleanup fails, preserve the backup and return its recovery location.
    pub(super) fn commit(&mut self) -> Result<(), CutError> {
        self.swapped = false;
        if self.had_old {
            rename_step(&self.backup, &self.scratch.path().join("old-venv"), "commit_cleanup")
                .map_err(|error| {
                    let message = if self.backup.exists() {
                        format!("The previous captions tools are still at {} because the repair could not finish.", self.backup.display())
                    } else {
                        format!("The previous captions tools were expected at {}, but could not be found.", self.backup.display())
                    };
                    CutError::new(RESTORE_FAILED, message, format!("finish captions repair: {error}"))
                        .with_suggested_action(recovery_action(&self.backup, self.backup.exists()))
                })?;
            let _ = fs::remove_file(&self.marker);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_worker_panic_still_propagates() {
        let result = std::panic::catch_unwind(|| {
            report_recovery_on_panic::<()>(|| panic!("ordinary panic"))
        });
        assert!(result.is_err());
        assert_eq!(
            report_recovery_on_panic(|| Ok::<_, CutError>(7)).unwrap(),
            7
        );
    }

    #[test]
    fn recovery_action_names_both_paths_before_install() {
        let tmp = tempfile::tempdir().unwrap();
        let backup = tmp.path().join(".venv.previous");
        let live = tmp.path().join(".venv");
        fs::create_dir(&backup).unwrap();
        let error = recovery_problem(&backup, "restore", "injected");
        let action = error.suggested_action.unwrap();
        assert!(action.contains(&backup.display().to_string()), "{action}");
        assert!(
            action.contains(&format!(" to {}", live.display())),
            "{action}"
        );
        assert!(
            action.find("rename").unwrap() < action.find("Install captions").unwrap(),
            "{action}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn emergency_drop_reprobes_the_restored_interpreter() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let live = tmp.path().join(".venv");
        fs::create_dir_all(live.join("bin")).unwrap();
        let marker = tmp.path().join("probed");
        let python = live.join("bin/python");
        let script = format!("#!/bin/sh\nprintf probed > {marker:?}\n");
        fs::write(&python, script).unwrap();
        fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
        let mut repair = RuntimeRepair::begin(&live).unwrap();
        fs::create_dir(repair.stage()).unwrap();
        repair.swap().unwrap();
        drop(repair);
        assert_eq!(fs::read(&marker).unwrap(), b"probed");
        assert!(python.exists());
    }

    #[cfg(unix)]
    #[test]
    fn marked_linked_backup_is_never_consumed() {
        let tmp = tempfile::tempdir().unwrap();
        let live = tmp.path().join(".venv");
        let backup = tmp.path().join(".venv.previous");
        let outside = tmp.path().join("person-owned");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("marker"), b"person").unwrap();
        std::os::unix::fs::symlink(&outside, &backup).unwrap();
        let marker = tmp.path().join(".venv.captions-repair-active");
        fs::write(marker, REPAIR_MARKER).unwrap();
        let error = RuntimeRepair::begin(&live).unwrap_err();
        assert!(error.message.contains("link"));
        let metadata = fs::symlink_metadata(&backup).unwrap();
        assert!(metadata.file_type().is_symlink());
        assert_eq!(fs::read(outside.join("marker")).unwrap(), b"person");
        assert!(!live.exists());
    }

    // A concurrent fork in another test can retain our lock until exec. Run
    // immediate re-lock checks alone so drop closes the last file descriptor.
    #[cfg(unix)]
    fn ran_in_isolated_process(test: &str) -> bool {
        const CHILD: &str = "SHELLX_CUT_REPAIR_LOCK_CHILD";
        if std::env::var(CHILD).as_deref() == Ok(test) {
            return false;
        }
        let name = format!("perception_setup::runtime_repair::tests::{test}");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name])
            .env(CHILD, test)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "isolated {name} failed or did not run:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        true
    }

    #[test]
    fn external_repair_holds_the_appdata_lock_until_it_is_finished() {
        #[cfg(unix)]
        if ran_in_isolated_process("external_repair_holds_the_appdata_lock_until_it_is_finished") {
            return;
        }

        let base = tempfile::tempdir().unwrap();
        let appdata = base.path().join("appdata");
        let external = base.path().join("external");
        fs::create_dir(&appdata).unwrap();
        fs::create_dir(&external).unwrap();
        let default = appdata.join(".venv");
        let global = RuntimeRepair::lock_only(&default).unwrap();
        let mut repair = RuntimeRepair::begin(&external.join("selected-venv")).unwrap();
        repair.hold_global_lock(Some(global));
        assert!(RuntimeRepair::lock_only(&default).is_err());
        drop(repair);
        RuntimeRepair::lock_only(&default).expect("repair should release its appdata lock");
    }

    #[test]
    fn recovery_markers_are_specific_to_each_runtime() {
        #[cfg(unix)]
        if ran_in_isolated_process("recovery_markers_are_specific_to_each_runtime") {
            return;
        }

        let base = tempfile::tempdir().unwrap();
        let a = base.path().join("a");
        let b = base.path().join("b");
        fs::create_dir(base.path().join("a.previous")).unwrap();
        fs::write(base.path().join("a.previous/old"), b"old").unwrap();
        fs::write(base.path().join("a.captions-repair-active"), REPAIR_MARKER).unwrap();
        drop(RuntimeRepair::begin(&b).unwrap());
        assert!(base.path().join("a.captions-repair-active").is_file());
        drop(RuntimeRepair::begin(&a).unwrap());
        assert_eq!(fs::read(a.join("old")).unwrap(), b"old");
        assert!(!base.path().join("a.captions-repair-active").exists());
    }

    #[test]
    fn unknown_standalone_interpreter_is_never_replaced() {
        let base = tempfile::tempdir().unwrap();
        let outside = base.path().join("system-python");
        fs::write(&outside, b"person-owned").unwrap();
        let result = target_for(Some(&outside), &base.path().join(".venv"));
        let error = result.unwrap_err();
        assert!(error.message.contains("cannot run captions"));
        assert!(error.message.contains("did not change"));
        let action = error.suggested_action.as_deref().unwrap();
        assert!(action.contains("Fix that Python"));
        assert!(action.contains("Install captions"));
        assert_eq!(fs::read(outside).unwrap(), b"person-owned");
    }

    #[test]
    fn rollback_after_swap_preserves_previous_runtime() {
        let base = tempfile::tempdir().unwrap();
        let live = base.path().join(".venv");
        fs::create_dir(&live).unwrap();
        fs::write(live.join("marker"), b"old").unwrap();
        {
            let mut repair = RuntimeRepair::begin(&live).unwrap();
            fs::create_dir(repair.stage()).unwrap();
            fs::write(repair.stage().join("marker"), b"new").unwrap();
            repair.swap().unwrap();
            assert_eq!(fs::read(live.join("marker")).unwrap(), b"new");
        }
        assert_eq!(fs::read(live.join("marker")).unwrap(), b"old");
        assert!(!base.path().join(".venv.previous").exists());
    }

    #[test]
    fn unrelated_backup_is_never_overwritten_or_used_for_recovery() {
        let base = tempfile::tempdir().unwrap();
        let live = base.path().join(".venv");
        let backup = base.path().join(".venv.previous");
        fs::create_dir(&live).unwrap();
        fs::write(live.join("marker"), b"live").unwrap();
        fs::create_dir(&backup).unwrap();
        fs::write(backup.join("marker"), b"unrelated").unwrap();
        assert!(RuntimeRepair::begin(&live).is_err());
        assert_eq!(fs::read(live.join("marker")).unwrap(), b"live");
        assert_eq!(fs::read(backup.join("marker")).unwrap(), b"unrelated");
    }

    #[test]
    fn crash_recovery_restores_original_and_commit_publishes_replacement() {
        let base = tempfile::tempdir().unwrap();
        let live = base.path().join(".venv");
        let backup = base.path().join(".venv.previous");
        fs::create_dir(&live).unwrap();
        fs::write(live.join("marker"), b"interrupted").unwrap();
        fs::create_dir(&backup).unwrap();
        fs::write(backup.join("marker"), b"old").unwrap();
        fs::write(
            base.path().join(".venv.captions-repair-active"),
            REPAIR_MARKER,
        )
        .unwrap();
        let mut repair = RuntimeRepair::begin(&live).unwrap();
        assert_eq!(fs::read(live.join("marker")).unwrap(), b"old");
        fs::create_dir(repair.stage()).unwrap();
        fs::write(repair.stage().join("marker"), b"new").unwrap();
        repair.swap().unwrap();
        repair.commit().unwrap();
        drop(repair);
        assert_eq!(fs::read(live.join("marker")).unwrap(), b"new");
        assert!(!backup.exists());
    }
}

impl Drop for RuntimeRepair {
    fn drop(&mut self) {
        if !self.swapped {
            return;
        }
        // Emergency fallback only. Normal paths call rollback explicitly so
        // its outcome reaches the job; still probe after a fallback restore.
        if let Err(error) = self.rollback() {
            if std::thread::panicking() {
                PANIC_RECOVERY.with(|slot| *slot.borrow_mut() = Some(error.clone()));
            }
            eprintln!(
                "{} {}",
                error.message,
                error.suggested_action.unwrap_or_default()
            );
        }
    }
}
