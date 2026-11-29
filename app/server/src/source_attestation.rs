//! Installation-signed proof that a project source was chosen by a live import.
//!
//! The journal never reads or writes this side file. Moving a project on this
//! computer preserves approval of an external source at the same canonical path.

use crate::jobs::{canonical_path_identity, installation_key, InstallationKeyState};
use cut_core::store::{read_bounded_cache_detailed, BoundedCacheRead};
use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::path::Path;
use subtle::ConstantTimeEq;

pub(crate) const SIDECAR_FILE: &str = ".cut-source-attestations-v1";
const MAGIC: &[u8] = b"shellx-cut-source-attestations-v1\0";
const TAG_BYTES: usize = 32;
const MAX_TAGS: usize = 32_768;
const MAX_BYTES: u64 = (MAGIC.len() + TAG_BYTES * MAX_TAGS) as u64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AttestationState {
    Verified,
    Missing,
    KeyUnavailable,
    DamagedStore,
    UnverifiablePath,
}

enum StoreState {
    Missing,
    Tags(Vec<[u8; TAG_BYTES]>),
    Damaged,
}

fn side_file(project_dir: &Path) -> Option<std::path::PathBuf> {
    Some(project_dir.canonicalize().ok()?.join(SIDECAR_FILE))
}

fn read_store(path: &Path) -> StoreState {
    match read_bounded_cache_detailed(path, MAX_BYTES) {
        Ok(BoundedCacheRead::Bytes(bytes))
            if bytes.starts_with(MAGIC)
                && (bytes.len() - MAGIC.len()).is_multiple_of(TAG_BYTES) =>
        {
            let tags = bytes[MAGIC.len()..].as_chunks::<TAG_BYTES>().0.to_vec();
            StoreState::Tags(tags)
        }
        Ok(BoundedCacheRead::Unavailable)
            if std::fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) =>
        {
            StoreState::Missing
        }
        _ => StoreState::Damaged,
    }
}

fn tag(key: &[u8; 32], path: &[u8], recorded_hash: &str) -> [u8; TAG_BYTES] {
    // This domain is distinct from the job-temporary-name HMAC domain.
    let mut inner_pad = [0x36u8; 64];
    let mut outer_pad = [0x5cu8; 64];
    for (index, byte) in key.iter().enumerate() {
        inner_pad[index] ^= byte;
        outer_pad[index] ^= byte;
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(b"shellx-cut-source-attestation-v1\0");
    inner.update((path.len() as u64).to_le_bytes());
    inner.update(path);
    inner.update((recorded_hash.len() as u64).to_le_bytes());
    inner.update(recorded_hash.as_bytes());
    let digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(digest);
    outer.finalize().into()
}

fn write_store(path: &Path, tags: &[[u8; TAG_BYTES]], existed: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("no project folder"))?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".cut-source-attestations-")
        .tempfile_in(parent)?;
    temporary.write_all(MAGIC)?;
    for tag in tags {
        temporary.write_all(tag)?;
    }
    temporary.as_file().sync_all()?;
    if existed {
        temporary.persist(path).map_err(|error| error.error)?;
    } else {
        temporary
            .persist_noclobber(path)
            .map_err(|error| error.error)?;
    }
    Ok(())
}

fn remember_with_key(
    project_dir: &Path,
    canonical_source: &Path,
    recorded_hash: &str,
    key: &[u8; 32],
) -> bool {
    let (Some(path), Some(identity)) = (
        side_file(project_dir),
        canonical_path_identity(canonical_source),
    ) else {
        return false;
    };
    let new_tag = tag(key, &identity, recorded_hash);
    // Two live engines can publish a first side file at once. Re-read after a
    // no-clobber loss so both approvals can be retained.
    for _ in 0..3 {
        let (mut tags, existed) = match read_store(&path) {
            StoreState::Missing => (Vec::new(), false),
            StoreState::Tags(tags) => (tags, true),
            StoreState::Damaged => return false,
        };
        if tags.iter().any(|old| bool::from(old.ct_eq(&new_tag))) {
            return true;
        }
        if tags.len() >= MAX_TAGS {
            return false;
        }
        tags.push(new_tag);
        match write_store(&path, &tags, existed) {
            Ok(()) => return true,
            Err(error) if !existed && error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return false,
        }
    }
    false
}

/// Called only after a live import or relink committed its recorded identity.
/// Attestation failure never changes whether the person's import succeeds.
pub(crate) fn remember(project_dir: &Path, canonical_source: &Path, recorded_hash: &str) -> bool {
    let InstallationKeyState::Ready(key) = crate::jobs::installation_key_for_live_import() else {
        return false;
    };
    remember_with_key(project_dir, canonical_source, recorded_hash, &key)
}

