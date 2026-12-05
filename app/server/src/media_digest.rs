//! One live background check for a large imported or relinked media file.
//! Opening or replaying a project never starts this worker.

use crate::events::Event;
use crate::state::AppState;
use cut_core::{error_codes, CutError};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

const SAMPLE_BYTES: usize = 8 * 1024 * 1024;

pub(crate) fn spawn(
    state: AppState,
    project_dir: PathBuf,
    asset_id: String,
    source: PathBuf,
    recorded_hash: String,
    chosen_here: bool,
) -> Option<String> {
    if !recorded_hash.starts_with("sha256s:") {
        if chosen_here
            && !crate::project_copy_source::remember_local_source(&source, &recorded_hash)
        {
            tracing::warn!("Cut could not save the local source choice");
        }
        return None;
    }
    let job = state.jobs.create_media_digest(&asset_id);
    let job_id = job.job_id.clone();
    if job.persistence_error.is_some() {
        state.jobs.fail(
            &job_id,
            CutError::new(
                error_codes::IO,
                "The media check could not start",
                "Cut could not save the media check job.",
            )
            .with_suggested_action(
                "Restore write access, then relink the media file to start the check again.",
            ),
        );
        return Some(job_id);
    }
    let jid = job_id.clone();
    state
        .jobs
        .clone()
        .spawn_limited(&job_id, "media_digest", 1, async move {
            state.jobs.progress(
                &jid,
                0.01,
                Some("Checking the media file for copying".into()),
            );
            let checked_source = source.clone();
            let checked_hash = recorded_hash.clone();
            let result = crate::dispatch::safety::run_blocking("media.digest", move || {
                check_large_file(&checked_source, &checked_hash)
            })
            .await;
            let digest = match result {
                Ok(digest) => digest,
                Err(error) => return state.jobs.fail(&jid, error),
            };
            if chosen_here && !crate::project_copy_source::remember_local_source(&source, &digest) {
                return state.jobs.fail(
                    &jid,
                    CutError::new(
                        error_codes::IO,
                        "Cut could not save the local source choice.",
                        "Cut's local media records could not be written.",
                    )
                    .with_suggested_action(
                        "Restore write access to Cut's data folder, then relink the media.",
                    ),
                );
            }
            let op = {
                let mut guard = state.project.write().await;
                let Some(store) = guard.as_mut() else {
                    return state.jobs.fail(&jid, changed());
                };
                if store.dir != project_dir {
                    return state.jobs.fail(&jid, changed());
                }
                match store.record_full_file_digest(
                    &asset_id,
                    &source.to_string_lossy(),
                    &recorded_hash,
                    &digest,
                ) {
                    Ok(op) => op,
                    Err(error) => return state.jobs.fail(&jid, error),
                }
            };
            state.events.publish(Event::OpApplied { op });
            state.jobs.finish(
                &jid,
                serde_json::json!({
                    "asset": asset_id, "status": "ready_for_copy"
                }),
            );
        });
    Some(job_id)
}

fn changed() -> CutError {
    CutError::new(
        error_codes::CONFLICT,
        "The media changed during its check",
        "The media file changed while Cut was checking it for copying.",
    )
    .with_suggested_action("Relink the file or add it again to start a new check.")
}

/// Stream the whole file once, collecting the same first/last 8 MiB sample
/// that the fast import cache key covered. Refuse any changed stamp or sample.
pub(crate) fn check_large_file(path: &Path, recorded_hash: &str) -> Result<String, CutError> {
    let mut file = cut_core::store::open_plain_file(path).map_err(|_| changed())?;
    let before = file.metadata().map_err(|_| changed())?;
    if before.len() <= 256 * 1024 * 1024
        || !cut_core::store::is_usable_asset_hash(recorded_hash)
        || !recorded_hash.starts_with("sha256s:")
    {
        return Err(changed());
    }
    let mut whole = Sha256::new();
    let mut head = Vec::with_capacity(SAMPLE_BYTES);
    let mut tail = vec![0u8; SAMPLE_BYTES];
    let mut tail_cursor = 0usize;
    let mut count = 0u64;
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buffer).map_err(|_| changed())?;
        if n == 0 {
            break;
        }
        whole.update(&buffer[..n]);
        if head.len() < SAMPLE_BYTES {
            let needed = (SAMPLE_BYTES - head.len()).min(n);
            head.extend_from_slice(&buffer[..needed]);
        }
        let first = (SAMPLE_BYTES - tail_cursor).min(n);
        tail[tail_cursor..tail_cursor + first].copy_from_slice(&buffer[..first]);
        if n > first {
            tail[..n - first].copy_from_slice(&buffer[first..n]);
        }
        tail_cursor = (tail_cursor + n) % SAMPLE_BYTES;
        count += n as u64;
    }
    let after = file.metadata().map_err(|_| changed())?;
    let named_after = std::fs::metadata(path).map_err(|_| changed())?;
    if count != before.len()
        || before.len() != after.len()
        || before.modified().ok() != after.modified().ok()
        || before.len() != named_after.len()
        || before.modified().ok() != named_after.modified().ok()
    {
        return Err(changed());
    }
    let mut sampled = Sha256::new();
    sampled.update(count.to_le_bytes());
    sampled.update(&head);
    sampled.update(&tail[tail_cursor..]);
    sampled.update(&tail[..tail_cursor]);
    if format!("sha256s:{:x}", sampled.finalize()) != recorded_hash {
        return Err(changed());
    }
    Ok(format!("sha256:{:x}", whole.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn check_over_threshold_reads_the_middle_and_keeps_the_sampled_cache_key() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("large.bin");
        let mut file = std::fs::File::create(&path).unwrap();
        file.set_len(256 * 1024 * 1024 + 1).unwrap();
        file.seek(SeekFrom::Start(128 * 1024 * 1024)).unwrap();
        file.write_all(b"first middle").unwrap();
        drop(file);
        let sampled = cut_core::hash_file(&path).unwrap();
        let first = check_large_file(&path, &sampled).unwrap();
        let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start(128 * 1024 * 1024)).unwrap();
        file.write_all(b"other middle").unwrap();
        drop(file);
        assert_eq!(cut_core::hash_file(&path).unwrap(), sampled);
        let second = check_large_file(&path, &sampled).unwrap();
        assert_ne!(first, second);
    }
}
