use super::device::MicRecordingGate;
#[cfg(target_os = "linux")]
use cpal::InputCallbackInfo;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::time::Duration;
use std::time::Instant;

#[cfg(target_os = "linux")]
pub(super) struct FirstPacketTiming<'a> {
    pub(super) info: &'a InputCallbackInfo,
    pub(super) samples: usize,
    pub(super) channels: u16,
    pub(super) sample_rate: u32,
    pub(super) has_recording_gate: bool,
}

pub(super) fn record_peak(peak: &AtomicU32, sample: i16) {
    peak.fetch_max(i32::from(sample).unsigned_abs(), Ordering::Relaxed);
}

#[cfg(target_os = "linux")]
pub(super) fn mark_first_packet(
    ready: &AtomicBool,
    first_packet_offset_ms: &AtomicU64,
    origin: Instant,
    timing: FirstPacketTiming<'_>,
) {
    ready.store(true, Ordering::Relaxed);
    let callback_elapsed = origin.elapsed();
    let stamp = timing.info.timestamp();
    let capture_lag = stamp.callback.duration_since(&stamp.capture);
    let packet_duration = u64::try_from(timing.samples)
        .ok()
        .filter(|samples| timing.channels != 0 && samples % u64::from(timing.channels) == 0)
        .and_then(|samples| samples.checked_div(u64::from(timing.channels)))
        .filter(|_| timing.sample_rate != 0)
        .and_then(|frames| {
            u64::try_from(u128::from(frames) * 1_000_000_000 / u128::from(timing.sample_rate)).ok()
        })
        .map(Duration::from_nanos);
    let elapsed_ms = initial_audio_padding_ms(
        callback_elapsed,
        capture_lag,
        packet_duration,
        timing.has_recording_gate,
    );
    let _ = first_packet_offset_ms.compare_exchange(
        u64::MAX,
        elapsed_ms,
        Ordering::Relaxed,
        Ordering::Relaxed,
    );
}

#[cfg(not(target_os = "linux"))]
pub(super) fn mark_first_packet(
    ready: &AtomicBool,
    first_packet_offset_ms: &AtomicU64,
    origin: Instant,
) {
    ready.store(true, Ordering::Relaxed);
    let elapsed_ms = u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX);
    let _ = first_packet_offset_ms.compare_exchange(
        u64::MAX,
        elapsed_ms,
        Ordering::Relaxed,
        Ordering::Relaxed,
    );
}

/// Place the first *sample* on the shared recording clock. CPAL's ALSA
/// callback may deliver a whole packet after its samples were captured. Near
/// stream start its capture timestamp can be unavailable; that packet's frame
/// count gives a bounded estimate for the older first sample. A previously
/// armed microphone gate may deliver pre-arm samples, and keeps its existing
/// callback clock until that prefix has its own trim policy.
#[cfg(target_os = "linux")]
fn initial_audio_padding_ms(
    callback_elapsed: Duration,
    capture_lag: Option<Duration>,
    packet_duration: Option<Duration>,
    has_recording_gate: bool,
) -> u64 {
    let first_sample_elapsed = if has_recording_gate {
        callback_elapsed
    } else {
        callback_elapsed.saturating_sub(capture_lag.or(packet_duration).unwrap_or_default())
    };
    u64::try_from(first_sample_elapsed.as_millis()).unwrap_or(u64::MAX)
}

/// Report the live native callback immediately, but withhold durable samples
/// until a standalone owner has armed its recording clock.
pub(super) fn capture_origin(
    ready: &AtomicBool,
    recording_gate: Option<&Arc<MicRecordingGate>>,
    fallback: Instant,
) -> Option<Instant> {
    ready.store(true, Ordering::Relaxed);
    recording_gate.map_or(Some(fallback), |gate| gate.origin())
}

#[cfg(all(test, target_os = "linux"))]
mod linux_first_packet_tests {
    use std::time::Duration;

    // Both first-sample assertions were RED against callback-arrival padding.
    // The GNOME 46 s take measured picture-minus-sound -81.396 ms against 80.
    use super::initial_audio_padding_ms;

    #[test]
    fn ordinary_capture_uses_first_sample_time_when_cpal_timestamp_is_valid() {
        assert_eq!(
            initial_audio_padding_ms(
                Duration::from_millis(80),
                Some(Duration::from_millis(43)),
                Some(Duration::from_millis(42)),
                false,
            ),
            37
        );
        // A warmed stream can deliver pre-arm samples. Preserve the gate path
        // until its prefix is explicitly trimmed against the armed origin.
        assert_eq!(
            initial_audio_padding_ms(
                Duration::from_millis(80),
                Some(Duration::from_millis(43)),
                Some(Duration::from_millis(42)),
                true,
            ),
            80
        );
    }