fn check_with_key(
    project_dir: &Path,
    canonical_source: &Path,
    recorded_hash: &str,
    key: &[u8; 32],
) -> AttestationState {
    let (Some(path), Some(identity)) = (
        side_file(project_dir),
        canonical_path_identity(canonical_source),
    ) else {
        return AttestationState::UnverifiablePath;
    };
    let expected = tag(key, &identity, recorded_hash);
    match read_store(&path) {
        StoreState::Missing => AttestationState::Missing,
        StoreState::Damaged => AttestationState::DamagedStore,
        StoreState::Tags(tags) => {
            if tags.iter().any(|given| bool::from(given.ct_eq(&expected))) {
                AttestationState::Verified
            } else {
                AttestationState::Missing
            }
        }
    }
}

/// A read-only check of the project side file. It never creates an approval.
pub(crate) fn check(
    project_dir: &Path,
    canonical_source: &Path,
    recorded_hash: &str,
) -> AttestationState {
    let InstallationKeyState::Ready(key) = installation_key() else {
        return AttestationState::KeyUnavailable;
    };
    check_with_key(project_dir, canonical_source, recorded_hash, &key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_key_and_changed_path_or_identity_do_not_verify() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("first.cutproj");
        std::fs::create_dir(&project).unwrap();
        let source = root.path().join("chosen.wav");
        let other = root.path().join("private.wav");
        std::fs::write(&source, b"chosen").unwrap();
        std::fs::write(&other, b"private").unwrap();
        let source = source.canonicalize().unwrap();
        let other = other.canonicalize().unwrap();
        let first_key = [0x11; 32];
        assert!(remember_with_key(
            &project,
            &source,
            "sha256s:chosen",
            &first_key
        ));
        assert_eq!(
            check_with_key(&project, &source, "sha256s:chosen", &[0x22; 32]),
            AttestationState::Missing
        );
        assert_eq!(
            check_with_key(&project, &other, "sha256s:chosen", &first_key),
            AttestationState::Missing
        );
        assert_eq!(
            check_with_key(&project, &source, "sha256s:changed", &first_key),
            AttestationState::Missing
        );
    }

    #[test]
    fn project_move_and_same_installation_copy_keep_the_path_approval() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("first.cutproj");
        let moved = root.path().join("moved.cutproj");
        let copied = root.path().join("copied.cutproj");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(&copied).unwrap();
        let source = root.path().join("chosen.wav");
        std::fs::write(&source, b"chosen").unwrap();
        let source = source.canonicalize().unwrap();
        let key = [0x33; 32];
        assert!(remember_with_key(&project, &source, "sha256s:chosen", &key));
        std::fs::copy(project.join(SIDECAR_FILE), copied.join(SIDECAR_FILE)).unwrap();
        std::fs::rename(&project, &moved).unwrap();
        assert_eq!(
            check_with_key(&moved, &source, "sha256s:chosen", &key),
            AttestationState::Verified
        );
        assert_eq!(
            check_with_key(&copied, &source, "sha256s:chosen", &key),
            AttestationState::Verified
        );
    }

    #[test]
    fn damaged_side_file_is_not_used_or_overwritten() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("chosen.wav");
        std::fs::write(&source, b"chosen").unwrap();
        let source = source.canonicalize().unwrap();
        let path = root.path().join(SIDECAR_FILE);
        std::fs::write(&path, b"person's file").unwrap();
        let key = [0x44; 32];
        assert_eq!(
            check_with_key(root.path(), &source, "sha256s:chosen", &key),
            AttestationState::DamagedStore
        );
        assert!(!remember_with_key(
            root.path(),
            &source,
            "sha256s:chosen",
            &key
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"person's file");
    }

    #[test]
    fn unavailable_installation_key_creates_no_approval() {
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
        std::fs::write(home.join("job-temporary-key"), b"damaged key").unwrap();
        let source = root.path().join("chosen.wav");
        std::fs::write(&source, b"chosen").unwrap();
        let source = source.canonicalize().unwrap();
        crate::jobs::with_test_installation_home(&home, || {
            assert_eq!(
                check(&project, &source, "sha256s:chosen"),
                AttestationState::KeyUnavailable
            );
            assert!(!remember(&project, &source, "sha256s:chosen"));
            assert!(!project.join(SIDECAR_FILE).exists());
        });
    }
}
