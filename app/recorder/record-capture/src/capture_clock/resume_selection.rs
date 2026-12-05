use std::fmt;
use std::sync::Arc;

use crate::{CaptureClock, CaptureRegion, MicrophoneSource};

/// Candidate native source admitted by the same checks as Start.
pub enum ResumeScreenSelection {
    Keep,
    Display {
        monitor_id: String,
    },
    Window {
        window_id: String,
    },
    Region {
        monitor_id: String,
        region: CaptureRegion,
    },
    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    LinuxRegion {
        region: CaptureRegion,
        grant: ResumePortalRegion,
    },
    #[cfg(all(target_os = "linux", feature = "capture-linux"))]
    LinuxPortal(ResumePortalSource),
    End,
}

/// A preview-owned portal grant can transfer to one worker only.
#[cfg(all(target_os = "linux", feature = "capture-linux"))]
pub struct ResumePortalRegion(std::sync::Mutex<Option<crate::LinuxRegionCaptureGrant>>);

#[cfg(all(target_os = "linux", feature = "capture-linux"))]
impl ResumePortalRegion {
    pub fn new(grant: crate::LinuxRegionCaptureGrant) -> Self {
        Self(std::sync::Mutex::new(Some(grant)))
    }

    pub fn take(&self) -> Option<crate::LinuxRegionCaptureGrant> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

#[cfg(all(target_os = "linux", feature = "capture-linux"))]
pub struct ResumePortalSource(std::sync::Mutex<Option<crate::LinuxPortalCaptureGrant>>);

#[cfg(all(target_os = "linux", feature = "capture-linux"))]
impl fmt::Debug for ResumePortalSource {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ResumePortalSource(..)")
    }
}

#[cfg(all(target_os = "linux", feature = "capture-linux"))]
impl ResumePortalSource {
    pub fn new(grant: crate::LinuxPortalCaptureGrant) -> Self {
        Self(std::sync::Mutex::new(Some(grant)))
    }

    pub fn take(&self) -> Option<crate::LinuxPortalCaptureGrant> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

pub enum ResumeDeviceChange<T> {
    Keep,
    Replace(T),
    End,
}

pub struct NativeResumeSelection {
    pub screen: ResumeScreenSelection,
    pub camera: ResumeDeviceChange<String>,
    pub microphone: ResumeDeviceChange<MicrophoneSource>,
    pub system_audio: Option<bool>,
    pub settings_cut: Option<record_recovery::SettingsCut>,
}

impl fmt::Debug for NativeResumeSelection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeResumeSelection(..)")
    }
}

/// Look up the exact immutable candidate for the current take and generation.
/// The callback only reads a mailbox. It must not acquire timeline storage or
/// open native hardware.
pub type ResumeSelectionRead = dyn Fn(u64) -> Option<Arc<NativeResumeSelection>> + Send + Sync;

#[derive(Clone)]
pub(super) struct SelectionRead(pub(super) Arc<ResumeSelectionRead>);

impl fmt::Debug for SelectionRead {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("SelectionRead(..)")
    }
}

impl CaptureClock {
    pub fn with_resume_selection(mut self, read: Arc<ResumeSelectionRead>) -> Self {
        self.resume_selection = Some(SelectionRead(read));
        self
    }

    pub fn resume_selection(&self, generation: u64) -> Option<Arc<NativeResumeSelection>> {
        (self.resume_selection.as_ref()?.0)(generation)
    }
}
