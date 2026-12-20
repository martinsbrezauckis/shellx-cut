//! Read access to the coordinator's clock; native workers never own pause time.

use crate::pause_audio::AudioWrites;
#[cfg(feature = "mic")]
use crate::pause_audio::PauseAudioPacket;
#[cfg(feature = "mic")]
use crate::pause_audio::{AudioPacketTime, AudioRestartBoundary, AudioSource};
use crate::{
    LogicalSessionClock, RecordingStream, SessionPhase, SessionTransition, SessionTransitionResult,
};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

mod portal_consent;
mod resume_activation;
use resume_activation::ActivationState;
pub(crate) use resume_activation::CameraOnlyEdge;
#[cfg(any(
    test,
    all(target_os = "linux", feature = "capture-linux"),
    all(target_os = "macos", feature = "capture-macos"),
    all(windows, feature = "capture-windows")
))]
pub(crate) use resume_activation::CameraOnlyJournal;
// Only the private tests pause a callback inside the admission decision; a
// build without them leaves this re-export unused.
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use resume_activation::IN_ADMISSION_DECISION;

const CLOSED: u8 = 1;
const MICROPHONE_MUTED: u8 = 2;
const SYSTEM_MUTED: u8 = 4;

#[derive(Debug)]
struct State {
    admission: AtomicU8,
    audio: AudioWrites,
    snapshot: RwLock<Snapshot>,
}

#[derive(Debug, Clone)]
struct Snapshot {
    clock: LogicalSessionClock,
    last_recording_started_at: Option<Instant>,
    audio_opened_at: Option<Instant>,
    audio_resumed: bool,
    closed_at: Option<Instant>,
    resume_probe_at: Option<Instant>,
    portal_consent_generation: Option<u64>,
    portal_consent_approved_at: Option<(u64, Instant)>,
    terminal: bool,
    activation: ActivationState,
}

impl Snapshot {
    fn observation_at(&self, at: Instant) -> Instant {
        if self.clock.phase() == SessionPhase::Recording {
            self.resume_probe_at
                .or(self.closed_at)
                .map_or(at, |edge| at.min(edge))
        } else {
            at
        }
    }

    fn probe_running(&self) -> bool {
        self.resume_probe_at.is_some() && self.closed_at.is_none() && !self.terminal
    }
}

/// Cheap, cloneable read handle for every stream of one recording.
///
/// Only the coordinator opens it; its close-only control token can seal it
/// before slow storage work. `is_paused` is an atomic load for
/// audio callbacks; `compact` reads a clock snapshot for event/frame timestamps.
/// Preparing, pausing, resuming and stopped are closed too: no captured content
/// may be persisted until all selected streams have acknowledged readiness.
#[derive(Debug, Clone)]
pub struct PauseGate(Arc<State>);

impl PauseGate {
    pub(crate) fn new(clock: LogicalSessionClock) -> Self {
        Self(Arc::new(State {
            admission: AtomicU8::new(CLOSED),
            audio: AudioWrites::default(),
            snapshot: RwLock::new(Snapshot {
                clock,
                last_recording_started_at: None,
                audio_opened_at: None,
                audio_resumed: false,
                closed_at: None,
                resume_probe_at: None,
                portal_consent_generation: None,
                portal_consent_approved_at: None,
                terminal: false,
                activation: ActivationState::default(),
            }),
        }))
    }

    /// Whether a writer must replace captured sound with zeros / drop content.
    /// A camera acknowledgement means its writer is sealed, not its device shut.
    pub fn is_paused(&self) -> bool {
        self.0.admission.load(Ordering::Acquire) & CLOSED != 0
    }

    /// A selected audio identity may remain registered after the person turns
    /// that stream off at a cut; the native owner can then stay sealed.
    pub fn audio_is_muted(&self, stream: RecordingStream) -> bool {
        let bit = match stream {
            RecordingStream::MicrophoneAudio => MICROPHONE_MUTED,
            RecordingStream::SystemAudio => SYSTEM_MUTED,
            _ => return false,
        };
        self.0.admission.load(Ordering::Acquire) & bit != 0
    }

    /// Milliseconds on the coordinator's compact clock, or no timestamp while
    /// closed. Late events before the current active interval are also refused;
    /// in particular a paused key/click cannot enter the take after Resume.
    pub fn compact(&self, at: Instant) -> Option<u64> {
        self.compact_duration(at)
            .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
    }

