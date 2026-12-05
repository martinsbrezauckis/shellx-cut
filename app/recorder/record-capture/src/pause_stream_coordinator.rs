//! Deterministic acknowledgement coordination for future pause/resume workers.
//!
//! This module owns no native stream, thread, or server registry. It produces a
//! boundary command for every accepted pause or resume request and advances the
//! logical clock only after the caller reports the required acknowledgements.

use crate::{
    AcknowledgementRejection, AcknowledgementResult, BoundaryRequestResult, LogicalSessionClock,
    PauseGate, PauseGateCloser, PauseStreamCoordinatorStatus, PendingStreamBoundary,
    SelectedCaptureStreams, SessionPhase, SessionTransition, SessionTransitionResult,
    StreamAcknowledgement, StreamBoundary, StreamBoundaryKind, StreamRefusal,
};
use record_recovery::RecordingStream;
mod camera_only;
mod helpers;
mod resume_activation;
mod settings_cut;
use helpers::{duration_millis, generation_rejection, ignored_request};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
struct PendingBoundary {
    boundary: StreamBoundary,
    acknowledged: BTreeSet<RecordingStream>,
}

/// A logical pause/resume coordinator with no media or worker ownership.
///
/// A successful pause request freezes [`LogicalSessionClock`] immediately, then
/// waits for every selected stream to seal. A successful resume request remains
/// timestamp-silent until every selected stream reports readiness. `Stop` clears
/// any pending boundary and is terminal in every phase.
#[derive(Debug)]
pub struct PauseStreamCoordinator {
    streams: SelectedCaptureStreams,
    gate: PauseGate,
    latest_generation: u64,
    pending: Option<PendingBoundary>,
    last_resume_refusal: Option<StreamRefusal>,
}

impl PauseStreamCoordinator {
    /// Create a coordinator in `Preparing` with its immutable stream selection.
    pub fn new(streams: SelectedCaptureStreams, active_duration_budget: Option<Duration>) -> Self {
        let clock = LogicalSessionClock::new(active_duration_budget);
        let gate = PauseGate::new(clock);
        Self {
            streams,
            gate,
            latest_generation: 0,
            pending: None,
            last_resume_refusal: None,
        }
    }

    /// Start logical timestamp issuance after capture setup has independently
    /// succeeded. This does not fabricate any worker readiness acknowledgement.
    pub fn start_at(&mut self, at: Instant) -> SessionTransitionResult {
        self.gate.transition_at(SessionTransition::Start, at)
    }

    /// Start logical timestamp issuance using the local monotonic clock.
    pub fn start(&mut self) -> SessionTransitionResult {
        self.start_at(Instant::now())
    }

    /// Request a pause boundary and immediately disable timestamp issuance.
    pub fn request_pause_at(&mut self, at: Instant) -> BoundaryRequestResult {
        self.request_boundary_at(StreamBoundaryKind::Pause, at, None, false)
    }

    /// Request a resume boundary. Timestamp issuance remains disabled until all
    /// selected streams explicitly report readiness for its generation.
    pub fn request_resume_at(&mut self, at: Instant) -> BoundaryRequestResult {
        self.request_boundary_at(StreamBoundaryKind::Resume, at, None, false)
    }

    /// Keep a selected stream in the activation barrier for this attempt only.
    pub fn request_resume_with_camera_retirement_at(
        &mut self,
        at: Instant,
    ) -> BoundaryRequestResult {
        self.request_boundary_at(
            StreamBoundaryKind::Resume,
            at,
            Some(record_recovery::RecordingStream::CameraVideo),
            false,
        )
    }

