//! Process-local audio-meter ownership and read-only status projection.
//!
//! A handle exists only for audio that the accepted capture already owns. The
//! status path never enumerates or opens an input, and terminalization makes a
//! retained packet stale before a caller can mistake it for live delivery.

use record_capture::{AudioLevelLifecycle, AudioLevelSnapshot, RollingAudioLevel};
use serde::Serialize;
use std::sync::{Arc, Mutex};

#[cfg(target_os = "macos")]
const MACOS_SYSTEM_AUDIO_METER_DETAIL: &str =
    "macOS system-audio meter is unavailable: screencapturekit 8 exposes Audio callbacks, but this active SCRecordingOutput stream is deliberately video-only because capturesAudio caused video stalls and zero audio buffers; enabling it would change source output. The current Core Audio tap transfers PCM to Rust only at Stop.";

#[derive(Debug, Clone)]
pub(crate) struct CaptureAudioMeters {
    microphone: Arc<Mutex<MeterSource>>,
    system_audio: Arc<Mutex<MeterSource>>,
}

#[derive(Debug, Clone)]
enum MeterSource {
    NotRequested,
    Native(Arc<RollingAudioLevel>),
    #[cfg(not(any(windows, target_os = "linux")))]
    Unavailable {
        detail: &'static str,
    },
}

/// Bounded read-only source status returned from `screen_record.status`.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct AudioMetersStatus {
    pub(crate) microphone: AudioMeterStatus,
    pub(crate) system_audio: AudioMeterStatus,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AudioMeterStatus {
    pub(crate) state: &'static str,
    pub(crate) peak_dbfs: Option<f32>,
    pub(crate) rms_dbfs: Option<f32>,
    pub(crate) decayed_peak_dbfs: Option<f32>,
    pub(crate) sample_age_ms: Option<u64>,
    pub(crate) stale: bool,
    pub(crate) clipping: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<&'static str>,
}

impl CaptureAudioMeters {
    pub(crate) fn new(microphone_requested: bool, system_audio_requested: bool) -> Self {
        Self {
            microphone: Arc::new(Mutex::new(MeterSource::from_requested(
                microphone_requested,
            ))),
            system_audio: Arc::new(Mutex::new(system_audio_source(system_audio_requested))),
        }
    }

    pub(crate) fn microphone_meter(&self) -> Option<Arc<RollingAudioLevel>> {
        self.microphone.lock().ok()?.meter()
    }

    pub(crate) fn system_audio_meter(&self) -> Option<Arc<RollingAudioLevel>> {
        self.system_audio.lock().ok()?.meter()
    }

    pub(crate) fn activate_microphone(&self, meter: Arc<RollingAudioLevel>) -> bool {
        let Ok(mut source) = self.microphone.lock() else {
            return false;
        };
        if !matches!(*source, MeterSource::NotRequested) {
            return false;
        }
        *source = MeterSource::Native(meter);
        true
    }

    pub(crate) fn retract_microphone(&self, meter: &Arc<RollingAudioLevel>) {
        if let Ok(mut source) = self.microphone.lock() {
            if matches!(&*source, MeterSource::Native(current) if Arc::ptr_eq(current, meter)) {
                *source = MeterSource::NotRequested;
            }
        }
    }

