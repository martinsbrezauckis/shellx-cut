//! Each serving engine leaves a small record of its run's mark in the app's
//! data folder (`<cut home>/jobs/running/run-<pid>.json`). If an engine and
//! its watcher were both killed, the next start finds the record of a run
//! whose engine is gone and stops whatever still carries that mark, also
//! helpers of work no one is told about (a proxy, a waveform). The record
//! is removed then; a live engine's record is never touched.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const SCHEMA: &str = "shellx-cut/engine-run/1";

#[derive(Serialize, Deserialize)]
struct Run {
    schema: String,
    mark: String,
    owner_pid: u32,
    owner_identity: String,
    // Older engines wrote this schema without a lifetime writer lock.
    #[serde(default)]
    home_lock: bool,
}

fn folder() -> Option<PathBuf> {
    crate::userdata::shellx_cut_home().map(|home| home.join("jobs").join("running"))
}

/// Remember this run's mark for a later start.
pub(super) fn record(_lock: &crate::desktop_port::HomeLock, mark: &str, owner_identity: &str) {
    let Some(dir) = folder() else { return };
    let run = Run {
        schema: SCHEMA.into(),
        mark: mark.into(),
        owner_pid: std::process::id(),
        owner_identity: owner_identity.into(),
        home_lock: true,
    };
    let path = dir.join(format!("run-{}.json", std::process::id()));
    let written = std::fs::create_dir_all(&dir).and_then(|()| {
        let bytes = serde_json::to_vec(&run).map_err(std::io::Error::other)?;
        record_recovery::replace_synced(&path, &bytes)
    });
    if let Err(error) = written {
        eprintln!("[cutd] could not record this run's helper mark: {error}");
    }
}

fn owner_state(run: &Run) -> record_recovery::OwnerState {
    let start = record_recovery::CaptureStart {
        schema: String::new(),
        capture_id: String::new(),
        owner_pid: run.owner_pid,
        owner_identity: run.owner_identity.clone(),
        owner_nonce: String::new(),
        started_unix_ms: 0,
        checkpoint_interval_ms: 0,
        output_cadence: None,
    };
    record_recovery::owner_state(&start)
}

fn owner_gone(run: &Run) -> bool {
    run.owner_pid != std::process::id() && owner_state(run) == record_recovery::OwnerState::Dead
}

/// The caller already owns engine.lock. Only pre-lock writers can
/// still be active. A legacy writer may have any executable name, so
/// reserve its home until there is positive evidence that it is gone.
pub(crate) fn previous_engine_active(_lock: &crate::desktop_port::HomeLock) -> bool {
    let Some(dir) = folder() else { return false };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix("run-")?.strip_suffix(".json"))
            .and_then(|value| value.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == 0 || pid == std::process::id() {
            continue;
        }
        let path = entry.path();
        if cut_core::store::plain_file_state(&path) != cut_core::store::PlainFileState::Plain
            || !entry.metadata().is_ok_and(|meta| meta.len() <= 4096)
        {
            continue;
        }
        if std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Run>(&bytes).ok())
            .is_some_and(|run| {
                run.schema == SCHEMA
                    && run.owner_pid == pid
                    && super::valid_mark(&run.mark)
                    && !run.home_lock
                    && !owner_gone(&run)
            })
        {
            return true;
        }
    }
    false
}

/// Stop the leftovers of every run whose engine is gone; returns how many
/// processes were stopped.
pub(crate) fn stop_dead_runs() -> usize {
    let Some(dir) = folder() else { return 0 };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return 0;
    };
    cut_core::store::with_plain_file_retry_budget(std::time::Duration::from_millis(1550), || {
        let mut stopped = 0;
        for entry in entries.flatten().take(256) {
            let path = entry.path();
            let named = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("run-") && name.ends_with(".json"));
            if !named
                || cut_core::store::plain_file_state(&path)
                    != cut_core::store::PlainFileState::Plain
            {
                continue;
            }
            let Some(run) = std::fs::read(&path)
                .ok()
                .filter(|bytes| bytes.len() <= 4096)
                .and_then(|bytes| serde_json::from_slice::<Run>(&bytes).ok())
                .filter(|run| run.schema == SCHEMA && super::valid_mark(&run.mark))
            else {
                continue;
            };
            if owner_gone(&run) {
                stopped += super::stop_marked(&run.mark);
                let _ = std::fs::remove_file(&path);
            }
        }
        stopped
    })
}
