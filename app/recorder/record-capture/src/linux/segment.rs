//! Per-consumer admission, including a frame-free Resume readiness probe.

use super::pause::WaylandPause;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The first picture of a Resume stays in memory: no encoder write and no
/// preview publication until the Resume append succeeded and the gate admitted it.
const FIRST_PICTURE_HELD: u8 = 0;
const FIRST_PICTURE_RELEASED: u8 = 1;
const FIRST_PICTURE_DISCARDED: u8 = 2;

/// What the consumer may do with its first picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FirstPicture {
    /// Keep it in memory only.
    Held,
    /// The journal edge is durable and admitted: write it.
    Released,
    /// Stop won or the append failed: drop it from memory.
    Discarded,
}

/// A prepared resumed consumer cannot write until its journal edge is durable.
#[derive(Clone)]
pub(crate) struct SegmentGate {
    pub control: WaylandPause,
    pub resume_generation: Option<u64>,
    probe_only: bool,
    enabled: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    deadline_ms: Arc<AtomicU64>,
    accepted_frames: Arc<AtomicU64>,
    resume_limit_span_ms: Option<u64>,
    first_frame_at: Arc<Mutex<Option<Instant>>>,
    /// Where the first picture of a Resume stands (`FIRST_PICTURE_*`).
    first_picture: Arc<AtomicU8>,
    pub(crate) prepared_encoder: Arc<Mutex<Option<crate::wayland_pw::PreparedEncoder>>>,
}

impl SegmentGate {
    pub fn new(control: WaylandPause, resume_generation: Option<u64>, deadline_ms: u64) -> Self {
        Self {
            control,
            resume_generation,
            probe_only: false,
            enabled: Arc::new(AtomicBool::new(resume_generation.is_none())),
            ready: Arc::new(AtomicBool::new(false)),
            deadline_ms: Arc::new(AtomicU64::new(deadline_ms)),
            accepted_frames: Arc::new(AtomicU64::new(0)),
            resume_limit_span_ms: None,
            first_frame_at: Arc::new(Mutex::new(None)),
            first_picture: Arc::new(AtomicU8::new(if resume_generation.is_some() {
                FIRST_PICTURE_HELD
            } else {
                FIRST_PICTURE_RELEASED
            })),
            prepared_encoder: Arc::new(Mutex::new(None)),
        }
    }

    pub fn with_resume_limit(mut self, span_ms: u64) -> Self {
        self.resume_limit_span_ms = Some(span_ms);
        self
    }

    pub fn into_probe(mut self) -> Self {
        self.probe_only = true;
        self
    }

    pub fn waiting_for_picture(&self) -> bool {
        !self.probe_only || !self.is_ready()
    }

    pub fn recording_closed(&self) -> bool {
        !self.probe_only
            && self.enabled.load(Ordering::Acquire)
            && self.control.gate.closed_at().is_some()
    }

    pub fn probe_complete(&self) -> bool {
        self.probe_only && self.enabled.load(Ordering::Acquire)
    }

    pub fn accepted_frame(&self, at: Instant, raw_ms: u64) {
        let previous = self.accepted_frames.fetch_add(1, Ordering::Release);
        if previous == 0 && !self.probe_only && self.resume_generation.is_some() {
            if let Some(span) = self.resume_limit_span_ms {
                self.deadline_ms
                    .store(raw_ms.saturating_add(span), Ordering::Release);
            }
            // Only the parent owns the journal. Keep the picture private and
            // give it the capture instant of this completed write.
            *self
                .first_frame_at
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(at);
        }
    }

    /// A probe never writes, so it never holds a picture.
    pub(crate) fn first_picture(&self) -> FirstPicture {
        if self.probe_only {
            return FirstPicture::Released;
        }
        match self.first_picture.load(Ordering::Acquire) {
            FIRST_PICTURE_HELD => FirstPicture::Held,
            FIRST_PICTURE_RELEASED => FirstPicture::Released,
            _ => FirstPicture::Discarded,
        }
    }

    /// Called by the owner only after `ResumeCommit::Admitted`.
    pub(crate) fn release_first_picture(&self) {
        let _ = self.first_picture.compare_exchange(
            FIRST_PICTURE_HELD,
            FIRST_PICTURE_RELEASED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Called by the owner on `ClosedByStop` or a failed append.
    pub(crate) fn discard_first_picture(&self) {
        let _ = self.first_picture.compare_exchange(
            FIRST_PICTURE_HELD,
            FIRST_PICTURE_DISCARDED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn accepted_frames(&self) -> u64 {
        self.accepted_frames.load(Ordering::Acquire)
    }

    pub fn first_frame_at(&self) -> Option<Instant> {
        *self
            .first_frame_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn enable_writing(&self, deadline_ms: u64) {
        self.deadline_ms.store(deadline_ms, Ordering::Release);
        self.enabled.store(true, Ordering::Release);
    }

    pub fn frame_time(&self, at: Instant) -> Option<u64> {
        (!self.probe_only && self.enabled.load(Ordering::Acquire))
            .then(|| self.control.frame_time(at))
            .flatten()
    }

    pub fn admits_callback(&self, raw_ms: u64, at: Instant) -> bool {
        raw_ms < self.deadline_ms()
            && !self.probe_only
            && self.enabled.load(Ordering::Acquire)
            && self
                .control
                .gate
                .screen_picture_admitted_since()
                .is_some_and(|opened| at >= opened)
    }

    pub fn ready(&self) {
        if let Some(generation) = self.resume_generation {
            if self.control.resume_ready(generation) {
                self.ready.store(true, Ordering::Release);
            }
        }
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub fn end_ms(&self, start: Instant, now: Instant) -> u64 {
        self.control
            .end_ms(start, now, self.deadline_ms.load(Ordering::Acquire))
    }

    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms.load(Ordering::Acquire)
    }

    pub fn cancelled(&self) -> bool {
        self.resume_generation.is_some_and(|generation| {
            !self.enabled.load(Ordering::Acquire)
                && self
                    .control
                    .command()
                    .is_none_or(|command| command.generation != generation)
        })
    }
}
