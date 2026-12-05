//! Native worker contract driven by the server's per-take pause registry.

use crate::{RecordingStream, StreamAcknowledgement, StreamBoundary};
use std::time::Instant;

/// One selected stream's nonblocking pause/resume command and reply channel.
///
/// The server requests a boundary on its coordinator FIRST, then sends that same
/// boundary and monotonic press instant to every selected handle. It returns each
/// worker's acknowledgement to the coordinator; it must not fabricate replies.
/// Calls must enqueue/poll only, with bounded native work on the worker thread so
/// a blocked device cannot hold up Stop. Normal stream shutdown remains owned by
/// the existing capture stop handle.
///
/// `PauseSealed` promises no content from the paused span is being written (sound
/// may write zeros). Audio handles wait for `PauseGate::audio_is_quiescent`
/// after closure as well as checking their own worker state. For CameraVideo the device/preview stays on: closing the
/// device is neither required nor sufficient acknowledgement of a sealed writer.
/// `ResumeReady` promises readiness while the gate is still closed. Every worker
/// starts emitting only when the shared gate opens after ALL required replies.
/// Stale/wrong-generation replies are rejected by the coordinator.
pub trait PauseHandle: Send + Sync {
    /// The one durable stream identity this worker owns.
    fn stream(&self) -> RecordingStream;

    /// Whether Resume must also await this worker's post-open activation report.
    /// Register this requirement with the same coordinator before its first edge.
    /// Ordinary ResumeReady still means ready while closed, not native activation.
    fn requires_resume_activation(&self) -> bool {
        false
    }

    /// Plain cause retained by this worker for its actual pre-open refusal.
    /// A generation mismatch returns None. The server reads this only after a
    /// matching ResumeRefused reply; no cause substitutes for that real reply.
    fn resume_refusal_reason(&self, _generation: u64) -> Option<String> {
        None
    }

    /// Enqueue the requested edge. An error is a plain refusal, never an ack.
    /// A rejected resume must leave the writer sealed and the device available.
    fn request_boundary(&self, boundary: &StreamBoundary, at: Instant) -> Result<(), String>;

    /// Poll one actual worker reply without waiting. A missing reply keeps the
    /// coordinator pending; the server owns timeout and failure policy.
    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement>;
}
