//! A project-named file may be copied only when its saved whole-file digest
//! matches the bytes that are about to be copied.

use cut_core::{error_codes, CutError};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

#[path = "project_source_choice.rs"]
mod source_choice;
pub(crate) use source_choice::{remember_local_source, ProjectSourceChoices};

#[derive(Debug)]
pub(crate) struct Admission {
    pub(crate) canonical: PathBuf,
    pub(crate) package_member: bool,
    expected_digest: String,
    name: String,
}

impl Admission {
    pub(crate) fn verify_with_full_digest(&self, full_hex: &str) -> Result<(), CutError> {
        if self.expected_digest == format!("sha256:{full_hex}") {
            Ok(())
        } else {
            Err(named_refusal(
                &format!("{} has changed since it was added.", self.name),
                &self.name,
                "has changed since it was added, so it cannot be copied.",
                "Relink the file or add it again, then try copying it.",
            ))
        }
    }
}

fn refused(message: &str, cause: &str, action: &str) -> CutError {
    CutError::new(error_codes::CONFLICT, message, cause).with_suggested_action(action)
}

fn named_refusal(message: &str, name: &str, reason: &str, action: &str) -> CutError {
    CutError::new(error_codes::CONFLICT, message, format!("{name} {reason}"))
        .with_suggested_action(action)
}

fn file_name(recorded_path: &str) -> &str {
    recorded_path
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control))
        .unwrap_or("This media file")
}

fn read_failed() -> CutError {
    CutError::new(
        error_codes::IO,
        "The media file could not be checked",
        "Cut could not read the media file for a complete check.",
    )
    .with_suggested_action("Check access to the media file, then try copying it again.")
}

/// The comparison is always against the entire source. A sampled cache key
/// is never a copy identity, even for a source inside the project folder.
pub(crate) fn admit(
    project_dir: &Path,
    recorded_path: &str,
    recorded_hash: &str,
    large_file_digest: Option<&str>,
    checking_now: bool,
) -> Result<Admission, CutError> {
    admit_source(
        project_dir,
        recorded_path,
        recorded_hash,
        large_file_digest,
        checking_now,
        false,
        None,
    )
}

pub(crate) fn admit_for_package(
    choices: &ProjectSourceChoices,
    project_dir: &Path,
    recorded_path: &str,
    recorded_hash: &str,
    large_file_digest: Option<&str>,
    checking_now: bool,
) -> Result<Admission, CutError> {
    admit_source(
        project_dir,
        recorded_path,
        recorded_hash,
        large_file_digest,
        checking_now,
        false,
        Some(choices),
    )
}

pub(crate) fn admit_for_library(
    choices: &ProjectSourceChoices,
    project_dir: &Path,
    recorded_path: &str,
    recorded_hash: &str,
    large_file_digest: Option<&str>,
    checking_now: bool,
) -> Result<Admission, CutError> {
    admit_source(
        project_dir,
        recorded_path,
        recorded_hash,
        large_file_digest,
        checking_now,
        true,
        Some(choices),
    )
}

pub(crate) fn whole_file_claim<'a>(
    recorded_hash: &'a str,
    large_file_digest: Option<&'a str>,
) -> Option<&'a str> {
    if cut_core::store::is_exact_sha256(recorded_hash) {
        Some(recorded_hash)
    } else if cut_core::store::is_usable_asset_hash(recorded_hash) {
        large_file_digest.filter(|value| cut_core::store::is_exact_sha256(value))
    } else {
        None
    }
}