    /// Apply one stream acknowledgement at a caller-supplied monotonic instant.
    pub fn acknowledge_at(
        &mut self,
        acknowledgement: StreamAcknowledgement,
        at: Instant,
    ) -> AcknowledgementResult {
        if self.phase().is_terminal() {
            return AcknowledgementResult::Rejected(AcknowledgementRejection::Stopped);
        }

        let stream = acknowledgement.stream();
        if !self.streams.contains(stream) {
            return AcknowledgementResult::Rejected(AcknowledgementRejection::UnknownStream {
                stream,
            });
        }

        let Some(pending) = self.pending.as_ref() else {
            return AcknowledgementResult::Rejected(
                self.no_pending_rejection(acknowledgement.generation()),
            );
        };
        let expected_generation = pending.boundary.generation;
        let received_generation = acknowledgement.generation();
        if received_generation != expected_generation {
            return AcknowledgementResult::Rejected(generation_rejection(
                expected_generation,
                received_generation,
            ));
        }

        let expected_kind = pending.boundary.kind;
        let received_kind = acknowledgement.kind();
        if received_kind != expected_kind {
            return AcknowledgementResult::Rejected(AcknowledgementRejection::WrongBoundary {
                expected: expected_kind,
                received: received_kind,
            });
        }

        if acknowledgement.is_refusal() {
            if pending.acknowledged.contains(&stream) {
                return AcknowledgementResult::Rejected(
                    AcknowledgementRejection::DuplicateStream {
                        stream,
                        generation: received_generation,
                    },
                );
            }
            return self.handle_resume_refusal(stream, received_generation, at);
        }

        let completed_boundary = match self.record_acknowledgement(stream, received_generation) {
            Ok(completed_boundary) => completed_boundary,
            Err(rejection) => return AcknowledgementResult::Rejected(rejection),
        };
        if completed_boundary {
            self.complete_boundary(expected_kind, at);
        }
        AcknowledgementResult::Accepted {
            phase: self.phase(),
            completed_boundary,
        }
    }

    /// Apply one acknowledgement using the local monotonic clock.
    pub fn acknowledge(&mut self, acknowledgement: StreamAcknowledgement) -> AcknowledgementResult {
        self.acknowledge_at(acknowledgement, Instant::now())
    }

    /// Stop the logical session and discard the outstanding boundary, if any.
    ///
    /// This never waits for workers and does not claim they stopped; a future
    /// registry must own physical shutdown and report it separately.
    pub fn stop_at(&mut self, at: Instant) -> SessionTransitionResult {
        self.gate.closer().close_terminal_at(at);
        self.pending = None;
        self.gate.transition_at(SessionTransition::Stop, at)
    }

    /// Stop the logical session using the local monotonic clock.
    pub fn stop(&mut self) -> SessionTransitionResult {
        self.stop_at(Instant::now())
    }

    /// Read handle shared by every worker in this take.
    pub fn pause_gate(&self) -> PauseGate {
        self.gate.clone()
    }

    /// Close-only token for command admission before waiting for scene storage.
    pub fn pause_gate_closer(&self) -> PauseGateCloser {
        self.gate.closer()
    }

    /// Cancel an incomplete Resume without inventing a worker refusal or reply.
    /// The generation remains consumed so its late acknowledgements stay stale.
    pub fn cancel_resume_at(&mut self, at: Instant) -> bool {
        if self.phase() != SessionPhase::Resuming {
            return false;
        }
        self.pending = None;
        self.last_resume_refusal = None;
        self.gate
            .transition_at(SessionTransition::ResumeAborted, at);
        true
    }

    /// Return the coordinator's immutable stream registration.
    pub fn selected_streams(&self) -> &SelectedCaptureStreams {
        &self.streams
    }

    /// Return the current logical phase.
    pub fn phase(&self) -> SessionPhase {
        self.gate.phase()
    }

    /// Return a logical timestamp only when the coordinator is actively recording.
    pub fn timestamp_at(&self, at: Instant) -> Option<Duration> {
        self.gate.compact_duration(at)
    }

    /// Return whether the configured active-duration budget has been exhausted.
    /// This observation does not stop the coordinator or a native worker.
    pub fn active_duration_exhausted_at(&self, at: Instant) -> bool {
        let (clock, at) = self.gate.clock_at(at);
        clock.active_duration_exhausted_at(at)
    }

    /// Commit a post-close logical endpoint after a native owner has sealed its
    /// artifact. This is intentionally only valid after Pause or Stop: command
    /// issue remains timestamp-silent, but does not itself author the durable
    /// run endpoint.
    pub fn accept_post_close_elapsed(&mut self, elapsed: Duration) -> bool {
        self.gate.accept_post_close_elapsed(elapsed)
    }

