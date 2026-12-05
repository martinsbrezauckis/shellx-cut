//! Private recorder cache publication; final leaves are never opened for writing.

use cut_core::{error_codes, CutError};
use std::io::Write;
use std::path::{Path, PathBuf};

fn checked_destination(path: &Path) -> Result<(), CutError> {
    let dir = path.parent().ok_or_else(|| unsafe_leaf("missing parent"))?;
    let root = if dir.parent().is_some_and(|p| p.ends_with("renders"))
        && dir
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        dir.parent()
            .and_then(Path::parent)
            .ok_or_else(|| unsafe_leaf("missing recorder cache"))?
    } else {
        dir
    };
    let project = root
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| unsafe_leaf("missing project"))?;
    let relative = dir
        .strip_prefix(project)
        .map_err(|_| unsafe_leaf("The recording work folder is outside the project."))?;
    if !root.ends_with("cache/screen_record")
        || crate::output_paths::ensure_plain_project_relative_dir(project, relative).map_err(
            |error| {
                let mut fixed =
                    unsafe_leaf("The recording work folder could not be opened safely.");
                fixed.code = error.code;
                fixed
            },
        )? != dir
    {
        return Err(unsafe_leaf("destination is outside cache/screen_record"));
    }
    plain_leaf(path)?;
    Ok(())
}

fn unsafe_leaf(cause: &str) -> CutError {
    CutError::new(
        error_codes::IO,
        "a recording work file cannot be used safely",
        cause,
    )
    .with_suggested_action(
        "Keep the project folder and report this message to support before trying again.",
    )
}

fn plain_leaf(path: &Path) -> Result<bool, CutError> {
    #[cfg(windows)]
    cut_core::store::plain_file_state_detailed(path).map_err(|_| {
        CutError::new(error_codes::IO, "a recording work file cannot be read", "The recording folder could not be accessed.")
            .with_suggested_action("Another program may be using this file. Wait a moment and try again; if it still cannot be read, keep the project folder and report this message to support.")
    })?;
    cut_core::matte_cache::plain_file_exists(path)
        .map_err(|_| unsafe_leaf("The recording work file could not be read safely."))
}

pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<(), CutError> {
    let stage = StagedOutput::new(path)?;
    stage.write(bytes)?;
    stage.publish()
}

pub(crate) fn cache_hit(path: &Path) -> Result<bool, CutError> {
    checked_destination(path)?;
    Ok(plain_leaf(path)?
        && std::fs::metadata(path)
            .map_err(|_| unsafe_leaf("The recording work file could not be inspected."))?
            .len()
            > 0)
}

pub(crate) struct StagedOutput {
    _directory: tempfile::TempDir,
    path: PathBuf,
    final_path: PathBuf,
}

impl StagedOutput {
    pub(crate) fn new(final_path: &Path) -> Result<Self, CutError> {
        checked_destination(final_path)?;
        let directory = tempfile::Builder::new()
            .prefix(".cut-recorder-")
            .tempdir_in(final_path.parent().unwrap())
            .map_err(|_| unsafe_leaf("The recording work folder could not be created."))?;
        let extension = final_path
            .extension()
            .and_then(|s| s.to_str())
            .ok_or_else(|| unsafe_leaf("missing output extension"))?;
        let path = directory.path().join(format!("output.{extension}"));
        Ok(Self {
            _directory: directory,
            path,
            final_path: final_path.to_owned(),
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn write(&self, bytes: &[u8]) -> Result<(), CutError> {
        cut_core::matte_cache::require_plain_directory(self._directory.path())
            .map_err(|_| unsafe_leaf("The recording work folder could not be opened safely."))?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.path)
            .map_err(|_| unsafe_leaf("The recording work file could not be created."))?;
        file.write_all(bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| unsafe_leaf("The recording work file could not be written."))?;
        Ok(())
    }

    pub(crate) fn validate(&self) -> Result<(), CutError> {
        checked_destination(&self.final_path)?;
        cut_core::matte_cache::require_plain_directory(self._directory.path())
            .map_err(|_| unsafe_leaf("The recording work folder could not be opened safely."))?;
        if !plain_leaf(&self.path)?
            || std::fs::metadata(&self.path)
                .map_err(|_| unsafe_leaf("The recording work file could not be inspected."))?
                .len()
                == 0
        {
            return Err(CutError::new(
                error_codes::IO,
                "the recording edit produced no usable video",
                "the finished work file is empty or is not a regular file",
            )
            .with_suggested_action(
                "Try the recording edit again; if it still fails, report this message to support.",
            ));
        }
        Ok(())
    }

    pub(crate) fn publish(self) -> Result<(), CutError> {
        self.validate()?;
        // This replaces a directory entry rather than opening/truncating the
        // old inode. Existing linked leaves are refused even before replacement.
        crate::output_paths::publish_output_atomic(&self.path, &self.final_path).map_err(|error| {
            let mut fixed = unsafe_leaf("The recording work file could not be saved.");
            fixed.code = error.code;
            fixed
        })
    }
}

/// Whether the bake at `path` may be reused: a safe, non-empty file that this
/// engine baked here and that is unchanged. Its name is a hash of the source
/// and plan, so a project from elsewhere can carry a file at exactly that name
/// with any picture; without the origin record (outside the project, see
/// `cut_media::cache_trust`) it is baked again.
pub(crate) fn reusable_bake(path: &Path) -> Result<bool, CutError> {
    Ok(cache_hit(path)? && cut_media::cache_trust::trusted(path))
}

pub(crate) fn bake_seed(
    final_path: &Path,
    bake: impl FnOnce(&Path) -> Result<(), CutError>,
) -> Result<PathBuf, CutError> {
    if reusable_bake(final_path)? {
        return Ok(final_path.to_owned());
    }
    let stage = StagedOutput::new(final_path)?;
    bake(stage.path())?;
    stage.publish()?;
    cut_media::cache_trust::remember(final_path);
    Ok(final_path.to_owned())
}

#[cfg(test)]
#[path = "cache_output_tests.rs"]
mod tests;
