//! One acquisition boundary for pixels, including resumed-source readiness.

use super::{deliver_pixel_frame, State};
use crate::linux_region::region_frame_layout;
use std::time::Instant;

pub(super) fn write_captured_frame(
    state: &mut State,
    at: Instant,
    pixels: &[u8],
    stride: usize,
    offset: usize,
) -> bool {
    if state.spawn_failed {
        return false;
    }
    // Validate the whole parent frame and the exact crop before a resumed
    // consumer can acknowledge readiness. A new picture size cannot expose
    // parent pixels or become a false ScreenVideo activation.
    let Some(layout) = region_frame_layout(
        state.region,
        (state.width, state.height),
        state.bpp,
        stride,
        offset,
        pixels.len(),
    ) else {
        return false;
    };
    let callback_ms =
        u64::try_from(at.saturating_duration_since(state.start).as_millis()).unwrap_or(u64::MAX);
    let admission = state.pause.clone();
    if let Some(gate) = admission.as_ref() {
        if state.ff_stdin.is_some()
            && state
                .ff_child
                .as_mut()
                .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
        {
            gate.ready();
        }
        if !gate.admits_callback(callback_ms, at) {
            return false;
        }
    }
    let wrote = deliver_pixel_frame(
        state.start,
        callback_ms,
        &mut state.capture_start_ms,
        || {
            // A Pause may arrive while validating a large map. Check again at the
            // write boundary; an in-flight pre-press frame contains pre-press pixels.
            if admission
                .as_ref()
                .is_some_and(|gate| !gate.admits_callback(callback_ms, at))
            {
                return false;
            }
            state.ff_stdin.as_mut().is_some_and(|stdin| {
                if admission.is_some() {
                    layout.write(&mut super::encoder::Input::new(stdin), pixels)
                } else {
                    layout.write(stdin, pixels)
                }
            })
        },
    );
    if !wrote
        && admission
            .as_ref()
            .is_some_and(|gate| gate.admits_callback(callback_ms, at))
    {
        // A partial frame cannot be followed by another frame on a raw byte
        // pipe. Close this consumer rather than shift every following picture.
        state.spawn_failed = true;
    }
    if wrote {
        if let Some(gate) = admission.as_ref() {
            gate.accepted_frame(at, callback_ms);
        }
        state.pixel_frames = state.pixel_frames.saturating_add(1);
        if let Some(readiness) = state.readiness.as_ref() {
            readiness.mark_first_screen_frame_delivered();
        }
        if let Some((preview, generation)) = state.active_preview.as_ref() {
            let sampled_at = Instant::now();
            if preview.claim_sample(*generation, sampled_at) {
                preview.publish_native(
                    *generation,
                    callback_ms,
                    crate::active_capture_preview::NativePreviewPixels {
                        width: layout.width,
                        height: layout.height,
                        stride: layout.stride,
                        offset: layout.offset,
                        format: state.preview_format,
                        pixels,
                    },
                );
                preview.record_sample_cost(*generation, sampled_at.elapsed());
            }
        }
    }
    wrote
}
