//! One acquisition boundary for pixels, including resumed-source readiness.

use super::{deliver_pixel_frame, State};
use crate::linux::pause::FirstPicture;
use crate::linux_region::region_frame_layout;
use std::time::Instant;

/// The first picture of a Resume, kept in memory until the owner's journal edge.
pub(super) struct HeldPicture {
    at: Instant,
    pixels: Vec<u8>,
    stride: usize,
    offset: usize,
}

/// Apply the owner's verdict on a held picture: write it after a durable,
/// admitted Resume edge; drop it after Stop or a failed append.
pub(super) fn settle_held_picture(state: &mut State) {
    let Some(gate) = state.pause.as_ref() else {
        return;
    };
    match gate.first_picture() {
        FirstPicture::Held => {}
        FirstPicture::Discarded => state.held = None,
        FirstPicture::Released => {
            if let Some(held) = state.held.take() {
                write_frame(
                    state,
                    held.at,
                    &held.pixels,
                    held.stride,
                    held.offset,
                    false,
                );
            }
        }
    }
}

pub(super) fn write_captured_frame(
    state: &mut State,
    at: Instant,
    pixels: &[u8],
    stride: usize,
    offset: usize,
) -> bool {
    settle_held_picture(state);
    write_frame(state, at, pixels, stride, offset, true)
}

/// `hold` is false only for the picture that was held and is now released.
fn write_frame(
    state: &mut State,
    at: Instant,
    pixels: &[u8],
    stride: usize,
    offset: usize,
    hold: bool,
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
        if hold && state.ff_stdin.is_some() && gate.first_picture() != FirstPicture::Released {
            // FX-01: nothing reaches FFmpeg or the preview before the Resume
            // edge. Only the first picture is kept; it tells the owner that the
            // journal may now be written. A verdict of Stop or failure drops it.
            if gate.first_picture() == FirstPicture::Held
                && state.held.is_none()
                && gate.accepted_frames() == 0
            {
                state.held = Some(HeldPicture {
                    at,
                    pixels: pixels.to_vec(),
                    stride,
                    offset,
                });
                gate.accepted_frame(at, callback_ms);
            }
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
        if let Some(gate) = admission.as_ref().filter(|_| hold) {
            // A released first picture was counted when it was held.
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
