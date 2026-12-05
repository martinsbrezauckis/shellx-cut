//! Publish one sealed writer, including a pause with no new picture.

use super::*;
use crate::macos_screen_writer::Boundary;

/// Close the active writer, then seal input at the verified screen boundary.
/// A failed region mode can end input earlier than the saved picture.
pub(super) fn switch_and_seal(
    writer: &ScreenWriter,
    next: Option<NativeSegment>,
    final_segment: bool,
    region_mode: Option<&crate::macos_region_mode::RegionModeGuard>,
    checkpoints: &Option<Checkpoints>,
    shared_stop_ms: Option<u64>,
    input: &mut Option<InputListener>,
) -> Result<(NativeSegment, Boundary, Option<InputSnapshot>)> {
    let region_mode_failed = final_segment
        && region_mode
            .as_ref()
            .is_some_and(|mode| mode.display_mode_failed());
    let switched = if region_mode_failed {
        writer.switch_after_region_mode_failure()
    } else {
        writer.switch(next)
    };
    let (old, boundary) = switched.map_err(|e| finish_error("switch screen writer", e))?;
    let capture_end_ms = boundary.elapsed_ms;
    if let Some(mode) = region_mode {
        mode.check(None);
    }
    let sealed_input = if final_segment {
        let input_end_ms = region_mode
            .and_then(crate::macos_region_mode::RegionModeGuard::failure_input_cut_ms)
            .map_or(capture_end_ms, |last_verified| {
                capture_end_ms.min(last_verified)
            });
        Some(
            input
                .take()
                .expect("input remains owned until Stop")
                .seal(compact_end(checkpoints, input_end_ms, shared_stop_ms))?,
        )
    } else {
        None
    };
    Ok((old, boundary, sealed_input))
}

pub(super) fn compact_end(
    checkpoints: &Option<Checkpoints>,
    at_ms: u64,
    shared_stop_ms: Option<u64>,
) -> u64 {
    checkpoints.as_ref().map_or(at_ms, |owner| {
        owner.compact_screen_stop_ms(at_ms, shared_stop_ms)
    })
}

pub(super) fn failed_activation(cfg: &CaptureConfig, start: Instant, attached_ms: u64) -> bool {
    cfg.clock
        .as_ref()
        .and_then(crate::CaptureClock::pause_gate)
        .and_then(|gate| {
            gate.resume_activation_status()
                .and_then(|status| status.failure)
                .filter(|failure| failure.opened_at == gate.last_recording_started_at())
        })
        .is_some_and(|failure| {
            failure.stream == crate::RecordingStream::ScreenVideo
                && failure
                    .opened_at
                    .and_then(|opened| opened.checked_duration_since(start))
                    .is_some_and(|elapsed| elapsed.as_millis() == u128::from(attached_ms))
        })
}

pub(super) fn publish(
    checkpoints: &mut Option<Checkpoints>,
    segment: Option<(u64, PathBuf)>,
    stage: Option<&record_recovery::PrivateStaging>,
    old: NativeSegment,
    boundary: &Boundary,
    attached_ms: u64,
    pausing: bool,
) -> Result<Vec<String>> {
    publish_with_mode(
        checkpoints,
        segment,
        stage,
        old,
        boundary,
        attached_ms,
        pausing,
        false,
    )
}

