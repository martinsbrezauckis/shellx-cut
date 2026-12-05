//! First-delivered-screen-frame observation for macOS live capture.

use screencapturekit::prelude::*;
use screencapturekit::{cv::CVPixelBufferLockFlags, FourCharCode};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use crate::{active_capture_preview::ActiveCapturePreview, CaptureReadiness};

/// Attach the recorder and observations before starting the capture stream.
pub(crate) fn attach_screen_writer_observer(
    stream: &mut SCStream,
    readiness: Option<CaptureReadiness>,
    preview: Option<(ActiveCapturePreview, u64, Instant)>,
    window_clicks: Option<crate::macos_window_clicks::WindowClickCapture>,
    writer: crate::macos_screen_writer::ScreenWriter,
) -> Result<(), &'static str> {
    attach_screen_writer_observer_with_clock(
        stream,
        readiness,
        preview,
        window_clicks,
        None,
        writer,
        None,
        Arc::new(crate::macos_segments::SourceStatus::new()),
        Arc::new(std::sync::RwLock::new(true)),
    )
}

/// Bind ordinary capture callbacks to the shared take clock and source state.
#[allow(clippy::too_many_arguments)]
pub(crate) fn attach_screen_writer_observer_with_clock(
    stream: &mut SCStream,
    readiness: Option<CaptureReadiness>,
    preview: Option<(ActiveCapturePreview, u64, Instant)>,
    window_clicks: Option<crate::macos_window_clicks::WindowClickCapture>,
    region_mode: Option<crate::macos_region_mode::RegionModeGuard>,
    writer: crate::macos_screen_writer::ScreenWriter,
    capture_clock: Option<crate::CaptureClock>,
    source: Arc<crate::macos_segments::SourceStatus>,
    admission: crate::macos_segments::StreamAdmission,
) -> Result<(), &'static str> {
    let delivery = writer.clone();
    let pause_enabled = capture_clock
        .as_ref()
        .is_some_and(|clock| clock.pause_gate().is_some());
    stream
        .add_output_handler_with_queue(
            move |sample: screencapturekit::cm::CMSampleBuffer, output_type| {
                if output_type == SCStreamOutputType::Screen {
                    let admitted = admission
                        .read()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if !*admitted {
                        return;
                    }
                    // The start observer may open the gate before input setup
                    // returns to the caller. Bind this same origin before the
                    // first callback decides whether its picture is admitted.
                    if let Some(start) = capture_clock
                        .as_ref()
                        .and_then(crate::CaptureClock::started_at)
                    {
                        writer.set_origin(start);
                    }
                    if region_mode
                        .as_ref()
                        .is_some_and(|mode| !mode.check(Some(&sample)))
                    {
                        if let Some(clock) = capture_clock.as_ref() {
                            if let Some(gate) = clock.pause_gate().filter(|gate| gate.screen_active_since().is_some() && gate.is_paused()) {
                                if let Some(activation) = gate.resume_activation_status() {
                                    source.fail_activation(clock, activation.generation, Instant::now(),
                                        "the selected recording area changed before the new picture could be admitted".into());
                                }
                            }
                        }
                        return;
                    }
                    let picture = crate::macos_segment_frames::status_carries_picture(
                        crate::macos_frame_status::read_status(&sample),
                        sample.image_buffer().is_some(),
                    );
                    if picture {
                        writer.append(&sample);
                    }
                    if capture_clock
                        .as_ref()
                        .and_then(crate::CaptureClock::pause_gate)
                        .is_none_or(|gate| !gate.is_paused())
                    {
                        if let Some(window_clicks) = window_clicks.as_ref() {
                            window_clicks.observe_frame(&sample);
                        }
                    }
                    if let Some(readiness) = readiness.as_ref() {
                        readiness.mark_first_screen_frame_delivered();
                    }
                    if let Some((preview, generation, started)) = preview.as_ref() {
                        // Read the epoch before admission. Pause clears it on
                        // the sender, so a late callback cannot restore pixels.
                        let generation = if pause_enabled {
                            preview.snapshot().generation
                        } else {
                            *generation
                        };
                        if source.live.load(Ordering::Acquire) && writer.observes_sample(&sample) {
                            observe_preview_sample(&sample, preview, generation, *started);
                        }
                    }
                }
            },
            SCStreamOutputType::Screen,
            Some(delivery.delivery_queue()),
        )
        .map(|_| ())
        .ok_or("ScreenCaptureKit rejected the screen-frame callback")
}

/// Read optional pixels from the recording's own delivered SCK sample. Any
/// preview readback failure stays in the mailbox; it cannot stop or alter the
/// recording output attached to this same stream.
fn observe_preview_sample(
    sample: &screencapturekit::cm::CMSampleBuffer,
    preview: &ActiveCapturePreview,
    generation: u64,
    started: Instant,
) {
    let sampled_at = Instant::now();
    if !preview.claim_sample(generation, sampled_at) {
        return;
    }
    let Some(buffer) = sample.image_buffer() else {
        return;
    };
    if buffer.pixel_format() != FourCharCode::from_bytes(*b"BGRA").as_u32() {
        preview.mark_readback_unavailable(generation);
        return;
    }
    let Ok(guard) = buffer.lock(CVPixelBufferLockFlags::READ_ONLY) else {
        preview.mark_readback_unavailable(generation);
        return;
    };
    preview.publish_bgra(
        generation,
        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        u32::try_from(guard.width()).unwrap_or(0),
        u32::try_from(guard.height()).unwrap_or(0),
        guard.bytes_per_row(),
        guard.as_slice(),
    );
    preview.record_sample_cost(generation, sampled_at.elapsed());
}