    /// Timestamp a stream only while it is still part of the take. Camera-only
    /// Resume ends screen-derived input at the Pause cut permanently.
    pub fn compact_for_stream(&self, stream: RecordingStream, at: Instant) -> Option<u64> {
        if matches!(
            stream,
            RecordingStream::ScreenVideo | RecordingStream::InputEvents
        ) && self.screen_is_retired()
        {
            return None;
        }
        self.compact(at)
    }

    /// The same compact timestamp without millisecond rounding. Native media
    /// writers use this to retain precise frame spacing across fractional pauses.
    pub fn compact_duration(&self, at: Instant) -> Option<Duration> {
        if self.is_paused() {
            return None;
        }
        let snapshot = self.0.snapshot.read().ok()?;
        if self.is_paused() || at < snapshot.last_recording_started_at? {
            return None;
        }
        snapshot.clock.timestamp_at(at)
    }

    /// Exact Start or final ResumeReady instant, only while the gate is open.
    pub fn active_since(&self) -> Option<Instant> {
        let snapshot = self.0.snapshot.read().ok()?;
        (!self.is_paused())
            .then_some(snapshot.last_recording_started_at)
            .flatten()
    }

    /// Audio waits for publication even when the picture keeps an earlier seam.
    #[cfg(feature = "mic")]
    pub(crate) fn audio_active_since(&self) -> Option<Instant> {
        let snapshot = self.0.snapshot.read().ok()?;
        if self.is_paused() {
            return None;
        }
        snapshot.audio_opened_at
    }

    #[cfg(feature = "mic")]
    pub(crate) fn audio_restart_boundary(
        &self,
        stream: RecordingStream,
    ) -> Option<AudioRestartBoundary> {
        let snapshot = self.0.snapshot.read().ok()?;
        if snapshot.terminal {
            return None;
        }
        if self.is_paused() {
            snapshot.closed_at.map(|_| AudioRestartBoundary::Paused)
        } else if snapshot.audio_resumed && !self.audio_is_muted(stream) {
            snapshot.audio_opened_at.map(AudioRestartBoundary::Resumed)
        } else {
            None
        }
    }

    /// Place timestamped packets by capture time. After Resume, arrival can
    /// place a packet only when its source has discarded the old native buffers.
    #[cfg(feature = "mic")]
    pub(crate) fn timed_audio_packet<T>(
        &self,
        stream: RecordingStream,
        received_at: Instant,
        captured_at: Option<Instant>,
        source: Option<&AudioSource>,
        place: impl FnOnce(Instant, AudioPacketTime) -> Option<T>,
    ) -> Option<T> {
        self.timed_audio_packet_with_resume(
            stream,
            received_at,
            captured_at,
            source,
            |opened, time, _| place(opened, time),
        )
    }

    #[cfg(feature = "mic")]
    pub(crate) fn timed_audio_packet_with_resume<T>(
        &self,
        stream: RecordingStream,
        received_at: Instant,
        captured_at: Option<Instant>,
        source: Option<&AudioSource>,
        place: impl FnOnce(Instant, AudioPacketTime, bool) -> Option<T>,
    ) -> Option<T> {
        let (opened_at, resumed) = {
            let snapshot = self.0.snapshot.read().ok()?;
            if self.is_paused() || self.audio_is_muted(stream) {
                return None;
            }
            (snapshot.audio_opened_at?, snapshot.audio_resumed)
        };
        if source.is_some_and(|source| !source.accepts_packets()) {
            return None;
        }
        let time = match captured_at {
            Some(captured_at) => AudioPacketTime::Captured(captured_at),
            None => {
                received_at.checked_duration_since(opened_at)?;
                if resumed
                    && !source.is_some_and(|source| source.confirm_or_request_reopen(opened_at))
                {
                    self.note_skipped_audio(stream);
                    return None;
                }
                AudioPacketTime::Arrived(received_at)
            }
        };
        place(opened_at, time, resumed)
    }

    #[cfg(feature = "mic")]
    pub(crate) fn note_skipped_audio(&self, stream: RecordingStream) {
        if let Some(skipped) = self.0.audio.capture_time_skipped(stream) {
            skipped.store(true, Ordering::Relaxed);
        }
    }

