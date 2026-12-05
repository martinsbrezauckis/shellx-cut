//! Core Audio process tap first enabled by a person at a paused cut.
//! The tap and its FFI pointer stay on one native thread until Stop.

use crate::{
    PauseGate, PauseHandle, RecordingStream, StreamAcknowledgement, StreamBoundary,
    StreamBoundaryKind,
};
use record_core::{error_codes, RecordError, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug)]
struct State {
    worker: Option<JoinHandle<Result<()>>>,
    pending: Option<StreamBoundary>,
    latest_generation: u64,
    failure: Option<String>,
}

#[derive(Debug)]
pub struct LateMacSystemAudioCapture {
    state: Mutex<State>,
    gate: PauseGate,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
}

impl LateMacSystemAudioCapture {
    pub fn start(out_dir: PathBuf, origin: Instant, gate: PauseGate) -> Result<Arc<Self>> {
        let lease = crate::reserve_system_audio()?;
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let owner = Arc::new(Self {
            state: Mutex::new(State {
                worker: None,
                pending: None,
                latest_generation: 0,
                failure: None,
            }),
            gate: gate.clone(),
            stop: stop.clone(),
            ready: ready.clone(),
        });
        let for_worker = owner.clone();
        let worker = std::thread::Builder::new()
            .name("cut-late-mac-system-audio".into())
            .spawn(move || {
                let _lease = lease;
                let result = run_tap(out_dir, origin, gate, stop, ready);
                if result.is_err() {
                    if let Ok(mut state) = for_worker.state.lock() {
                        state.failure = Some("System sound capture could not continue.".into());
                    }
                }
                result
            })
            .map_err(|error| {
                RecordError::new(
                    error_codes::CAPTURE,
                    "start Core Audio tap",
                    error.to_string(),
                )
            })?;
        owner
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .worker = Some(worker);
        Ok(owner)
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn finish(&self) -> Result<()> {
        match self.finish_joined()? {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Distinguish a safely joined native source failure from a Stop timeout.
    /// The server may save the picture with a sound warning for the former;
    /// a worker still open after the grace period remains a terminal error.
    pub fn finish_joined(&self) -> Result<Option<RecordError>> {
        let worker = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .worker
            .take();
        match worker.and_then(|worker| crate::mic::join_bounded(worker, Duration::from_secs(2))) {
            Some(Ok(())) => Ok(None),
            Some(Err(error)) => Ok(Some(error)),
            None => Err(RecordError::new(
                error_codes::CAPTURE,
                "Core Audio tap did not finish",
                "the native tap exceeded its bounded Stop grace",
            )),
        }
    }
}

fn run_tap(
    out_dir: PathBuf,
    origin: Instant,
    gate: PauseGate,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
) -> Result<()> {
    let tap = crate::macos_system_tap::SystemAudioTap::start_with_pause_gate(origin, Some(gate))
        .ok_or_else(|| {
            RecordError::new(
            error_codes::CAPTURE,
            "start Core Audio tap",
            "macOS did not open the process-audio tap",
        )
        .with_action(
            "Allow Audio Capture for ShellX Cut in System Settings, then choose system sound again",
        )
        })?;
    ready.store(true, Ordering::Release);
    let mut spool = crate::macos_system_audio_spool::SystemAudioSpool::new(&out_dir);
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(250));
        if let Some(new) = tap.copy_new() {
            if let Some(samples) = new.samples.as_ref() {
                spool.append(
                    samples.as_slice(),
                    new.channels,
                    new.rate,
                    new.first_packet_offset_ms,
                    new.gaps.as_ref(),
                );
            }
        }
    }
    let result = tap.finish();
    if result.rc != 0 {
        spool.keep();
        return Err(RecordError::new(
            error_codes::CAPTURE,
            "finish Core Audio tap",
            format!("Core Audio stopped with status {}", result.rc),
        ));
    }
    let Some(samples) = result.samples.as_ref() else {
        spool.keep();
        return Ok(());
    };
    match crate::macos_system_audio_spool::SystemAudioSpool::publish_tap(
        &out_dir,
        samples.as_slice(),
        result.channels,
        result.rate,
        result.first_packet_offset_ms,
        result.gaps.as_ref(),
    ) {
        Ok(()) => {
            spool.discard();
            Ok(())
        }
        Err(error) => {
            spool.keep();
            Err(RecordError::new(
                error_codes::IO,
                "save system sound",
                error,
            ))
        }
    }
}

impl PauseHandle for LateMacSystemAudioCapture {
    fn stream(&self) -> RecordingStream {
        RecordingStream::SystemAudio
    }

    fn resume_refusal_reason(&self, _generation: u64) -> Option<String> {
        self.state.lock().ok()?.failure.clone()
    }

    fn request_boundary(
        &self,
        boundary: &StreamBoundary,
        _at: Instant,
    ) -> std::result::Result<(), String> {
        if self.stop.load(Ordering::Acquire) {
            return Err("The Core Audio tap has stopped.".into());
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| "Core Audio controls are unavailable.")?;
        if !boundary.streams().contains(&RecordingStream::SystemAudio)
            || boundary.generation <= state.latest_generation
            || state.pending.is_some()
        {
            return Err("The system-sound cut is still finishing.".into());
        }
        state.latest_generation = boundary.generation;
        state.pending = Some(boundary.clone());
        Ok(())
    }

    fn poll_acknowledgement(&self) -> Option<StreamAcknowledgement> {
        let mut state = self.state.lock().ok()?;
        let boundary = state.pending.as_ref()?;
        if self.stop.load(Ordering::Acquire) {
            return None;
        }
        let live = state
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished());
        let response = match boundary.kind {
            StreamBoundaryKind::Pause
                if self.gate.audio_is_quiescent(RecordingStream::SystemAudio) =>
            {
                StreamAcknowledgement::PauseSealed {
                    stream: RecordingStream::SystemAudio,
                    generation: boundary.generation,
                }
            }
            StreamBoundaryKind::Pause => return None,
            StreamBoundaryKind::Resume if !live => StreamAcknowledgement::ResumeRefused {
                stream: RecordingStream::SystemAudio,
                generation: boundary.generation,
            },
            StreamBoundaryKind::Resume if self.ready.load(Ordering::Acquire) => {
                StreamAcknowledgement::ResumeReady {
                    stream: RecordingStream::SystemAudio,
                    generation: boundary.generation,
                }
            }
            StreamBoundaryKind::Resume => return None,
        };
        state.pending.take();
        Some(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_native_tap_failure_is_distinct_from_an_open_worker() {
        let coordinator =
            crate::PauseStreamCoordinator::new(crate::SelectedCaptureStreams::screen_only(), None);
        let owner = LateMacSystemAudioCapture {
            state: Mutex::new(State {
                worker: Some(std::thread::spawn(|| {
                    Err(RecordError::new(
                        error_codes::CAPTURE,
                        "start Core Audio tap",
                        "permission was revoked",
                    ))
                })),
                pending: None,
                latest_generation: 0,
                failure: None,
            }),
            gate: coordinator.pause_gate(),
            stop: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(AtomicBool::new(false)),
        };
        let error = owner.finish_joined().unwrap().unwrap();
        assert_eq!(error.code, error_codes::CAPTURE);
        assert_eq!(error.cause, "permission was revoked");
    }
}