    pub(crate) fn replace_microphone(&self, meter: Arc<RollingAudioLevel>) {
        let mut source = self
            .microphone
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let MeterSource::Native(old) = &*source {
            old.clear_window();
        }
        *source = MeterSource::Native(meter);
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn activate_system_audio(&self, meter: Arc<RollingAudioLevel>) -> bool {
        let Ok(mut source) = self.system_audio.lock() else {
            return false;
        };
        if !matches!(*source, MeterSource::NotRequested) {
            return false;
        }
        *source = MeterSource::Native(meter);
        true
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn retract_system_audio(&self, meter: &Arc<RollingAudioLevel>) {
        if let Ok(mut source) = self.system_audio.lock() {
            if matches!(&*source, MeterSource::Native(current) if Arc::ptr_eq(current, meter)) {
                *source = MeterSource::NotRequested;
            }
        }
    }

    pub(crate) fn status(&self) -> AudioMetersStatus {
        let mut system_audio = self
            .system_audio
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .status();
        if system_audio.state == "live" && system_audio.peak_dbfs.is_some_and(|peak| peak < -60.0) {
            system_audio.detail = Some("Silent or very quiet right now.");
        }
        AudioMetersStatus {
            microphone: self
                .microphone
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .status(),
            system_audio,
        }
    }

    pub(crate) fn clear_windows(&self) {
        if let Some(meter) = self.microphone_meter() {
            meter.clear_window();
        }
        if let Some(meter) = self.system_audio_meter() {
            meter.clear_window();
        }
    }

    pub(crate) fn mark_terminal(&self) {
        self.microphone
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .mark_terminal();
        self.system_audio
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .mark_terminal();
    }
}

impl MeterSource {
    fn from_requested(requested: bool) -> Self {
        if requested {
            Self::Native(Arc::new(RollingAudioLevel::new()))
        } else {
            Self::NotRequested
        }
    }

    fn meter(&self) -> Option<Arc<RollingAudioLevel>> {
        match self {
            Self::Native(meter) => Some(Arc::clone(meter)),
            Self::NotRequested => None,
            #[cfg(not(any(windows, target_os = "linux")))]
            Self::Unavailable { .. } => None,
        }
    }

    fn status(&self) -> AudioMeterStatus {
        match self {
            Self::NotRequested => AudioMeterStatus::not_requested(),
            #[cfg(not(any(windows, target_os = "linux")))]
            Self::Unavailable { detail } => AudioMeterStatus::unavailable(detail),
            Self::Native(meter) => AudioMeterStatus::from_snapshot(meter.snapshot()),
        }
    }

    fn mark_terminal(&self) {
        if let Self::Native(meter) = self {
            meter.mark_stopped();
        }
    }
}

fn system_audio_source(requested: bool) -> MeterSource {
    if !requested {
        return MeterSource::NotRequested;
    }
    #[cfg(target_os = "macos")]
    {
        MeterSource::Unavailable {
            detail: MACOS_SYSTEM_AUDIO_METER_DETAIL,
        }
    }
    #[cfg(any(windows, target_os = "linux"))]
    {
        MeterSource::from_requested(true)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        MeterSource::Unavailable {
            detail: "system-audio meter is unavailable: the current backend does not deliver PCM packets to Rust callbacks.",
        }
    }
}

impl AudioMeterStatus {
    fn not_requested() -> Self {
        Self {
            state: "not_requested",
            peak_dbfs: None,
            rms_dbfs: None,
            decayed_peak_dbfs: None,
            sample_age_ms: None,
            stale: true,
            clipping: false,
            detail: None,
        }
    }

    fn mask_paused(&mut self) {
        *self = Self {
            state: match self.state {
                "live" | "stale" => "awaiting_samples",
                state => state,
            },
            detail: if self.state == "live" {
                None
            } else {
                self.detail
            },
            ..Self::not_requested()
        };
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn unavailable(detail: &'static str) -> Self {
        Self {
            state: "unavailable",
            detail: Some(detail),
            ..Self::not_requested()
        }
    }

    fn from_snapshot(snapshot: AudioLevelSnapshot) -> Self {
        let state = match snapshot.lifecycle {
            AudioLevelLifecycle::DeviceLost => "device_lost",
            AudioLevelLifecycle::Stopped => "stopped",
            AudioLevelLifecycle::Active if snapshot.sample_age_ms.is_none() => "awaiting_samples",
            AudioLevelLifecycle::Active if snapshot.stale => "stale",
            AudioLevelLifecycle::Active => "live",
        };
        Self {
            state,
            peak_dbfs: snapshot.peak_dbfs,
            rms_dbfs: snapshot.rms_dbfs,
            decayed_peak_dbfs: snapshot.decayed_peak_dbfs,
            sample_age_ms: snapshot.sample_age_ms,
            stale: snapshot.stale,
            clipping: state == "live" && snapshot.clipping,
            detail: None,
        }
    }
}

impl AudioMetersStatus {
    pub(crate) fn mask_paused(&mut self) {
        self.microphone.mask_paused();
        self.system_audio.mask_paused();
    }
}
