//! Camera writer sample clock, first-frame placement, and regressions.

use std::time::{Duration, Instant};

use crate::PauseGate;

#[derive(Default)]
pub(super) struct GatedState {
    pub(super) first: Option<(i64, Instant, Duration)>,
    pub(super) last_written_end_hns: Option<i64>,
    #[cfg(all(windows, feature = "capture-windows"))]
    pub(super) last_written_pts: Option<i64>,
    #[cfg(all(windows, feature = "capture-windows"))]
    pub(super) timing_published: bool,
    #[cfg(all(windows, feature = "capture-windows"))]
    pub(super) resume_pending: Option<Instant>,
}

pub(super) fn recording_sample(
    gate: &PauseGate,
    placement: Option<CameraDeviceBracket>,
) -> Option<(Instant, Duration)> {
    let placement = placement?;
    // The full clock bracket must be on the active side of the open edge.
    gate.compact_duration(placement.earliest)?;
    Some((
        placement.midpoint,
        gate.compact_duration(placement.midpoint)?,
    ))
}

pub(super) struct CameraOnlySample {
    pub(super) generation: u64,
    pub(super) captured_at: Instant,
    pub(super) compact: Duration,
}

impl CameraOnlySample {
    pub(super) fn admit(
        gate: &PauseGate,
        generation: u64,
        placement: CameraDeviceBracket,
    ) -> Option<Self> {
        gate.provisional_camera_only_compact_duration(placement.earliest)?;
        Some(Self {
            generation,
            captured_at: placement.midpoint,
            compact: gate.provisional_camera_only_compact_duration(placement.midpoint)?,
        })
    }

    pub(super) fn write<T>(&self, gate: &PauseGate, write: impl FnOnce() -> T) -> Option<T> {
        (gate.camera_only_activation_generation() == Some(self.generation)).then(write)
    }
}

pub(super) fn camera_only_first_pts(state: &GatedState) -> i64 {
    state.last_written_end_hns.unwrap_or(0)
}

pub(super) fn camera_device_instant(
    sampled_at: Instant,
    sampled_after: Instant,
    qpc_ticks: i64,
    qpc_frequency: i64,
    driver_hns: u64,
) -> Option<CameraDeviceBracket> {
    if qpc_ticks < 0 || qpc_frequency <= 0 {
        return None;
    }
    let width = sampled_after.checked_duration_since(sampled_at)?;
    if width > Duration::from_millis(1) {
        return None;
    }
    let now_hns = (i128::from(qpc_ticks) * 10_000_000) / i128::from(qpc_frequency);
    let age_hns = now_hns.checked_sub(i128::from(driver_hns))?;
    // A real resumed camera frame cannot be older than a supported take.
    if !(0..=7_i128 * 24 * 60 * 60 * 10_000_000).contains(&age_hns) {
        return None;
    }
    let age_ns = u64::try_from(age_hns.checked_mul(100)?).ok()?;
    let age = Duration::from_nanos(age_ns);
    Some(CameraDeviceBracket {
        earliest: sampled_at.checked_sub(age)?,
        midpoint: sampled_at.checked_add(width / 2)?.checked_sub(age)?,
    })
}

pub(super) struct CameraDeviceBracket {
    pub(super) earliest: Instant,
    pub(super) midpoint: Instant,
}

pub(super) fn compact_native_time(
    state: &mut GatedState,
    native_hns: i64,
    captured_at: Instant,
    compact: Duration,
) -> Option<i64> {
    let (first_native, first_at, first_compact) =
        *state
            .first
            .get_or_insert((native_hns, captured_at, compact));
    let physical = captured_at.checked_duration_since(first_at)?;
    let active = compact.checked_sub(first_compact)?;
    let paused = physical.checked_sub(active)?;
    let shift_hns = i64::try_from(paused.as_nanos() / 100).ok()?;
    native_hns
        .checked_sub(first_native)
        .and_then(|time| time.checked_sub(shift_hns))
        .filter(|time| *time >= 0)
}

#[cfg(all(windows, feature = "capture-windows"))]
pub(super) fn check_raw_timestamp(compact_pts: i64, previous_pts: Option<i64>) -> Option<()> {
    (compact_pts >= 0 && previous_pts.is_none_or(|pts| compact_pts > pts)).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(windows, feature = "capture-windows"))]
    #[test]
    fn raw_writer_presentation_time_is_monotonic_across_pause() {
        let start = Instant::now();
        let mut state = GatedState::default();
        let first = compact_native_time(&mut state, 100_000, start, Duration::ZERO).unwrap();
        assert_eq!(check_raw_timestamp(first, None), Some(()));
        let before = compact_native_time(
            &mut state,
            430_000,
            start + Duration::from_millis(33),
            Duration::from_millis(33),
        )
        .unwrap();
        let resumed = compact_native_time(
            &mut state,
            10_760_000,
            start + Duration::from_millis(1066),
            Duration::from_millis(66),
        )
        .unwrap();
        assert_eq!((first, before, resumed), (0, 330_000, 660_000));
        assert_eq!(check_raw_timestamp(resumed, Some(before)), Some(()));
        assert_eq!(check_raw_timestamp(before, Some(before)), None);
        assert_eq!(check_raw_timestamp(before, Some(resumed)), None);
        assert_eq!(check_raw_timestamp(-1, None), None);
    }

    #[test]
    fn camera_timestamps_remove_pause_but_reset_for_replacement_device() {
        let at = Instant::now();
        let mut first = GatedState::default();
        assert_eq!(
            compact_native_time(&mut first, 20_000_000, at, Duration::ZERO).unwrap(),
            0
        );
        assert_eq!(
            compact_native_time(
                &mut first,
                21_000_000,
                at + Duration::from_millis(100),
                Duration::from_millis(100)
            )
            .unwrap(),
            1_000_000
        );
        assert_eq!(
            compact_native_time(
                &mut first,
                26_330_000,
                at + Duration::from_millis(633),
                Duration::from_millis(133)
            )
            .unwrap(),
            1_330_000
        );
        let mut replacement = GatedState::default();
        assert_eq!(
            compact_native_time(
                &mut replacement,
                9_000_000,
                at + Duration::from_secs(3),
                Duration::from_secs(1)
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn first_camera_only_frame_starts_at_previous_packet_end() {
        let mut state = GatedState::default();
        assert_eq!(camera_only_first_pts(&state), 0);
        state.last_written_end_hns = Some(1_250_000);
        assert_eq!(camera_only_first_pts(&state), 1_250_000);
    }

    #[test]
    fn driver_qpc_time_excludes_a_sample_queued_before_resume() {
        let callback_at = Instant::now();
        let callback_after = callback_at + Duration::from_micros(200);
        let qpc_ticks = 1_000_000_000_i64;
        let qpc_frequency = 10_000_000_i64;
        let now_hns = 1_000_000_000_u64;
        let stale = camera_device_instant(
            callback_at,
            callback_after,
            qpc_ticks,
            qpc_frequency,
            now_hns - 500_000,
        )
        .unwrap();
        assert_eq!(
            callback_at.duration_since(stale.earliest),
            Duration::from_millis(50)
        );
        assert_eq!(
            stale.midpoint.duration_since(stale.earliest),
            Duration::from_micros(100)
        );
        assert!(stale.earliest < callback_at - Duration::from_millis(20));
        assert!(camera_device_instant(
            callback_at,
            callback_at + Duration::from_millis(2),
            qpc_ticks,
            qpc_frequency,
            now_hns,
        )
        .is_none());
    }
}
