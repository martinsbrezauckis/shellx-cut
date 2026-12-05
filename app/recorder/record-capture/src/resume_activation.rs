//! Post-open native activation is distinct from readiness while still paused.

use crate::{RecordingStream, StreamBoundary};
use std::time::Instant;

/// First admitted native activation failure for a Resume generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeActivationFailure {
    pub stream: RecordingStream,
    pub generation: u64,
    pub failed_at: Instant,
    /// None when readiness was revoked before the private native attempt could open.
    pub opened_at: Option<Instant>,
    pub cause: String,
}

/// Read under the same ownership boundary as gate publication and terminal Stop.
/// A successful Resume needs Recording plus no awaiting streams or failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeActivationStatus {
    pub generation: u64,
    pub awaiting_streams: Vec<RecordingStream>,
    pub failure: Option<ResumeActivationFailure>,
    pub terminal: bool,
}

/// A real new Pause after the native activation attempt failed.
/// The registry must send `boundary` at `failure.failed_at` to EVERY selected
/// handle, then await their actual PauseSealed replies before returning refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeActivationPause {
    pub failure: ResumeActivationFailure,
    pub boundary: StreamBoundary,
}