fn admit_source(
    project_dir: &Path,
    recorded_path: &str,
    recorded_hash: &str,
    large_file_digest: Option<&str>,
    checking_now: bool,
    for_library: bool,
    choices: Option<&ProjectSourceChoices>,
) -> Result<Admission, CutError> {
    let name = file_name(recorded_path);
    let claim = whole_file_claim(recorded_hash, large_file_digest);
    let expected_digest = claim.ok_or_else(|| {
        if checking_now {
            refused(
                "Cut is still checking this media file",
                "Cut is still checking the media file, so it cannot be copied yet.",
                "Make the copy again when the check in the status bar has finished.",
            )
        } else {
            named_refusal(
                "This media file has no checkable copy record",
                name,
                "has no whole-file record Cut can check, so it cannot be copied.",
                "Relink the file or add it again, then try copying it.",
            )
        }
    })?;
    let path = Path::new(recorded_path);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        project_dir.join(path)
    };
    let canonical = path.canonicalize().map_err(|_| {
        CutError::new(
            error_codes::NOT_FOUND,
            "Media used by this project is offline",
            format!("{name} could not be opened for copying."),
        )
        .with_suggested_action(format!(
            "Restore access to {name}, or relink it if it moved, then try copying again."
        ))
    })?;
    match crate::userdata::state_home_contains(&canonical) {
        Ok(false) => {}
        Ok(true) => {
            return Err(named_refusal(
                "Cut's private data cannot be copied from a project",
                name,
                "is in Cut's private data folder.",
                "Relink it to a media file outside Cut's data folder, then try again.",
            ));
        }
        Err(_) => {
            return Err(refused(
                "The media file location could not be checked",
                "Cut could not check the media file location for copying.",
                "Restore access to the file, then try again.",
            ));
        }
    }
    if canonical.to_str().is_none() {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            "The media file name cannot be used in a portable copy",
            "The media file has a name Cut cannot show exactly.",
        )
        .with_suggested_action(
            "Move the file to a plainly named folder, relink it, then try copying again.",
        ));
    }
    let package_member = choices
        .is_some_and(|choices| choices.portable_member(recorded_path, &canonical, expected_digest));
    if for_library {
        open_library_source(&path, package_member)?;
    } else {
        cut_core::store::open_plain_file(&path).map_err(|_| not_plain())?;
    }
    if choices.is_some()
        && !package_member
        && !source_choice::chosen_here(&canonical, expected_digest)
    {
        return Err(refused(
            "This media was not chosen on this computer.",
            "Cut has no local import or relink for this source.",
            "Relink or import the media, then try again.",
        ));
    }
    Ok(Admission {
        canonical,
        package_member,
        expected_digest: expected_digest.to_owned(),
        name: name.to_owned(),
    })
}

fn not_plain() -> CutError {
    refused(
        "This source is not a plain file",
        "The media source is a link or is not a normal file, so it cannot be copied.",
        "Relink it to a normal media file, then try again.",
    )
}

pub(crate) fn open_library_source(
    path: &Path,
    package_member: bool,
) -> Result<std::fs::File, CutError> {
    // Only a local source choice can authorize a file with more than one name.
    let source = if package_member {
        cut_core::store::open_plain_file(path)
    } else {
        cut_core::store::open_library_media(path)
    };
    source.map_err(|_| not_plain())
}

pub(crate) fn full_file_digest(path: &Path) -> Result<String, CutError> {
    full_open_file_digest(&mut cut_core::store::open_plain_file(path).map_err(|_| not_plain())?)
}

pub(crate) fn full_library_source_digest(
    path: &Path,
    package_member: bool,
) -> Result<String, CutError> {
    full_open_file_digest(&mut open_library_source(path, package_member)?)
}

pub(crate) fn full_open_file_digest(file: &mut std::fs::File) -> Result<String, CutError> {
    let before = file.metadata().map_err(|_| read_failed())?;
    let digest = full_reader_digest(file)?;
    let after = file.metadata().map_err(|_| read_failed())?;
    if before.len() != after.len() || before.modified().ok() != after.modified().ok() {
        return Err(refused(
            "The media file changed while it was being checked",
            "The media file changed during the complete check.",
            "Wait for the file to finish changing, then copy it again.",
        ));
    }
    Ok(digest)
}

