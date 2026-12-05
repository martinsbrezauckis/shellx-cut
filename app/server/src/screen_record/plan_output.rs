//! Immutable default plan publication for an auto-edit request.
//! The caller finishes scene and Studio projections before publishing.

use cut_core::{error_codes, CutError};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub(super) struct PlanStage<'a> {
    path: PathBuf,
    cache: PathBuf,
    capture_id: Option<&'a str>,
}

/// Only a direct child of the capture cache can supply a capture ID.
pub(super) fn capture_id_for_plan<'a>(cache: &Path, capture_dir: &'a Path) -> Option<&'a str> {
    let capture_dir_without_prefix = super::strip_verbatim_prefix(capture_dir);
    let cache = super::strip_verbatim_prefix(cache);
    if capture_dir_without_prefix.parent()? != cache {
        return None;
    }
    let id = capture_dir.file_name()?.to_str()?;
    super::recovery::validate_capture_id(id).ok().map(|()| id)
}

impl<'a> PlanStage<'a> {
    pub(super) fn new(cache: &Path, capture_id: Option<&'a str>) -> Result<Self, CutError> {
        let temporary = tempfile::Builder::new()
            .prefix(".autoedit-")
            .suffix(".plan.json")
            .tempfile_in(cache)
            .map_err(|error| {
                plan_file_error(
                    capture_id,
                    error,
                    "The temporary recording plan could not be created.",
                )
            })?;
        let (file, path) = temporary.keep().map_err(|error| {
            plan_file_error(
                capture_id,
                error.error,
                "The temporary recording plan could not be kept.",
            )
        })?;
        drop(file);
        Ok(Self {
            path,
            cache: cache.to_owned(),
            capture_id,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn publish(&self, track: &Path) -> Result<PathBuf, CutError> {
        self.publish_after_check(track, || {})
    }

    fn publish_after_check(
        &self,
        track: &Path,
        before_persist: impl FnOnce(),
    ) -> Result<PathBuf, CutError> {
        let bytes = std::fs::read(&self.path).map_err(|error| {
            plan_file_error(
                self.capture_id,
                error,
                "The temporary recording plan could not be read.",
            )
        })?;
        let mut digest = Sha256::new();
        let identity = track.as_os_str().as_encoded_bytes();
        digest.update((identity.len() as u64).to_le_bytes());
        digest.update(identity);
        digest.update(&bytes);
        let path = self
            .cache
            .join(format!("plan-{:x}.json", digest.finalize()));
        // Apply the project-cache and plain-leaf guard before publication. The
        // exclusive persist below remains authoritative if a rival appears.
        let _ = super::cache_output::cache_hit(&path)?;
        before_persist();
        let staged = tempfile::TempPath::try_from_path(self.path.clone()).map_err(|error| {
            plan_file_error(
                self.capture_id,
                error,
                "The temporary recording plan could not be found.",
            )
        })?;
        match staged.persist_noclobber(&path) {
            Ok(()) => Ok(path),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                // A concurrent producer or imported entry won. Only a guarded,
                // byte-identical regular file may satisfy this request.
                let _ = super::cache_output::cache_hit(&path)?;
                // Read no more than the new plan's length: a larger file differs.
                let existing = cut_core::store::read_bounded_cache(&path, bytes.len() as u64);
                if matches!(existing, cut_core::store::BoundedCacheRead::Bytes(ref existing) if *existing == bytes)
                {
                    Ok(path)
                } else {
                    Err(CutError::new(
                        error_codes::IO,
                        "recorder plan cache identity is occupied",
                        "Existing plan bytes differ from the new recording plan.",
                    ).with_suggested_action("Report this message and the recording ID to support before trying the recording edit again."))
                }
            }
            Err(error) => {
                log_plan_file_error(self.capture_id, error.error.kind());
                Err(CutError::new(
                    error_codes::IO,
                    "could not publish recorder plan",
                    "The recording information could not be saved.",
                ).with_suggested_action("Check access and free space in the project folder, then try the recording edit again."))
            }
        }
    }
}

fn log_plan_file_error(capture_id: Option<&str>, kind: std::io::ErrorKind) {
    if let Some(capture_id) = capture_id {
        tracing::warn!(capture_id = %capture_id, io_kind = ?kind, "could not access a recording plan file");
    }
}

fn plan_file_error(
    capture_id: Option<&str>,
    error: std::io::Error,
    cause: &'static str,
) -> CutError {
    let kind = error.kind();
    log_plan_file_error(capture_id, kind);
    let action = match kind {
        std::io::ErrorKind::NotFound => "Check that the folder exists, then try again.",
        std::io::ErrorKind::PermissionDenied => "Choose a folder you can write to, then try again.",
        std::io::ErrorKind::StorageFull => "Free disk space, then try again.",
        _ => "Try again; report the failure if it continues.",
    };
    CutError::new(error_codes::IO, "File operation failed", cause).with_suggested_action(action)
}

impl Drop for PlanStage<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[cfg(windows)]
    fn hold_without_sharing(path: &std::path::Path) -> std::process::Child {
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        let mut child = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", r#"$f = [IO.File]::Open($env:CUT_TEST_LOCK, 'Open', 'Read', 'None'); [Console]::Out.WriteLine('READY'); [System.Threading.Thread]::Sleep(50); $f.Dispose()"#])
            .env("CUT_TEST_LOCK", path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert_eq!(ready.trim(), "READY");
        child
    }

    #[cfg(windows)]
    #[test]
    fn windows_shared_plan_is_read_fifty_times() {
        let project = tempfile::tempdir().unwrap();
        let cache = super::super::screen_record_cache_dir(project.path()).unwrap();
        let track = project.path().join("capture/events.json");
        let stage = PlanStage::new(&cache, None).unwrap();
        super::super::cache_output::write(stage.path(), b"finished-plan").unwrap();
        let path = stage.publish(&track).unwrap();
        let mut wrong = 0;
        for _ in 0..50 {
            let stage = PlanStage::new(&cache, None).unwrap();
            super::super::cache_output::write(stage.path(), b"finished-plan").unwrap();
            let mut holder = None;
            let result = stage.publish_after_check(&track, || {
                holder = Some(hold_without_sharing(&path));
            });
            if let Err(error) = result {
                if wrong == 0 {
                    println!("first plan refusal: {error:?}");
                }
                wrong += 1;
            }
            assert!(holder.unwrap().wait().unwrap().success());
        }
        println!("plan wrong={wrong}/50");
        assert_eq!(wrong, 0);
    }

    #[test]
    fn simultaneous_identical_plans_publish_one_retained_leaf() {
        let project = tempfile::tempdir().unwrap();
        let cache = super::super::screen_record_cache_dir(project.path()).unwrap();
        let track = project.path().join("capture/events.json");
        let gate = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let stage = PlanStage::new(&cache, None).unwrap();
                super::super::cache_output::write(stage.path(), b"finished-plan").unwrap();
                let gate = gate.clone();
                let track = track.clone();
                std::thread::spawn(move || {
                    stage.publish_after_check(&track, || {
                        gate.wait();
                    })
                })
            })
            .collect();
        let first = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>();
        assert!(first.iter().all(Result::is_ok), "{first:?}");
        let paths: Vec<_> = first.into_iter().map(Result::unwrap).collect();
        assert_eq!(paths[0], paths[1]);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), b"finished-plan");
        assert_eq!(std::fs::read_dir(cache).unwrap().count(), 1);
    }

    /// A planted file at the plan's name is compared by length first and read
    /// no further than the new plan: a huge one is refused at once.
    #[test]
    fn a_larger_planted_plan_is_refused_without_reading_it_whole() {
        let project = tempfile::tempdir().unwrap();
        let cache = super::super::screen_record_cache_dir(project.path()).unwrap();
        let track = project.path().join("capture/events.json");
        let publish = || {
            let stage = PlanStage::new(&cache, None).unwrap();
            super::super::cache_output::write(stage.path(), b"finished-plan").unwrap();
            stage.publish(&track)
        };
        let path = publish().unwrap();
        let len = if cfg!(unix) {
            64 * 1024 * 1024 * 1024
        } else {
            1024 * 1024
        };
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(len)
            .unwrap();
        let started = std::time::Instant::now();
        let error = publish().unwrap_err();
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(error.message.contains("occupied"), "{error:?}");
        assert!(error.suggested_action.unwrap().contains("support"));
    }
}
