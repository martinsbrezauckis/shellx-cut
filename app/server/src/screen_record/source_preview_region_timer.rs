//! One process-local deadline watcher for pending region preview tickets.

use super::*;
use std::sync::Condvar;

static STARTED: OnceLock<Mutex<bool>> = OnceLock::new();
static WAKE: OnceLock<Condvar> = OnceLock::new();

fn wake() -> &'static Condvar {
    WAKE.get_or_init(Condvar::new)
}

pub(super) fn ensure_running() -> Result<(), CutError> {
    let started = STARTED.get_or_init(|| Mutex::new(false));
    ensure_started(started, || {
        std::thread::Builder::new()
            .name("region-preview-expiry".into())
            .spawn(run)
            .map(|_| ())
    })
    .map_err(|_| {
        CutError::new(
            error_codes::IO,
            "The area preview could not start.",
            "The device preview could not start.",
        )
        .with_suggested_action("Choose the area again in Record.")
    })
}

fn ensure_started(
    started: &Mutex<bool>,
    spawn: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut started = started
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *started {
        return Ok(());
    }
    spawn()?;
    *started = true;
    Ok(())
}

pub(super) fn notify() {
    wake().notify_one();
}

fn run() {
    let mut guard = owner()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    loop {
        match guard.region_deadline {
            None => {
                guard = wake()
                    .wait(guard)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            Some(deadline) if deadline > Instant::now() => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let (next, _) = wake()
                    .wait_timeout(guard, remaining)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard = next;
            }
            Some(_) => {
                // The owner records an unresolved native close and refuses
                // further preview/recording in this process.
                let _ = guard.expire_region_if_due(Instant::now());
            }
        }
    }
}
