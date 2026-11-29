//! Admit a project-named file before it can become a portable or shared copy.

use cut_core::{error_codes, CutError};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Basis {
    InsideProject,
    FullDigest,
    LocalLargeImport,
}

/// A canonical source whose provenance has been admitted. Callers still check
/// its current bytes before returning a plan or making a copy.
#[derive(Debug)]
pub(crate) struct Admission {
    pub(crate) canonical: PathBuf,
    recorded_path: String,
    recorded_hash: String,
    basis: Basis,
    retry_action: String,
}

impl Admission {
    pub(crate) fn full_digest(&self) -> Result<String, CutError> {
        full_file_digest_named(&self.canonical, &self.recorded_path)
    }

    pub(crate) fn verify_with_full_digest(&self, full_hex: &str) -> Result<(), CutError> {
        let matches = match self.basis {
            Basis::InsideProject => true,
            Basis::FullDigest => self.recorded_hash == format!("sha256:{full_hex}"),
            Basis::LocalLargeImport => cut_core::hash_file(&self.canonical)
                .is_ok_and(|current| current == self.recorded_hash),
        };
        if matches {
            Ok(())
        } else {
            Err(refused(
                &self.recorded_path,
                &format!(
                    "{} has changed since it was added to this project.",
                    file_name(&self.recorded_path)
                ),
                &format!(
                    "{} no longer matches the media added to this project, so it cannot be copied",
                    self.recorded_path
                ),
                &self.retry_action,
            ))
        }
    }
}

/// The complete digest used to check copied bytes, including the middle of a
/// large source. Sampled import identities are never used as copy digests.
pub(crate) fn full_file_digest(path: &Path) -> Result<String, CutError> {
    full_file_digest_named(path, &path.to_string_lossy())
}

fn full_file_digest_named(path: &Path, recorded_path: &str) -> Result<String, CutError> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| unreadable(path, recorded_path, &error.to_string()))?;
    let before = file
        .metadata()
        .map_err(|error| unreadable(path, recorded_path, &error.to_string()))?;
    if !before.is_file() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("{} is not a file.", file_name(recorded_path)),
            format!("{} is not a regular file", path.display()),
        )
        .with_suggested_action("Choose a media file, then try copying again."));
    }
    let digest = full_reader_digest(&mut file)
        .map_err(|error| unreadable(path, recorded_path, &error.cause))?;
    let after = file
        .metadata()
        .map_err(|error| unreadable(path, recorded_path, &error.to_string()))?;
    if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        return Err(CutError::new(
            error_codes::CONFLICT,
            format!(
                "{} changed while it was being checked.",
                file_name(recorded_path)
            ),
            format!("{} changed during the copy check", path.display()),
        )
        .with_suggested_action("Wait for the file to finish changing, then copy it again."));
    }
    Ok(digest)
}

fn unreadable(path: &Path, recorded_path: &str, reason: &str) -> CutError {
    CutError::new(
        error_codes::IO,
        format!("{} cannot be read.", file_name(recorded_path)),
        format!("{} could not be read: {reason}", path.display()),
    )
    .with_suggested_action("Check access to this file, then try again.")
}

