//! Observe the record path, including stalls that have no native event.

use super::*;
use crate::private_camera_owner::CameraFailure;

pub(super) const PICTURE_TIMEOUT: Duration = Duration::from_secs(5);

impl CaptureSignals {
    pub(in super::super) fn capture_failure(
        &self,
        now: Instant,
        recording_since: Option<Instant>,
    ) -> Option<CameraFailure> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.fatal_error {
            return Some(CameraFailure::Stream {
                hresult: state.failure_hresult,
            });
        }
        let since = recording_since?;
        let progress = state
            .last_recorded_picture
            .map_or(since, |at| at.max(since));
        (now.saturating_duration_since(progress) >= PICTURE_TIMEOUT)
            .then_some(CameraFailure::NoPicture)
    }

    pub(in super::super) fn sample_span_hns(&self) -> Result<i64> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .first_native_start_hns
            .zip(state.last_native_end_hns)
            .and_then(|(first, end)| end.checked_sub(first))
            .filter(|span| *span > 0)
            .ok_or_else(|| {
                camera_error(
                    "measure Windows camera sample span",
                    "accepted camera callbacks did not establish a positive 100-nanosecond span",
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::HRESULT;

    #[test]
    fn picture_gap_excludes_paused_time_and_resets_after_a_recorded_sample() {
        let start = Instant::now();
        let signals = CaptureSignals::new(start);
        signals.on_sample(0, 333_333); // Preview is not an encoded picture.
        assert_eq!(signals.capture_failure(start + PICTURE_TIMEOUT, None), None);
        assert_eq!(
            signals.capture_failure(start + PICTURE_TIMEOUT, Some(start)),
            Some(CameraFailure::NoPicture),
        );
        let resumed = start + PICTURE_TIMEOUT;
        signals.on_gated_sample(1_000_000, 333_333, resumed + Duration::from_secs(1));
        assert_eq!(
            signals.capture_failure(resumed + PICTURE_TIMEOUT, Some(resumed)),
            None
        );
    }

    #[test]
    fn native_failure_is_visible_even_while_paused() {
        let now = Instant::now();
        let signals = CaptureSignals::new(now);
        signals.on_event(MF_CAPTURE_ENGINE_ERROR, HRESULT(0x80070490_u32 as i32));
        assert_eq!(
            signals.capture_failure(now, None),
            Some(CameraFailure::Stream {
                hresult: Some(0x80070490)
            }),
        );
    }
}
