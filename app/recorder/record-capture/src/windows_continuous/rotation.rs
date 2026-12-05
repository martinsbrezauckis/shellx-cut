//! Ordinary 15-second writer rotation, unchanged by the pause control path.

use super::*;

pub(super) fn rotate(
    control: &mut LiveWgcControl,
    publisher: &BackgroundWindowsPublisher,
    active: &mut ActiveWriter,
    prepared: &mut Option<PreparedWriter>,
    start: Instant,
    origin: QpcCaptureOrigin,
) -> Result<bool> {
    let next = prepared
        .take()
        .ok_or_else(|| error("next writer was not prepared"))?;
    let PreparedWriter {
        encoder,
        stage,
        timing,
    } = next;
    let rotated = control.rotate_writer(WriterSwap {
        encoder,
        timing: timing.clone(),
    })?;
    let retired = match rotated {
        crate::windows_writer_rotation::WriterRotation::Rotated(retired) => retired,
        crate::windows_writer_rotation::WriterRotation::Paused(next) => {
            *prepared = Some(PreparedWriter {
                encoder: next.encoder,
                stage,
                timing: next.timing,
            });
            return Ok(false);
        }
        crate::windows_writer_rotation::WriterRotation::Refused(cause, unused) => {
            // Return from the callback lock before closing an unused encoder.
            drop(unused);
            return Err(cause);
        }
    };
    let boundary_at = retired.boundary_at;
    // A queued callback may predate the wall-clock swap. Wait outside
    // its callback lock for the first new native frame and use that
    // one cut for both journal ranges and the old pixel hold. On a
    // still screen, retain the wall cut after this bounded wait.
    let first_new_native = await_first_native(&timing, Duration::from_millis(100));
    let (end_ms, media_cut_at) = match first_new_native {
        Some(native) => origin.native_cut(start, native).map_err(error)?,
        None => (elapsed_at(start, boundary_at), boundary_at),
    };
    if end_ms <= active.reserved_start_ms {
        return Err(error("next native writer cut precedes its reservation"));
    }
    let media_start_ms = media_start(&active.timing, origin, active.reserved_start_ms)?;
    let old_stage = std::mem::replace(&mut active.stage, WriterStage::Private(stage));
    let old_start_ms = active.reserved_start_ms;
    active.reserved_start_ms = end_ms;
    active.timing = timing.clone();
    let next_media_start = Box::new(move || media_start(&timing, origin, end_ms).ok().flatten());
    let sealed_timing = retired.timing.clone();
    let part = RetiredPart {
        stage: old_stage,
        reserved_start_ms: old_start_ms,
        media_start_ms,
        end_ms,
        boundary_at,
        next_start_ms: Some(end_ms),
        next_media_start: Some(next_media_start),
        timing: retired.timing,
        close_writer: Box::new(move || {
            let finished = retired.encoder.finish_after_control_stop(media_cut_at);
            sealed_timing.encoder_finished(Instant::now(), finished.is_ok());
            if let Ok(Some(held_ms)) = &finished {
                sealed_timing.held_pixel_duration(*held_ms);
            }
            finished
                .map(|_| ())
                .map_err(|cause| error(&cause.to_string()))
        }),
    };
    submit(publisher, part)?;
    Ok(true)
}
