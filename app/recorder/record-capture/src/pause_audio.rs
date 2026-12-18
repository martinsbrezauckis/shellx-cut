//! Audio packet lifetime used by per-stream pause acknowledgements.

use crate::RecordingStream;
#[cfg(feature = "mic")]
use std::sync::atomic::Ordering;
use std::sync::atomic::{AtomicBool, AtomicUsize};
#[cfg(feature = "mic")]
use std::time::{Duration, Instant};

#[cfg(feature = "mic")]
use std::sync::Mutex;

/// Timing proof for one native audio source. Its worker publishes an edge only
/// after the previous instance has retired and the new instance has opened.
#[cfg(feature = "mic")]
#[derive(Default)]
pub(crate) struct AudioSource {
    has_capture_time: AtomicBool,
    has_untimed_packet: AtomicBool,
    failed: AtomicBool,
    restarting: AtomicBool,
    opening: Mutex<AudioOpening>,
}

#[cfg(feature = "mic")]
#[derive(Default)]
struct AudioOpening {
    fresh_at: Option<Instant>,
    reopen_requested_at: Option<Instant>,
}

#[cfg(feature = "mic")]
impl AudioSource {
    pub(crate) fn observe_capture_time(&self, captured_at: Option<Instant>) {
        let seen = if captured_at.is_some() {
            &self.has_capture_time
        } else {
            &self.has_untimed_packet
        };
        seen.store(true, Ordering::Release);
    }

    pub(crate) fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    pub(crate) fn accepts_packets(&self) -> bool {
        !self.restarting.load(Ordering::Acquire) && !self.failed()
    }

    pub(crate) fn fail(&self, gate: &crate::PauseGate, stream: RecordingStream) {
        self.failed.store(true, Ordering::Release);
        gate.note_skipped_audio(stream);
    }

    pub(crate) fn has_reopened(&self) -> bool {
        self.opening
            .lock()
            .is_ok_and(|opening| opening.fresh_at.is_some())
    }

    fn is_fresh_at(&self, opened_at: Instant) -> bool {
        self.opening
            .lock()
            .is_ok_and(|opening| opening.fresh_at == Some(opened_at))
    }

    pub(crate) fn confirm_or_request_reopen(&self, opened_at: Instant) -> bool {
        let Ok(mut opening) = self.opening.lock() else {
            return false;
        };
        if opening.fresh_at == Some(opened_at) {
            return true;
        }
        // An in-flight callback may still hold an earlier gate snapshot.
        if opening.fresh_at.is_none_or(|fresh| fresh < opened_at)
            && opening
                .reopen_requested_at
                .is_none_or(|request| request < opened_at)
        {
            opening.reopen_requested_at = Some(opened_at);
        }
        false
    }
}

#[cfg(feature = "mic")]
pub(crate) enum AudioRestartBoundary {
    Paused,
    Resumed(Instant),
}

#[cfg(feature = "mic")]
pub(crate) enum AudioRestartAction {
    Retire,
    Reopen,
}

/// Driven by the audio owner, independently of picture publication. Missing
/// the entire Pause still requires retiring the old native stream first.
#[cfg(feature = "mic")]
#[derive(Default)]
pub(crate) struct AudioRestart {
    retired: bool,
}

