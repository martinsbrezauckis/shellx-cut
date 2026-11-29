use super::{is_transient_windows_replace_error, MAX_JOB_RECORD_BYTES};
use std::io;
use std::path::Path;

pub(super) fn read_record_with_retry(
    path: &Path,
    budget: &mut std::time::Duration,
) -> io::Result<cut_core::store::BoundedCacheRead> {
    cut_core::store::read_bounded_cache_retry_with_budget(path, MAX_JOB_RECORD_BYTES, budget)
}

pub(super) fn retry_busy<T>(
    delays: &[std::time::Duration],
    budget: &mut std::time::Duration,
    mut operation: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    let mut delays = delays.iter();
    loop {
        match operation() {
            Err(error) if is_transient_windows_replace_error(&error) => {
                match delays.next().copied().filter(|delay| *delay <= *budget) {
                    Some(delay) => {
                        *budget -= delay;
                        std::thread::sleep(delay);
                    }
                    None => return Err(error),
                }
            }
            result => return result,
        }
    }
}

/// Incomplete retry graphs cannot safely be validated or repaired.
pub(super) fn defer_retry_history(
    records: &mut Vec<super::JobRecord>,
    notices: &mut Vec<super::JobPersistenceNotice>,
) {
    records.retain(|record| {
        if record.retry.is_none() {
            return true;
        }
        notices.push(super::JobPersistenceNotice {
            code: "job_record_waiting".into(),
            record: format!("{}.json", record.job_id),
            message: format!("Job {} was left in place while another job record is in use. Reopen the project to load it.", record.job_id),
            quarantine: String::new(),
        });
        false
    });
}
