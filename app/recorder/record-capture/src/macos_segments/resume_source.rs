//! Keep the prior SCK source alive until the replacement's first accepted frame.

use super::*;

pub(super) struct RetiredSource {
    stream: SCStream,
    admission: StreamAdmission,
    region_mode: Option<crate::macos_region_mode::RegionModeGuard>,
    target: CaptureConfig,
    fresh_target: fresh::FreshTarget,
    was_live: bool,
    failure_reason: Option<String>,
}

impl RetiredSource {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        stream: SCStream,
        admission: StreamAdmission,
        region_mode: Option<crate::macos_region_mode::RegionModeGuard>,
        target: CaptureConfig,
        fresh_target: fresh::FreshTarget,
        was_live: bool,
        failure_reason: Option<String>,
    ) -> Self {
        Self {
            stream,
            admission,
            region_mode,
            target,
            fresh_target,
            was_live,
            failure_reason,
        }
    }

    pub(super) fn commit(self) {
        // The replacement owns the first frame and lifecycle epoch now. Its
        // predecessor can no longer publish a frame or source-loss callback.
        let _ = self.stream.stop_capture();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn restore(
        self,
        stream: &mut SCStream,
        admission: &mut StreamAdmission,
        region_mode: &mut Option<crate::macos_region_mode::RegionModeGuard>,
        target: &mut CaptureConfig,
        fresh_frame: &mut fresh::FreshFrame,
        input_change: &crate::macos_input::SourceInputChange,
        source: &SourceStatus,
    ) {
        *admission
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        // A stopped candidate cannot race the previous source's rearm.
        let candidate = std::mem::replace(stream, self.stream);
        let _ = candidate.stop_capture();
        *admission = self.admission;
        *region_mode = self.region_mode;
        *target = self.target;
        fresh_frame.restore_target(self.fresh_target);
        input_change.restore_original_window(target.window.is_some());
        source.restore_previous(self.was_live, self.failure_reason);
        *admission
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
    }
}

pub(super) fn discard_prepared(writer: &ScreenWriter, at: Instant) -> Result<()> {
    writer.request_stop_at(at);
    let (unused, boundary) = writer
        .switch(None)
        .map_err(|error| finish_error("close unstarted screen writer", error))?;
    let _ = unused.finish(boundary.pts_ns);
    drop(unused);
    Ok(())
}
