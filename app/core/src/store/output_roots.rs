//! Admission for generated project directories.

use crate::error::{codes, CutError};
use std::path::Path;

pub(super) fn validate_internal_output_roots(dir: &Path) -> Result<(), CutError> {
    // These names belong to Cut's generated project state, not the user's
    // selected media source paths. Check parents too, before create_dir_all can
    // follow a linked parent while opening an untrusted project.
    // `exports` is deliberately not here: a person may link a project's export folder to another
    // drive; export publication checks that folder itself (own links followed, others refused).
    const ROOTS: &[&str] = &[
        "receipts",
        "dub",
        "request-receipts",
        "proxies",
        "proxies/preview-cache",
        "filmstrip",
        "frames",
        "embeddings",
        "indexes",
        "previews",
        ".cache",
        ".cache/segrender",
        "cache",
        "cache/matte",
        "cache/mask",
        "cache/gwindow",
        "cache/screen_record",
        "cache/screen_record/renders",
        "cache/gen",
        "cache/gen/runs",
        "stab",
        "assets",
        "assets/generated",
        "assets/placeholders",
        "titles",
        ".scratch",
        ".scratch/judge",
        "chat",
    ];
    validate_roots(dir, ROOTS)?;
    validate_job_output_roots(dir)
}

/// Preflight both job directories before any recovery side effect. Missing
/// directories are permitted; existing entries must be plain directories.
pub fn validate_job_output_roots(dir: &Path) -> Result<(), CutError> {
    validate_roots(dir, &["jobs", "jobs/quarantine"])
}

/// Request response roots may be absent; any existing entry must be a plain
/// directory before a request lookup or publication uses it as authority.
pub fn validate_request_receipt_output_root(dir: &Path) -> Result<(), CutError> {
    validate_roots(dir, &["request-receipts"])
}

fn validate_roots(dir: &Path, roots: &[&str]) -> Result<(), CutError> {
    for relative in roots {
        let path = dir.join(relative);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        // Only a name-surrogate reparse point (symbolic link, junction) names
        // another entry; cloud placeholders and other reparse points do not.
        let reparse = crate::reparse::names_another_entry(&metadata);
        if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() || reparse {
            return Err(CutError::new(
                codes::INVALID_ARGS,
                "A project folder cannot be used",
                format!("{} is a link or is not a regular folder", path.display()),
            )
            .with_suggested_action(
                "Restore a regular local folder at the reported path, then reopen the project.",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_in_place_of_project_folder_suggests_recovery() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("jobs"), b"not a folder").unwrap();
        let error = validate_job_output_roots(dir.path()).unwrap_err();
        assert_eq!(
            error.suggested_action.as_deref(),
            Some("Restore a regular local folder at the reported path, then reopen the project.")
        );
    }
}