pub(crate) fn full_reader_digest(reader: &mut impl Read) -> Result<String, CutError> {
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn file_name(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("This file")
}

fn refused(_path: &str, message: &str, cause: &str, action: &str) -> CutError {
    CutError::new(error_codes::CONFLICT, message, cause).with_suggested_action(action)
}

/// Canonical containment is the same boundary used by package recordings.
/// No size, digest, or media probe is read before a large outside source has
/// a valid local attestation for this exact canonical path and recorded value.
pub(crate) fn admit(
    project_dir: &Path,
    recorded_path: &str,
    recorded_hash: &str,
    retry_action: &str,
) -> Result<Admission, CutError> {
    let path = Path::new(recorded_path);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        project_dir.join(path)
    };
    let canonical = path.canonicalize().map_err(|error| {
        CutError::new(
            error_codes::NOT_FOUND,
            if error.kind() == std::io::ErrorKind::NotFound {
                format!("{} is not where it was.", file_name(recorded_path))
            } else {
                format!("{} cannot be read.", file_name(recorded_path))
            },
            format!("{recorded_path} could not be opened for copying"),
        )
        .with_suggested_action(format!(
            "Restore access to {recorded_path}, then try again. If it moved, relink it or add it to the project again."
        ))
    })?;
    match crate::userdata::state_home_contains(&canonical) {
        Ok(false) => {}
        Ok(true) => {
            return Err(refused(
                recorded_path,
                &format!(
                    "{} is in Cut's private data folder and cannot be copied.",
                    file_name(recorded_path)
                ),
                &format!("{recorded_path} is in Cut's private data folder"),
                retry_action,
            ));
        }
        Err(_) => {
            return Err(refused(
                recorded_path,
                &format!(
                    "{} cannot be checked for copying.",
                    file_name(recorded_path)
                ),
                &format!("{recorded_path} could not be checked for copying"),
                retry_action,
            ));
        }
    }
    let project_root = project_dir.canonicalize().map_err(|_| {
        refused(
            recorded_path,
            "The project folder could not be checked",
            &format!("{recorded_path} could not be checked against this project folder"),
            retry_action,
        )
    })?;
    let basis = if canonical.starts_with(&project_root) {
        Basis::InsideProject
    } else if cut_core::store::is_exact_sha256(recorded_hash) {
        Basis::FullDigest
    } else if !cut_core::store::is_usable_asset_hash(recorded_hash) {
        return Err(refused(
            recorded_path,
            &format!(
                "{} has no import record that can be checked.",
                file_name(recorded_path)
            ),
            &format!(
                "{recorded_path} has no import record that can be checked, so it cannot be copied"
            ),
            retry_action,
        ));
    } else {
        use crate::source_attestation::AttestationState;
        match crate::source_attestation::check(project_dir, &canonical, recorded_hash) {
            AttestationState::Verified => Basis::LocalLargeImport,
            AttestationState::KeyUnavailable => {
                return Err(refused(
                    recorded_path,
                    &format!("{} cannot be checked for copying.", file_name(recorded_path)),
                    &format!(
                        "{recorded_path} is a large file outside this project, and Cut's own data folder cannot be used to check when it was added"
                    ),
                    "Make Cut's own data folder writable and repair its key if needed, then relink this file or add it again before copying.",
                ));
            }
            AttestationState::DamagedStore => {
                return Err(refused(
                    recorded_path,
                    &format!("The copy approval for {} is damaged.", file_name(recorded_path)),
                    &format!(
                        "{recorded_path} is a large file outside this project, and its earlier approval cannot be checked"
                    ),
                    "Move the damaged copy approval file out of this project, then relink the file and try copying again.",
                ));
            }
            AttestationState::UnverifiablePath => {
                return Err(refused(
                    recorded_path,
                    &format!("The location of {} cannot be checked.", file_name(recorded_path)),
                    &format!("{recorded_path} has a location Cut cannot use to check its earlier approval"),
                    "Move the file to a plainly named folder, then relink it and try copying again.",
                ));
            }
            AttestationState::Missing => {
                return Err(refused(
                    recorded_path,
                    &format!("Cut cannot confirm {} was added on this computer.", file_name(recorded_path)),
                    &format!(
                        "{recorded_path} is a large file outside this project with no import or relink approval Cut can check on this computer, so it cannot be copied"
                    ),
                    retry_action,
                ));
            }
        }
    };
    Ok(Admission {
        canonical,
        recorded_path: recorded_path.to_owned(),
        recorded_hash: recorded_hash.to_owned(),
        basis,
        retry_action: retry_action.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_source_names_the_recorded_file() {
        let admission = Admission {
            canonical: PathBuf::from("/tmp/clip.mp4"),
            recorded_path: "/somewhere/clip.mp4".into(),
            recorded_hash: format!("sha256:{}", "a".repeat(64)),
            basis: Basis::FullDigest,
            retry_action: "Relink it.".into(),
        };
        let error = admission
            .verify_with_full_digest(&"b".repeat(64))
            .unwrap_err();
        assert!(error.message.contains("clip.mp4"), "{error:?}");
    }

    #[test]
    fn unreadable_admitted_source_names_the_recorded_alias() {
        let root = tempfile::tempdir().unwrap();
        let admission = Admission {
            canonical: root.path().join("target.mp4"),
            recorded_path: "alias.mp4".into(),
            recorded_hash: String::new(),
            basis: Basis::FullDigest,
            retry_action: "Relink it.".into(),
        };
        let error = admission.full_digest().unwrap_err();
        assert!(error.message.contains("alias.mp4"), "{error:?}");
    }

    #[test]
    fn unreadable_source_names_the_file_and_next_action() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing.mp4");
        let error = full_file_digest(&missing).unwrap_err();
        assert!(error.message.contains("missing.mp4"), "{error:?}");
        assert!(error.suggested_action.is_some(), "{error:?}");
    }

    #[test]
    fn damaged_installation_key_refuses_large_outside_source_without_reading_it() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("state");
        let project = root.path().join("project.cutproj");
        std::fs::create_dir(&home).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::fs::create_dir(&project).unwrap();
        let damaged_key = home.join("job-temporary-key");
        std::fs::write(&damaged_key, b"person's unrelated data").unwrap();
        let outside = root.path().join("outside.wav");
        std::fs::write(&outside, b"private contents").unwrap();
        let outside_name = outside.to_str().unwrap();
        crate::jobs::with_test_installation_home(&home, || {
            let error = admit(
                &project,
                outside_name,
                &format!("sha256s:{}", "a".repeat(64)),
                "Relink this file before copying.",
            )
            .unwrap_err();
            assert!(error.cause.contains("data folder"), "{error:?}");
            assert!(error.suggested_action.unwrap().contains("writable"));
        });
        assert_eq!(
            std::fs::read(&damaged_key).unwrap(),
            b"person's unrelated data"
        );
        assert!(!project
            .join(crate::source_attestation::SIDECAR_FILE)
            .exists());
    }
}
