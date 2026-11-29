//! Server-to-media bridge for one cancellable final-render operation.

use crate::jobs::JobCancellation;
use cut_core::CutError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

// Long-form exports are legitimate, but no render may wait indefinitely. Every
// ffmpeg phase in one render shares this single deadline.
const RENDER_OPERATION_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
const FOREGROUND_FRAME_TIMEOUT: Duration = Duration::from_secs(60);

pub(super) fn autopilot_wait_timeout(render_job: &str) -> CutError {
    CutError::new(
        cut_core::error_codes::JOB_FAILED,
        format!("Auto-fix stopped waiting; export {render_job} may still be running"),
        format!("Auto-fix stopped waiting after 180 seconds without canceling export job {render_job}."),
    ).with_suggested_action(format!("Check jobs.status for {render_job}; wait for it to finish or call jobs.cancel with job_id {render_job} before starting Auto-fix again."))
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Own the blocking worker even when its async caller no longer wants a frame.
pub(in crate::dispatch) async fn run_frame<T: Send + 'static>(
    state: &crate::state::AppState,
    project_dir: &std::path::Path,
    expected: u64,
    what: &str,
    render: impl FnOnce() -> Result<T, CutError> + Send + 'static,
) -> Result<T, CutError> {
    let project = state.project.read().await;
    if !project.as_ref().is_some_and(|p| p.dir == project_dir)
        || state.frame_generation() != expected
    {
        return Err(CutError::new(
            cut_core::error_codes::RENDER_CANCELLED,
            "The picture is no longer needed",
            "The project changed while the picture was being prepared",
        )
        .with_suggested_action("Request the picture again in the open project."));
    }
    let generation = state.frame_project_generation.clone();
    drop(project);
    let abandoned = Arc::new(AtomicBool::new(false));
    let _cancel_on_drop = CancelOnDrop(abandoned.clone());
    let shutdown = state.server_shutdown_probe();
    let result_generation = generation.clone();
    let result = super::run_blocking(what, move || {
        run_frame_with_control(
            shutdown,
            abandoned,
            generation,
            expected,
            FOREGROUND_FRAME_TIMEOUT,
            render,
        )
    })
    .await;
    if result_generation.load(Ordering::Acquire) != expected {
        return Err(CutError::new(
            cut_core::error_codes::RENDER_CANCELLED,
            "The picture is no longer needed",
            "The project changed while the picture was being prepared",
        )
        .with_suggested_action("Request the picture again in the open project."));
    }
    result.map_err(|error| {
        if error.message == "operation timed out" {
            CutError::new(
                error.code.as_str(),
                "The picture took too long to load",
                "The picture or one of its source files took too long to read",
            )
            .with_suggested_action("Try again or check the picture files in this project.")
        } else {
            error
        }
    })
}

fn run_frame_with_control<T>(
    shutdown: Arc<AtomicBool>,
    abandoned: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    expected: u64,
    timeout: Duration,
    render: impl FnOnce() -> Result<T, CutError>,
) -> Result<T, CutError> {
    let control = cut_media::ffmpeg::RenderProcessControl::bounded(timeout, move || {
        shutdown.load(Ordering::Acquire)
            || abandoned.load(Ordering::Acquire)
            || generation.load(Ordering::Acquire) != expected
    });
    cut_media::ffmpeg::with_render_process_control(&control, render)
}

pub(super) fn run_owned_render<T>(
    cancellation: JobCancellation,
    render: impl FnOnce() -> Result<T, CutError>,
) -> Result<T, CutError> {
    let probe = cancellation.clone();
    let control =
        cut_media::ffmpeg::RenderProcessControl::bounded(RENDER_OPERATION_TIMEOUT, move || {
            probe.is_cancelled()
        });
    cut_media::ffmpeg::with_render_process_control(&control, render)
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(all(test, windows))]
#[path = "process/windows_tests.rs"]
mod windows_tests;