/// A failed post-open activation can have an active interval with zero new
/// pictures. Keep that elapsed interval by holding the last verified picture.
#[allow(clippy::too_many_arguments)]
pub(super) fn publish_after_activation_failure(
    checkpoints: &mut Option<Checkpoints>,
    segment: Option<(u64, PathBuf)>,
    stage: Option<&record_recovery::PrivateStaging>,
    old: NativeSegment,
    boundary: &Boundary,
    attached_ms: u64,
    pausing: bool,
) -> Result<Vec<String>> {
    publish_with_mode(
        checkpoints,
        segment,
        stage,
        old,
        boundary,
        attached_ms,
        pausing,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn publish_with_mode(
    checkpoints: &mut Option<Checkpoints>,
    segment: Option<(u64, PathBuf)>,
    stage: Option<&record_recovery::PrivateStaging>,
    old: NativeSegment,
    boundary: &Boundary,
    attached_ms: u64,
    pausing: bool,
    hold_empty_activation_failure: bool,
) -> Result<Vec<String>> {
    let completion = old.finish(boundary.pts_ns);
    // Drop the native owner before inspecting an empty stage or releasing it.
    drop(old);
    publish_sealed_part(
        checkpoints,
        segment,
        stage,
        completion,
        boundary,
        attached_ms,
        pausing,
        hold_empty_activation_failure,
    )
}

// From here on publication operates on the closed writer's result, without its native owner.
#[allow(clippy::too_many_arguments)]
pub(super) fn publish_sealed_part(
    checkpoints: &mut Option<Checkpoints>,
    segment: Option<(u64, PathBuf)>,
    stage: Option<&record_recovery::PrivateStaging>,
    completion: std::result::Result<(), String>,
    boundary: &Boundary,
    attached_ms: u64,
    pausing: bool,
    hold_empty_activation_failure: bool,
) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    match (checkpoints.as_mut(), segment) {
        (Some(owner), Some((sequence, staging))) => {
            let stage = stage.ok_or_else(|| {
                finish_error(
                    "finalize screen checkpoint",
                    "screen writer stage is missing",
                )
            })?;
            if hold_empty_activation_failure
                && pausing
                && boundary.window.frames == 0
                && boundary.elapsed_ms > attached_ms
                && !owner.published().1.is_empty()
            {
                owner
                    .publish_held_frame(
                        sequence,
                        &staging,
                        record_recovery::CheckpointFacts {
                            start_ms: attached_ms,
                            end_ms: boundary.elapsed_ms,
                            event_offset_ms: attached_ms,
                            audio_offset_ms: None,
                        },
                    )
                    .map_err(|_| screen_part_publication_error())?;
                owner.pause_start(boundary.elapsed_ms)?;
                return Ok(notes);
            }
            if pausing && boundary.window.frames == 0 {
                owner.pause_start_dropping_empty(
                    boundary.elapsed_ms,
                    sequence,
                    record_recovery::EmptyOpenPart {
                        accepted_frames: 0,
                        writer_closed: true,
                        encoder_path: stage.path(),
                    },
                )?;
                return Ok(notes);
            }
            if !pausing && boundary.window.frames == 0 && boundary.elapsed_ms == attached_ms {
                owner.discard_empty_open_at_stop(
                    sequence,
                    boundary.elapsed_ms,
                    record_recovery::EmptyOpenPart {
                        accepted_frames: 0,
                        writer_closed: true,
                        encoder_path: stage.path(),
                    },
                )?;
                return Ok(notes);
            }
            let (_, published) = owner.published();
            let previous_end = published.last().map(|checkpoint| checkpoint.facts.end_ms);
            let start_ms = segment_start_ms(
                boundary.window,
                attached_ms,
                previous_end,
                boundary.elapsed_ms,
            );
            let facts = |start_ms| record_recovery::CheckpointFacts {
                start_ms,
                end_ms: boundary.elapsed_ms,
                event_offset_ms: start_ms,
                audio_offset_ms: None,
            };
            let published = completion.map_err(|_| ()).and_then(|()| {
                record_recovery::publish_new_synced(stage.path(), &staging).map_err(|_| ())?;
                owner
                    .publish_without_decode(sequence, &staging, facts(start_ms))
                    .map(|_| ())
                    .map_err(|_| ())
            });
            if published.is_err() {
                match unfinished(previous_end, boundary.window) {
                    Unfinished::Fail => {
                        return Err(screen_part_publication_error());
                    }
                    Unfinished::Hold { start_ms, tell } => {
                        // After Resume, held picture facts start at that new
                        // active interval, never inside the preceding pause.
                        owner
                            .publish_held_frame(
                                sequence,
                                &staging,
                                facts(start_ms.max(attached_ms)),
                            )
                            .map_err(|_| screen_part_publication_error())?;
                        if tell {
                            notes.push("One screen part could not be saved. The previous picture is shown in its place.".into());
                        }
                    }
                }
            }
            if pausing {
                owner.pause_start(boundary.elapsed_ms)?;
            }
        }
        _ => completion.map_err(|_| screen_part_publication_error())?,
    }
    Ok(notes)
}

fn screen_part_publication_error() -> record_core::RecordError {
    finish_error(
        "finalize screen checkpoint",
        "The screen part could not be saved. Check the recording folder.",
    )
}
