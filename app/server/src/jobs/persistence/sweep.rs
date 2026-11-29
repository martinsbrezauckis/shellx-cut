//! Remove old, identifiable job-write temporaries on recovery.

use super::owned_temp::{self, KeyState};
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

const MIN_AGE: Duration = Duration::from_secs(120);

pub(super) fn sweep_with_budget(
    dir: &Path,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
    budget: &mut Duration,
) {
    let key = owned_temp::key_for_sweep();
    let folder = owned_temp::folder_identity(dir);
    let mut kept = 0usize;
    let mut failures = 0usize;
    let mut first_kind = None;
    let mut report = |error: io::Error| {
        failures += 1;
        first_kind.get_or_insert(error.kind());
    };
    match std::fs::read_dir(dir) {
        Err(error) => report(error),
        Ok(entries) => {
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        report(error);
                        continue;
                    }
                };
                let name = entry.file_name();
                let Some(name) = name.to_str() else { continue };
                if !name.starts_with(".cut-job-") || !name.ends_with(".tmp") {
                    continue;
                }
                if !owned_temp::verifies_name(name, folder.as_deref(), &key) {
                    kept += 1;
                    continue;
                }
                let path = dir.join(name);
                let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if !metadata.is_file() || is_reparse(&metadata) {
                    continue;
                }
                if cut_core::store::plain_file_state_with_budget(&path, budget)
                    != cut_core::store::PlainFileState::Plain
                {
                    continue;
                }
                let Ok(age) = metadata.modified().and_then(|time| {
                    SystemTime::now()
                        .duration_since(time)
                        .map_err(io::Error::other)
                }) else {
                    continue;
                };
                if age <= MIN_AGE {
                    continue;
                }
                if let Err(error) = remove(&path) {
                    report(error);
                }
            }
        }
    }
    if let Some(kind) = first_kind {
        tracing::warn!(count = failures, error_kind = ?kind, "could not remove old job temporaries");
    }
    match key {
        KeyState::Ready(_) => tracing::info!(
            unverified_kept = kept,
            "job temporary recovery sweep finished"
        ),
        KeyState::Unavailable(reason) => tracing::warn!(
            unverified_kept = kept,
            reason,
            "job temporary cleanup is off"
        ),
    }
}

#[cfg(windows)]
fn is_reparse(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse(_: &std::fs::Metadata) -> bool {
    false
}