    #[test]
    fn invalid_start_timestamp_falls_back_to_real_first_packet_duration() {
        assert_eq!(
            initial_audio_padding_ms(
                Duration::from_micros(41_088),
                None,
                Some(Duration::from_micros(42_041)),
                false,
            ),
            0
        );
        assert_eq!(
            initial_audio_padding_ms(Duration::from_millis(80), None, None, false),
            80
        );
    }
}

#[cfg(not(windows))]
/// Keep the first native callback clock paired with an Instant that was
/// sampled before the device could call us. Delivery delays can only make
/// this mapping earlier, including if this thread stalls across Resume.
pub(super) struct CaptureTimestamp {
    before_build: Instant,
    first_callback: Option<cpal::StreamInstant>,
    #[cfg(target_os = "linux")]
    raw_before_build: Option<u64>,
}

#[cfg(not(windows))]
impl CaptureTimestamp {
    pub(super) fn new() -> Self {
        Self {
            before_build: Instant::now(),
            first_callback: None,
            #[cfg(target_os = "linux")]
            raw_before_build: monotonic_raw_ns(),
        }
    }

    pub(super) fn capture_time(
        &mut self,
        info: &cpal::InputCallbackInfo,
        delivered_at: Instant,
    ) -> Option<Instant> {
        let stamp = info.timestamp();
        let first = self.first_callback.get_or_insert(stamp.callback);
        let since_first = stamp.capture.duration_since(first)?;
        let lag = stamp.callback.duration_since(&stamp.capture)?;
        let lower = self.before_build.checked_add(since_first)?;
        #[cfg(target_os = "linux")]
        let lower = {
            // ALSA may report MONOTONIC_RAW while Instant uses MONOTONIC.
            // Use the earlier mapping so drift cannot move PCM across Resume.
            let before = Instant::now();
            let raw = self
                .raw_before_build?
                .checked_add(u64::try_from(since_first.as_nanos()).ok()?)?;
            let age = monotonic_raw_ns()?.checked_sub(raw)?;
            lower.min(before.checked_sub(Duration::from_nanos(age))?)
        };
        Some(lower.min(delivered_at.checked_sub(lag)?))
    }
}

#[cfg(target_os = "linux")]
fn monotonic_raw_ns() -> Option<u64> {
    let mut stamp = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &mut stamp) } != 0 {
        return None;
    }
    u64::try_from(stamp.tv_sec)
        .ok()?
        .checked_mul(1_000_000_000)?
        .checked_add(u64::try_from(stamp.tv_nsec).ok()?)
}

#[cfg(windows)]
pub(super) struct CaptureTimestamp(WasapiClock<cpal::StreamInstant>);

#[cfg(windows)]
impl CaptureTimestamp {
    pub(super) fn new() -> Self {
        Self(WasapiClock::new(Instant::now()))
    }

    pub(super) fn capture_time(
        &mut self,
        info: &cpal::InputCallbackInfo,
        delivered_at: Instant,
    ) -> Option<Instant> {
        let stamp = info.timestamp();
        self.0.project(
            stamp.capture,
            stamp.callback,
            delivered_at,
            cpal::StreamInstant::duration_since,
        )
    }
}

/// WASAPI GetBuffer timestamps the first sample. IAudioClock::GetPosition
/// can start at zero and repeat across packets, so its lag is not a clock
/// for placing PCM. Pair the first sample with an earlier Instant, before
/// stream creation, so a late callback cannot advance sound across Resume.
#[cfg(windows)]
pub(super) struct WasapiClock<T> {
    before_build: Instant,
    first: Option<T>,
    previous: Option<T>,
}

#[cfg(windows)]
impl<T: Copy + Ord> WasapiClock<T> {
    pub(super) fn new(before_build: Instant) -> Self {
        Self {
            before_build,
            first: None,
            previous: None,
        }
    }

    pub(super) fn project(
        &mut self,
        capture: T,
        callback: T,
        delivered_at: Instant,
        duration_since: impl Fn(&T, &T) -> Option<std::time::Duration>,
    ) -> Option<Instant> {
        // An absent capture stamp can appear as zero beside a live clock.
        // Leave unusable packets to the gate's untimed/reopen policy.
        if self.previous.is_some_and(|last| capture <= last)
            || (self.first.is_none() && callback == capture)
            || duration_since(&callback, &capture).is_some_and(|lag| {
                lag > std::time::Duration::from_secs(super::stream::MIC_PENDING_SECONDS)
            })
        {
            return None;
        }
        let first = self.first.get_or_insert(capture);
        let at = self
            .before_build
            .checked_add(duration_since(&capture, first)?)?;
        if at > delivered_at {
            return None;
        }
        self.previous = Some(capture);
        Some(at)
    }
}
