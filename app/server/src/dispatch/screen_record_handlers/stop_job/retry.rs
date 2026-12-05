#![cfg(windows)]

use super::{lock_pending, mark_finished, CaptureKey};

pub(super) fn finish_stop_entry(key: &CaptureKey, succeeded: bool) {
    if succeeded {
        mark_finished(key);
    } else {
        let mut jobs = lock_pending();
        jobs.entries.remove(key);
        jobs.completed.retain(|completed| completed != key);
    }
}