    /// Snapshot registry-safe state without driving workers or transitions.
    pub fn status_at(&self, at: Instant) -> PauseStreamCoordinatorStatus {
        let (clock, at) = self.gate.clock_at(at);
        let logical_elapsed = clock.logical_elapsed_at(at);
        PauseStreamCoordinatorStatus {
            phase: clock.phase(),
            selected_streams: self.streams.clone(),
            pending_boundary: self.pending.as_ref().map(|pending| PendingStreamBoundary {
                boundary: pending.boundary.clone(),
                awaiting_streams: self.awaiting_streams(pending),
            }),
            latest_generation: (self.latest_generation != 0).then_some(self.latest_generation),
            timestamp_issuance_enabled: self.timestamp_at(at).is_some(),
            logical_elapsed_ms: duration_millis(logical_elapsed),
            remaining_active_duration_ms: clock
                .remaining_active_duration_at(at)
                .map(duration_millis),
            active_duration_exhausted: clock.active_duration_exhausted_at(at),
            last_resume_refusal: self.last_resume_refusal,
        }
    }

    /// Snapshot status using the local monotonic clock.
    pub fn status(&self) -> PauseStreamCoordinatorStatus {
        self.status_at(Instant::now())
    }

    fn request_boundary_at(
        &mut self,
        kind: StreamBoundaryKind,
        at: Instant,
        extra_activation: Option<record_recovery::RecordingStream>,
        camera_only: bool,
    ) -> BoundaryRequestResult {
        let (transition, expected_phase) = match kind {
            StreamBoundaryKind::Pause => {
                (SessionTransition::PauseRequested, SessionPhase::Recording)
            }
            StreamBoundaryKind::Resume => {
                (SessionTransition::ResumeRequested, SessionPhase::Paused)
            }
        };
        if self.phase() != expected_phase {
            return ignored_request(self.gate.transition_at(transition, at));
        }

        let Some(generation) = self.latest_generation.checked_add(1) else {
            return BoundaryRequestResult::GenerationExhausted {
                phase: self.phase(),
            };
        };
        if kind == StreamBoundaryKind::Pause {
            self.gate.close_at(at);
        }
        if kind == StreamBoundaryKind::Resume {
            self.gate
                .arm_resume_activation(generation, extra_activation, camera_only);
        }
        let result = self.gate.transition_at(transition, at);
        debug_assert!(result.changed());
        self.latest_generation = generation;
        let mut boundary_streams = self.streams.clone();
        if camera_only {
            boundary_streams.remove(RecordingStream::ScreenVideo);
            boundary_streams.remove(RecordingStream::InputEvents);
        }
        let boundary = StreamBoundary::new(kind, generation, boundary_streams);
        self.pending = Some(PendingBoundary {
            boundary: boundary.clone(),
            acknowledged: BTreeSet::new(),
        });
        BoundaryRequestResult::Issued(boundary)
    }

    fn complete_boundary(&mut self, kind: StreamBoundaryKind, at: Instant) {
        let transition = match kind {
            StreamBoundaryKind::Pause => SessionTransition::PauseCompleted,
            StreamBoundaryKind::Resume => SessionTransition::ResumeCompleted,
        };
        self.pending = None;
        let result = if kind == StreamBoundaryKind::Resume {
            self.gate.complete_resume_activation(at)
        } else {
            self.gate.transition_at(transition, at)
        };
        debug_assert!(result.changed());
        if kind == StreamBoundaryKind::Resume {
            self.last_resume_refusal = self
                .gate
                .resume_activation_status()
                .and_then(|status| status.failure)
                .map(|failure| StreamRefusal {
                    stream: failure.stream,
                    generation: failure.generation,
                });
        }
    }

    fn handle_resume_refusal(
        &mut self,
        stream: RecordingStream,
        generation: u64,
        at: Instant,
    ) -> AcknowledgementResult {
        let refusal = StreamRefusal { stream, generation };
        self.pending = None;
        self.last_resume_refusal = Some(refusal);
        let result = self
            .gate
            .transition_at(SessionTransition::ResumeAborted, at);
        debug_assert!(matches!(
            result,
            SessionTransitionResult::Applied {
                to: SessionPhase::Paused,
                ..
            }
        ));
        AcknowledgementResult::ResumeRefused(refusal)
    }
}