#[cfg(feature = "mic")]
impl AudioRestart {
    pub(crate) fn poll(
        &mut self,
        gate: &crate::PauseGate,
        stream: RecordingStream,
        source: &AudioSource,
        mut change: impl FnMut(AudioRestartAction) -> bool,
    ) {
        if source.failed() {
            return;
        }
        let request = source
            .opening
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .reopen_requested_at
            .take();
        let was_timed = !self.retired && source.has_capture_time.load(Ordering::Acquire);
        if was_timed && request.is_none() {
            return;
        }
        let Some(boundary) = gate.audio_restart_boundary(stream) else {
            return;
        };
        if was_timed
            && !matches!(boundary, AudioRestartBoundary::Resumed(at) if request == Some(at))
        {
            return;
        }
        // A source first selected during Pause still needs its first delivery
        // to acknowledge readiness. The closed gate discards that packet.
        if matches!(boundary, AudioRestartBoundary::Paused)
            && !source.has_untimed_packet.load(Ordering::Acquire)
        {
            return;
        }
        if matches!(boundary, AudioRestartBoundary::Resumed(at) if source.is_fresh_at(at)) {
            return;
        }
        if !self.retired {
            source.restarting.store(true, Ordering::Release);
            if !change(AudioRestartAction::Retire) {
                source.fail(gate, stream);
                return;
            }
            self.retired = true;
        }
        if let AudioRestartBoundary::Resumed(at) = boundary {
            if !change(AudioRestartAction::Reopen) {
                source.fail(gate, stream);
                return;
            }
            self.retired = false;
            source
                .opening
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .fresh_at = Some(at);
            source.restarting.store(false, Ordering::Release);
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct AudioWrites {
    microphone: AtomicUsize,
    system: AtomicUsize,
    microphone_skipped: AtomicBool,
    system_skipped: AtomicBool,
}

impl AudioWrites {
    pub(crate) fn counter(&self, stream: RecordingStream) -> Option<&AtomicUsize> {
        match stream {
            RecordingStream::MicrophoneAudio => Some(&self.microphone),
            RecordingStream::SystemAudio => Some(&self.system),
            _ => None,
        }
    }

    pub(crate) fn capture_time_skipped(&self, stream: RecordingStream) -> Option<&AtomicBool> {
        match stream {
            RecordingStream::MicrophoneAudio => Some(&self.microphone_skipped),
            RecordingStream::SystemAudio => Some(&self.system_skipped),
            _ => None,
        }
    }
}

/// One audio packet, including its append/write, observed against the gate.
/// The final drop lets the stream owner acknowledge a closed gate safely.
#[cfg(feature = "mic")]
pub(crate) struct PauseAudioPacket<'a> {
    pub(crate) counter: &'a AtomicUsize,
    pub(crate) paused: bool,
}

#[cfg(feature = "mic")]
impl PauseAudioPacket<'_> {
    pub(crate) fn is_paused(&self) -> bool {
        self.paused
    }
}

#[cfg(feature = "mic")]
impl Drop for PauseAudioPacket<'_> {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(feature = "mic")]
#[derive(Clone, Copy)]
pub(crate) enum AudioPacketTime {
    Captured(Instant),
    Arrived(Instant),
}

#[cfg(feature = "mic")]
impl AudioPacketTime {
    pub(crate) fn instant(self) -> Instant {
        match self {
            Self::Captured(at) | Self::Arrived(at) => at,
        }
    }
}

#[cfg(feature = "mic")]
pub(crate) struct WallAudioPacket {
    pub(crate) skip: usize,
    pub(crate) gap: u64,
    pub(crate) end: u64,
    pub(crate) sparse_gap: u64,
}

#[cfg(feature = "mic")]
impl WallAudioPacket {
    /// Place the admitted suffix at its original wall-clock frame. Gaps are
    /// silence on that clock, so the existing WAV pause cut also removes the
    /// wall time of rejected packets. An arrival anchors a packet at or after
    /// the previous packet's end so callbacks delivered in a burst retain PCM.
    pub(crate) fn place(
        origin: Instant,
        opened_at: Instant,
        time: AudioPacketTime,
        frames: usize,
        rate: u32,
        next: u64,
    ) -> Option<Self> {
        Self::place_with_jitter(origin, opened_at, time, frames, rate, next, 0)
    }

    pub(crate) fn place_with_jitter(
        origin: Instant,
        opened_at: Instant,
        time: AudioPacketTime,
        frames: usize,
        rate: u32,
        next: u64,
        jitter_frames: u64,
    ) -> Option<Self> {
        let captured_at = time.instant();
        let before = opened_at.max(origin).saturating_duration_since(captured_at);
        let prefix = (before.as_nanos() * u128::from(rate)).div_ceil(1_000_000_000);
        let skip = usize::try_from(prefix).unwrap_or(usize::MAX).min(frames);
        if skip == frames || rate == 0 {
            return None;
        }
        let offset = origin.checked_duration_since(captured_at).map_or_else(
            || i128::try_from(captured_at.duration_since(origin).as_nanos()).ok(),
            |before| i128::try_from(before.as_nanos()).ok().map(|ns| -ns),
        )?;
        let first = u64::try_from(
            (offset * i128::from(rate) + skip as i128 * 1_000_000_000 + 500_000_000)
                .div_euclid(1_000_000_000),
        )
        .ok()?;
        // Only smooth placement after trimming against the actual open
        // edge. Never recover even one sample from the rejected prefix.
        let first = if skip == 0 && first.abs_diff(next) <= jitter_frames {
            next
        } else {
            first
        };
        let skip = match time {
            AudioPacketTime::Captured(_) => {
                skip.checked_add(usize::try_from(next.saturating_sub(first)).ok()?)?
            }
            AudioPacketTime::Arrived(_) => skip,
        };
        let kept = frames.checked_sub(skip)?;
        (kept != 0).then_some(Self {
            skip,
            gap: first.saturating_sub(next),
            end: first.max(next).saturating_add(kept as u64),
            sparse_gap: 0,
        })
    }

    /// Keep a numeric record for silence before the gate reopened. The
    /// projection still sees the original wall frame numbers.
    pub(crate) fn sparsify_before_open(
        &mut self,
        origin: Instant,
        opened: Instant,
        rate: u32,
        next: u64,
    ) {
        // The first packet can have a sub-millisecond offset even at Start.
        if next == 0 {
            return;
        }
        let ns = opened.saturating_duration_since(origin).as_nanos();
        let open_frame = u64::try_from((ns * u128::from(rate) + 500_000_000) / 1_000_000_000)
            .unwrap_or(u64::MAX);
        self.sparse_gap = self.gap.min(open_frame.saturating_sub(next));
        self.gap -= self.sparse_gap;
    }

    /// System WAVs already carry a millisecond first-packet offset.
    pub(crate) fn offset_ms(origin: Instant, opened: Instant, captured: Instant) -> u64 {
        u64::try_from(
            captured
                .max(opened)
                .saturating_duration_since(origin)
                .as_millis(),
        )
        .unwrap_or(u64::MAX)
    }

    pub(crate) fn frame_duration(frames: usize, rate: u32) -> Duration {
        Duration::from_nanos(
            u64::try_from((frames as u128 * 1_000_000_000).div_ceil(u128::from(rate)))
                .unwrap_or(u64::MAX),
        )
    }
}
