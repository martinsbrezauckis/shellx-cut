//! Accept live markers on the capture owner's recorded-time clock.
use super::{scene_timestamp_ms, CaptureSessionControl};
use crate::screen_record::capture_registry::active_capture_control;
use crate::screen_record_studio::{validate_studio_event, StudioEvent, StudioEventLog};
use crate::screen_record_studio_journal::StudioJournalOwner;
use cut_core::{error_codes, CutError};
use record_capture::PrivateSceneCoordinatorError;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub(crate) fn append_studio_marker(
    capture_id: &str,
    mut event: StudioEvent,
    journal: &mut StudioJournalOwner,
    path: &Path,
) -> Result<StudioEventLog, CutError> {
    if event.source == "recording" && event.kind == "marker" {
        if let Some(control) = active_capture_control(capture_id) {
            return control.with_marker_timestamp(event.t_ms, |stamp| {
                event.t_ms = stamp;
                validate_studio_event(&event).map_err(|error| {
                    CutError::new(
                        &error.code,
                        "This take is too long to add another marker.",
                        error.cause,
                    )
                    .with_suggested_action(
                        "Stop this recording and start another take before adding more markers.",
                    )
                })?;
                journal.append(path, event)
            });
        }
    }
    // Existing saved/non-live metadata and camera/background events keep their
    // caller-supplied media times, including the initial composition at zero.
    journal.append(path, event)
}

/// After physical Stop, finish already accepted Studio writes before artifacts
/// are read. Marker acceptance acquires this writer before issuing its stamp.
pub(crate) async fn drain_studio_changes(state: &crate::state::AppState) -> Result<(), CutError> {
    let writer = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        state.studio_journal.lock(),
    ).await.map_err(|_| {
        CutError::new(
            error_codes::CONFLICT,
            "Recording markers are still being saved.",
            "an accepted Studio change did not finish within the bounded recording save wait",
        ).with_suggested_action(
            "Keep this take and retry screen_record.stop with the same capture_id after its changes finish saving.",
        )
    })?;
    drop(writer);
    Ok(())
}

impl CaptureSessionControl {
    fn with_marker_timestamp<T>(
        &self,
        preparing_timestamp_ms: u64,
        append: impl FnOnce(u64) -> Result<T, CutError>,
    ) -> Result<T, CutError> {
        let stamp = {
            let timeline = self.timeline();
            if self.state.stop.load(Ordering::Acquire) || timeline.coordinator.phase().is_terminal()
            {
                return Err(CutError::new(
                    error_codes::CONFLICT,
                    "The recording has stopped; no marker was added.",
                    "the recording owner has closed its clock",
                )
                .with_suggested_action(
                    "Wait for this take to be saved before adding markers to its timeline clip.",
                ));
            }
            // Keep pre-start metadata compatible until the backend opens its clock.
            if timeline.coordinator.phase() == record_capture::SessionPhase::Preparing {
                preparing_timestamp_ms
            } else {
                scene_timestamp_ms(&timeline, Instant::now(), "marker")
                    .map_err(marker_clock_error)?
            }
        };
        // The serialized journal writer fixes marker order. Timestamp issuance
        // accepts this marker before a later Pause; storage may finish afterward.
        // Release the capture clock before disk sync so Pause/Stop stay prompt.
        append(stamp)
    }
}

fn marker_clock_error(error: PrivateSceneCoordinatorError) -> CutError {
    if error.to_string() == "Resume to change the marker." {
        CutError::new(
            error_codes::CONFLICT,
            "Resume to add a marker.",
            "the recording is paused or changing pause state; no marker was saved",
        )
        .with_suggested_action(
            "Resume the recording with screen_record.resume, then add the marker.",
        )
    } else {
        CutError::new(
            error_codes::CONFLICT,
            "Wait for the recording to start before adding a marker.",
            "No marker was saved.",
        ).with_suggested_action("Wait until screen_record.active reports that the recording is ready, then add the marker.")
    }
}