    /// One saved-take note for each source whose untimestamped sound was skipped.
    pub fn audio_capture_time_notes(&self) -> Vec<&'static str> {
        [
            (
                RecordingStream::MicrophoneAudio,
                crate::capture_notes::MICROPHONE_RESUME_SOUND_SKIPPED,
            ),
            (
                RecordingStream::SystemAudio,
                crate::capture_notes::SYSTEM_RESUME_SOUND_SKIPPED,
            ),
        ]
        .into_iter()
        .filter_map(|(stream, note)| {
            self.0
                .audio
                .capture_time_skipped(stream)?
                .load(Ordering::Relaxed)
                .then_some(note)
        })
        .collect()
    }

    /// Last exact gate-open instant, retained across closure and terminal Stop.
    /// A delayed worker can therefore bound a run it never observed while open.
    pub fn last_recording_started_at(&self) -> Option<Instant> {
        self.0.snapshot.read().ok()?.last_recording_started_at
    }

    /// Full take time after a screen retirement. The screen checkpoint manifest
    /// ends at the cut, while this shared clock still accounts for every later
    /// camera/sound Pause and Resume.
    pub fn logical_elapsed_ms_at(&self, at: Instant) -> u64 {
        let (clock, at) = self.clock_at(at);
        u64::try_from(clock.logical_elapsed_at(at).as_millis()).unwrap_or(u64::MAX)
    }

    /// Original Pause/active Stop instant, retained until the next opening.
    /// Preparing and an open gate have no close edge. The edge is published
    /// before the closed flag, so a reader never observes incomplete metadata.
    pub fn closed_at(&self) -> Option<Instant> {
        let snapshot = self.0.snapshot.read().ok()?;
        self.is_paused().then_some(snapshot.closed_at).flatten()
    }

    /// After closing the gate, an audio worker waits for its in-flight packet
    /// to finish before sending PauseSealed. This is not device readiness proof:
    /// the worker still owns its lifetime/failure checks and its acknowledgement.
    /// Non-audio stream identities always return false.
    pub fn audio_is_quiescent(&self, stream: RecordingStream) -> bool {
        self.0.admission.load(Ordering::SeqCst) & CLOSED != 0
            && self
                .0
                .audio
                .counter(stream)
                .is_some_and(|count| count.load(Ordering::SeqCst) == 0)
    }

    #[cfg(feature = "mic")]
    pub(crate) fn begin_audio_packet(&self, stream: RecordingStream) -> PauseAudioPacket<'_> {
        let paused = self.begin_audio_packet_raw(stream);
        PauseAudioPacket {
            counter: self.0.audio.counter(stream).expect("audio stream identity"),
            paused,
        }
    }

    // The native tap pairs these across its callback ABI, without allocating or
    // depending on Rust atomic layout. Sequential ordering prevents an ack from
    // missing a packet that has already observed an open gate.
    #[cfg(feature = "mic")]
    pub(crate) fn begin_audio_packet_raw(&self, stream: RecordingStream) -> bool {
        self.0
            .audio
            .counter(stream)
            .expect("audio stream identity")
            .fetch_add(1, Ordering::SeqCst);
        let muted = match stream {
            RecordingStream::MicrophoneAudio => MICROPHONE_MUTED,
            RecordingStream::SystemAudio => SYSTEM_MUTED,
            _ => unreachable!("audio stream identity"),
        };
        self.0.admission.load(Ordering::SeqCst) & (CLOSED | muted) != 0
    }

    #[cfg(all(target_os = "macos", feature = "capture-macos"))]
    pub(crate) fn end_audio_packet_raw(&self, stream: RecordingStream) {
        if let Some(counter) = self.0.audio.counter(stream) {
            counter.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Install a complete audio choice while the shared gate remains closed.
    /// Callbacks observe closure and per-stream silence in one atomic read.
    pub(crate) fn install_paused_audio(&self, microphone: bool, system: bool) -> bool {
        let snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.terminal || !self.is_paused() {
            return false;
        }
        let microphone = if microphone { 0 } else { MICROPHONE_MUTED };
        let system = if system { 0 } else { SYSTEM_MUTED };
        self.0
            .admission
            .store(CLOSED | microphone | system, Ordering::SeqCst);
        true
    }

    pub(crate) fn close_at(&self, at: Instant) -> bool {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.terminal || (self.is_paused() && !snapshot.probe_running()) {
            return false;
        }
        snapshot.activation.note_camera_only_pause(at);
        snapshot.closed_at = Some(at);
        self.0.admission.fetch_or(CLOSED, Ordering::SeqCst);
        true
    }

    pub(crate) fn closer(&self) -> PauseGateCloser {
        PauseGateCloser(self.clone())
    }

    fn close_terminal_at(&self, at: Instant) -> bool {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if snapshot.terminal {
            return false;
        }
        snapshot.terminal = true;
        if !self.is_paused() || snapshot.resume_probe_at.is_some() && snapshot.closed_at.is_none() {
            snapshot.closed_at = Some(at);
        }
        // The latch and publication share this lock. Once Stop is exposed,
        // neither a delayed Start nor a final ResumeReady can reopen capture.
        self.0.admission.fetch_or(CLOSED, Ordering::SeqCst);
        true
    }

    pub(crate) fn transition_at(
        &self,
        edge: SessionTransition,
        at: Instant,
    ) -> SessionTransitionResult {
        let mut snapshot = self
            .0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let observed_at = snapshot.observation_at(at);
        let result = snapshot.clock.apply_at(edge, observed_at);
        if result.changed() {
            if edge == SessionTransition::Start && !snapshot.terminal {
                self.open_recording(&mut snapshot, at);
            } else if snapshot.clock.phase() != SessionPhase::Recording {
                snapshot.resume_probe_at = None;
            }
        }
        result
    }

    fn open_recording(&self, snapshot: &mut Snapshot, at: Instant) {
        let is_resume = snapshot.last_recording_started_at.is_some();
        snapshot.last_recording_started_at = Some(at);
        snapshot.resume_probe_at = None;
        snapshot.closed_at = None;
        self.0.admission.fetch_and(!CLOSED, Ordering::SeqCst);
        // Audio readers of the open flag still take this same snapshot lock.
        // Sample after publication so a stalled publisher cannot backdate it.
        snapshot.audio_resumed = is_resume;
        snapshot.audio_opened_at = Some(if is_resume {
            Instant::now().max(at)
        } else {
            at
        });
    }

    pub(crate) fn clock_at(&self, at: Instant) -> (LogicalSessionClock, Instant) {
        let snapshot = self
            .0
            .snapshot
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (snapshot.clock.clone(), snapshot.observation_at(at))
    }

    pub(crate) fn phase(&self) -> SessionPhase {
        self.0
            .snapshot
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clock
            .phase()
    }

    pub(crate) fn accept_post_close_elapsed(&self, elapsed: Duration) -> bool {
        self.0
            .snapshot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clock
            .accept_post_close_elapsed(elapsed)
    }

    pub(crate) fn independent_copy(&self) -> Self {
        let snapshot = self
            .0
            .snapshot
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Self(Arc::new(State {
            admission: AtomicU8::new(self.0.admission.load(Ordering::Acquire)),
            audio: AudioWrites::default(),
            snapshot: RwLock::new(snapshot.clone()),
        }))
    }
}

/// Close-only authority for control owners, sharing the workers' gate.
/// It cannot advance the logical clock, acknowledge a worker or reopen capture.
#[derive(Debug, Clone)]
pub struct PauseGateCloser(PauseGate);

impl PauseGateCloser {
    /// Seal an open gate at the admitted Pause press before waiting for storage.
    /// Returns false if already closed (including Preparing and Stopped).
    /// The caller must serialize control admission and check worker registration
    /// first, then commit Pause on the coordinator or terminalize on failure.
    pub fn close_for_pause_at(&self, at: Instant) -> bool {
        self.0.close_at(at)
    }

    /// Permanently seal this take without waiting for timeline or storage locks.
    /// Returns true only for the first terminal close, even if already paused.
    /// Existing clock/open/close facts stay intact; an active run closes at `at`.
    /// All later clock publications are refused under this same gate lock.
    /// Logical coordinator catch-up and native shutdown still belong to callers.
    pub fn close_terminal_at(&self, at: Instant) -> bool {
        self.0.close_terminal_at(at)
    }

    /// Permanently seal the gate BEFORE exposing the take's physical Stop flag.
    /// Every producer of this shared stop signal must use this operation or
    /// close_terminal_at before storing true. Raw AtomicBool stores cannot be
    /// intercepted or made safe by checking the flag before clock publication.
    /// Independent per-device/keepalive stop flags must not terminate this gate.
    pub fn close_terminal_and_stop_at(&self, stop: &AtomicBool, at: Instant) -> bool {
        let first = self.close_terminal_at(at);
        stop.store(true, Ordering::Release);
        first
    }
}
