//! Bounded ordered pictures delivered before the first gate-open instant.

use super::{sxc_screen_writer_sample_pts_ns, CMSampleBuffer, State};
use screencapturekit::cm::CMSampleBufferExt;

pub(super) const MAX_BUFFERED_FRAMES: usize = 256;
pub(super) const MAX_BUFFERED_BYTES: usize = 256 * 1024 * 1024;

pub(super) fn sample_bytes(sample: &CMSampleBuffer) -> Option<usize> {
    sample
        .image_buffer()
        .and_then(|image| image.bytes_per_row().checked_mul(image.height()))
}

impl State {
    pub(super) fn clear_startup(&mut self) {
        self.pending_startup.clear();
        self.pending_startup_bytes = 0;
    }

    pub(super) fn retain_startup(&mut self, sample: &CMSampleBuffer) {
        let preparing = self.current.is_some()
            && self.stop_pts_ns.is_none()
            && self.resume_floor_ns.is_none()
            && self
                .pause_gate
                .as_ref()
                .is_some_and(|gate| gate.last_recording_started_at().is_none());
        if !preparing {
            return;
        }
        let Some(bytes) = sample_bytes(sample) else {
            self.failure = Some("screen startup picture size is unavailable".into());
            self.clear_startup();
            return;
        };
        let next_bytes = self.pending_startup_bytes.checked_add(bytes);
        if self.pending_startup.len() >= MAX_BUFFERED_FRAMES
            || next_bytes.is_none_or(|total| total > MAX_BUFFERED_BYTES)
        {
            self.failure = Some("screen startup picture buffer exceeded its limit".into());
            self.clear_startup();
            return;
        }
        self.pending_startup.push(sample.clone());
        self.pending_startup_bytes = next_bytes.unwrap();
    }

    pub(super) fn flush_startup(&mut self) {
        let active = self
            .pause_gate
            .as_ref()
            .is_some_and(|gate| !gate.is_paused() && gate.active_since().is_some());
        if active {
            let samples = std::mem::take(&mut self.pending_startup);
            self.pending_startup_bytes = 0;
            for sample in samples {
                let pts = unsafe { sxc_screen_writer_sample_pts_ns(sample.as_ptr()) };
                if self.limit_pts().is_some_and(|limit| pts >= limit) {
                    continue;
                }
                // The coordinator may close the first interval while a native
                // append is taking time. Never flush the remaining startup
                // pictures after the exact gate edge.
                if !self
                    .pause_gate
                    .as_ref()
                    .is_some_and(|gate| !gate.is_paused() && gate.active_since().is_some())
                {
                    break;
                }
                self.append_sample(&sample);
                if self.failure.is_some() {
                    break;
                }
            }
        } else if self
            .pause_gate
            .as_ref()
            .is_some_and(|gate| gate.last_recording_started_at().is_some())
        {
            // A later Pause cannot replay any startup picture on Resume.
            self.clear_startup();
        }
    }
}