pub(crate) fn full_reader_digest(reader: &mut impl Read) -> Result<String, CutError> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let count = reader.read(&mut buffer).map_err(|_| read_failed())?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_folder_and_planted_approval_cannot_replace_a_digest() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path(); // deliberately broad, as in a received project
        let source = project.join("private.wav");
        std::fs::write(&source, b"private middle").unwrap();
        std::fs::write(project.join(".cut-source-attestations-v1"), b"planted").unwrap();
        let path = source.to_str().unwrap();
        for hash in [
            "",
            "sha256s:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            let error = admit(project, path, hash, None, false).unwrap_err();
            assert!(!error.cause.contains(path));
            assert!(error.cause.contains("no whole-file record"));
            assert!(error.suggested_action.unwrap().contains("Relink"));
        }
    }

    #[test]
    fn pending_check_and_changed_whole_file_have_distinct_actions() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.wav");
        std::fs::write(&source, b"before").unwrap();
        let path = source.to_str().unwrap();
        let sampled = format!("sha256s:{}", "a".repeat(64));
        let pending = admit(root.path(), path, &sampled, None, true).unwrap_err();
        assert!(pending.cause.contains("still checking"));
        assert!(pending.suggested_action.unwrap().contains("status bar"));
        let old = format!("sha256:{:x}", Sha256::digest(b"before"));
        let admitted = admit(root.path(), path, &old, None, false).unwrap();
        std::fs::write(&source, b"after").unwrap();
        let error = admitted
            .verify_with_full_digest(&full_file_digest(&source).unwrap())
            .unwrap_err();
        assert!(error.cause.contains("has changed"));
        assert!(error.suggested_action.unwrap().contains("Relink"));
    }

    #[test]
    fn matching_whole_digest_accepts_a_large_record_claim_only_after_comparison() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.wav");
        std::fs::write(&source, b"known bytes").unwrap();
        let digest = format!("sha256:{:x}", Sha256::digest(b"known bytes"));
        let sampled = format!("sha256s:{}", "a".repeat(64));
        let admitted = admit(
            root.path(),
            source.to_str().unwrap(),
            &sampled,
            Some(&digest),
            false,
        )
        .unwrap();
        admitted
            .verify_with_full_digest(&full_file_digest(&source).unwrap())
            .unwrap();
        let forged = format!("sha256:{}", "0".repeat(64));
        let admitted = admit(
            root.path(),
            source.to_str().unwrap(),
            &sampled,
            Some(&forged),
            false,
        )
        .unwrap();
        assert!(admitted
            .verify_with_full_digest(&full_file_digest(&source).unwrap())
            .is_err());
    }

    #[tokio::test]
    async fn opening_a_received_large_record_never_starts_a_digest_job() {
        use crate::dispatch::dispatch;
        let root = tempfile::tempdir().unwrap();
        let mut store = cut_core::ProjectStore::create(root.path(), "received", None).unwrap();
        let private = root.path().join("private.mp4");
        std::fs::write(&private, b"private bytes").unwrap();
        let asset: cut_core::Asset = serde_json::from_value(serde_json::json!({
            "path": private, "hash": format!("sha256s:{}", "a".repeat(64))
        }))
        .unwrap();
        store
            .record_import(None, asset, cut_core::Actor::system(), None)
            .unwrap();
        let dir = store.dir.clone();
        drop(store);
        let state = crate::state::AppState::new();
        let opened = dispatch(
            &state,
            "project.open",
            serde_json::json!({"path":dir}),
            cut_core::Actor::system(),
        )
        .await;
        assert!(opened.ok, "{:?}", opened.error);
        assert!(!state
            .jobs
            .list()
            .iter()
            .any(|job| job.kind == "media_digest"));
        assert!(
            state.project.read().await.as_ref().unwrap().project.assets["a1"]
                .full_file_digest
                .is_none()
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_and_devices_are_never_copy_sources() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.wav");
        std::fs::write(&source, b"known bytes").unwrap();
        let digest = format!("sha256:{:x}", Sha256::digest(b"known bytes"));
        let link = root.path().join("link.wav");
        symlink(&source, &link).unwrap();
        assert!(admit(root.path(), link.to_str().unwrap(), &digest, None, false).is_err());
        std::fs::remove_file(&link).unwrap();
        std::fs::hard_link(&source, &link).unwrap();
        assert!(admit(root.path(), link.to_str().unwrap(), &digest, None, false).is_err());
        assert!(admit(root.path(), source.to_str().unwrap(), &digest, None, false).is_err());
        let device = Path::new("/dev/null");
        assert!(admit(root.path(), device.to_str().unwrap(), &digest, None, false).is_err());
    }
}
