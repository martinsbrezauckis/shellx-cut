//! Machine-local proof that a live import or relink chose a particular file.
//!
//! The project journal supplies a claim. This separate record supplies
//! authority, and consumers still verify every byte at the point of copying.

use cut_core::store::{is_exact_sha256, read_bounded_cache, BoundedCacheRead};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const CHOICES: &str = "source-choices-v1";
const RECEIPT_LIMIT: u64 = 16 * 1024 * 1024;

fn choices_root(home: &Path) -> PathBuf {
    home.join(CHOICES)
}

fn private_directory_owner_and_mode(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        true
    }
}

fn private_directory(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    meta.is_dir()
        && !meta.file_type().is_symlink()
        && !cut_core::reparse::names_another_entry(&meta)
        && private_directory_owner_and_mode(&meta)
}

fn marker(root: &Path, canonical: &Path, whole_digest: &str) -> Option<PathBuf> {
    if !canonical.is_absolute() || !is_exact_sha256(whole_digest) {
        return None;
    }
    let path = canonical.to_str()?.as_bytes();
    let mut sha = Sha256::new();
    sha.update(b"shellx-cut/local-source-choice/v1");
    sha.update((path.len() as u64).to_le_bytes());
    sha.update(path);
    sha.update(whole_digest);
    Some(root.join(format!("{:x}", sha.finalize())))
}

fn is_choice(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| {
        meta.is_file()
            && !meta.file_type().is_symlink()
            && !cut_core::reparse::names_another_entry(&meta)
            && meta.len() == 0
    })
}

pub(crate) fn remember_local_source(source: &Path, whole_digest: &str) -> bool {
    let (Some(home), Ok(canonical)) = (crate::userdata::shellx_cut_home(), source.canonicalize())
    else {
        return false;
    };
    let root = choices_root(&home);
    let Some(path) = marker(&root, &canonical, whole_digest) else {
        return false;
    };
    if !matches!(crate::userdata::state_home_contains(&canonical), Ok(false))
        || crate::userdata::create_private_state_home_at(&home).is_err()
        || crate::userdata::create_private_state_home_at(&root).is_err()
        || !private_directory(&home)
        || !private_directory(&root)
    {
        return false;
    }
    match fs::File::create_new(&path) {
        Ok(file) => file.sync_all().is_ok(),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => is_choice(&path),
        Err(_) => false,
    }
}

pub(super) fn chosen_here(canonical: &Path, whole_digest: &str) -> bool {
    let Some(home) = crate::userdata::shellx_cut_home() else {
        return false;
    };
    let root = choices_root(&home);
    private_directory(&home)
        && private_directory(&root)
        && marker(&root, canonical, whole_digest).is_some_and(|path| is_choice(&path))
}

#[derive(Deserialize)]
struct MemberReceipt {
    path: String,
    sha256: String,
}

#[derive(Deserialize)]
struct PackageReceipt {
    schema: String,
    members: Vec<MemberReceipt>,
}

/// A package receipt can claim members of the package's own
/// content-addressed media directory only.
pub(crate) struct ProjectSourceChoices {
    root: Option<PathBuf>,
    members: std::collections::BTreeMap<String, String>,
}

impl ProjectSourceChoices {
    pub(crate) fn load(project_dir: &Path) -> Self {
        let root = project_dir.canonicalize().ok();
        let members = root
            .as_ref()
            .and_then(|root| {
                let BoundedCacheRead::Bytes(bytes) =
                    read_bounded_cache(&root.join("package.manifest.json"), RECEIPT_LIMIT)
                else {
                    return None;
                };
                let receipt = serde_json::from_slice::<PackageReceipt>(&bytes).ok()?;
                matches!(
                    receipt.schema.as_str(),
                    "shellx-cut/portable-package/1" | "shellx-cut/project-package-restore/1"
                )
                .then(|| {
                    receipt
                        .members
                        .into_iter()
                        .map(|member| (member.path, member.sha256))
                        .collect()
                })
            })
            .unwrap_or_default();
        Self { root, members }
    }

    pub(super) fn portable_member(
        &self,
        recorded_path: &str,
        canonical: &Path,
        whole_digest: &str,
    ) -> bool {
        let (Some(file), Some(expected), Some(root)) = (
            recorded_path.strip_prefix("media/sha256/"),
            whole_digest.strip_prefix("sha256:"),
            self.root.as_ref(),
        ) else {
            return false;
        };
        let Some((hash, extension)) = file.split_once('.') else {
            return false;
        };
        hash == expected
            && !extension.is_empty()
            && extension.len() <= 16
            && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
            && canonical == root.join("media").join("sha256").join(file)
            && self
                .members
                .get(recorded_path)
                .is_some_and(|digest| digest == whole_digest)
    }
}
