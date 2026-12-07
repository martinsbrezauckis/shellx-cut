//! Checkpoint publication without interrupting screen-sample delivery.
//! The next private writer accepts samples before the previous writer is
//! finished, probed or published. The journal still owns one open reservation.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use record_core::Result;
use screencapturekit::prelude::*;

use crate::checkpoint::Checkpoints;
use crate::input::{InputListener, InputSnapshot};
use crate::macos_finalization::stop_audio_at_video_boundary;
use crate::macos_screen_writer::{private_stage, NativeSegment, ScreenWriter};
use crate::macos_segment_frames::{keep_output_open, segment_start_ms, unfinished, Unfinished};
use crate::macos_segment_prepare::PrepareWorker;
use crate::macos_system_audio_spool::SystemAudioSpool;
use crate::macos_system_tap::{SystemAudioResult, SystemAudioTap};
use crate::CaptureConfig;

mod audio_pause;
pub(crate) use audio_pause::spawn_microphone;
mod finish;
mod fresh;
mod fresh_retry;
use finish::{spool_new_sound, StopOnError};
pub(crate) use fresh::FreshFrame;
#[cfg(test)]
#[allow(
    unused_imports,
    reason = "used only by the private tests wired in with CUT_PRIVATE_RUST_HOOKS"
)]
pub(crate) use resume::{camera_only_journal, settle_held_picture};
mod parts;
use parts::compact_end;
mod pause;
mod resume;
mod resume_source;
mod startup;
mod target;
pub(crate) use startup::{stream_callbacks, SourceStatus, StreamAdmission};

const SPOOL_EVERY: Duration = Duration::from_secs(1);

mod types;
pub(crate) use types::{finish_error, SegmentRun, SegmentsDone};

fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

pub(crate) fn record(run: SegmentRun<'_>) -> Result<SegmentsDone> {
    let SegmentRun {
        stream,
        mut stream_admission,
        mut region_mode,
        writer,
        mut writer_stage,
        mut fresh_frame,
        writer_size,
        mut segment,
        checkpoints,
        start,
        cfg,
        stop,
        source,
        source_owner,
        region_terminal,
        input_source_change,
        resume_monitor_id,
        audio_ready,
        sys_tap,
        input,
        out_dir,
        clear_preview,
        ffmpeg,
        ffprobe,
    } = run;
    let mut stop_on_error = StopOnError {
        stream,
        stop,
        clock: cfg.clock.clone().unwrap_or_default(),
        armed: true,
    };
    let mut input = Some(input);
    let mut spool = SystemAudioSpool::new(out_dir);
    let mut spooled_at = Instant::now();
    let mut notes = Vec::new();
    let mut active_target = cfg.clone();
    active_target.monitor_id = resume_monitor_id
        .map(str::to_owned)
        .or(active_target.monitor_id);
    let prepare = PrepareWorker::start(ffmpeg, ffprobe);
    let mut pending_prepare: Option<(usize, u64)> = None;
    let control = pause::PauseControl::register(cfg, &writer, stop)
        .map_err(|e| finish_error("register screen pause controls", e))?;
    if let Some(control) = &control {
        control.observe_audio(audio_ready);
    }
    let mut full_end = cfg.duration_ms.unwrap_or(u64::MAX / 4);
    let interval = checkpoints.as_ref().map(Checkpoints::interval_ms);
    let mut checkpoint_end = interval.unwrap_or(full_end);
    let mut attached_ms = 0;
    loop {
        checkpoint_end = checkpoint_end.min(full_end);
        let mut pause_command = None;
        while !stop.load(Ordering::Relaxed)
            && (elapsed_ms(start) < checkpoint_end
                || control.as_ref().is_some_and(|c| c.gate.is_paused()))
        {
            if region_mode.as_ref().is_some_and(|mode| !mode.check(None)) {
                break;
            }
            fresh_frame.poll(&mut notes);
            if let Some(control) = &control {
                control.observe_audio(audio_ready);
                if let Some(command) = control.screen.take() {
                    pause_command = Some(command);
                    break;
                }
            }
            thread::sleep(Duration::from_millis(20));
            if spooled_at.elapsed() >= SPOOL_EVERY {
                spooled_at = Instant::now();
                spool_new_sound(sys_tap.as_ref(), &mut spool);
            }
            let window = source
                .check_writer(&writer, cfg.clock.as_ref())
                .map_err(|e| finish_error("write screen sample", e))?;
            if let (Some((index, previous_end)), Some(first)) = (pending_prepare, window.first_ms) {
                if let Some(owner) = checkpoints.as_ref() {
                    let (root, published) = owner.published();
                    prepare.submit(root, published, index, first.max(previous_end));
                }
                pending_prepare = None;
            }
        }
        // A command can arrive while a prior part is being published. Its
        // press instant, not this later poll, decides the active-time limit.
        if pause_command.is_none() {
            pause_command = control.as_ref().and_then(|c| c.screen.take());
        }
        if let Some(mode) = region_mode.as_ref() {
            mode.check(None);
        }
        let pausing = pause_command.is_some();
        let deadline_reached = pause_command.as_ref().map_or_else(
            || elapsed_ms(start) >= full_end,
            |command| {
                command.at.saturating_duration_since(start).as_millis() >= u128::from(full_end)
            },
        );
        let final_segment = stop.load(Ordering::Relaxed) || deadline_reached;
        let window = source
            .check_writer(&writer, cfg.clock.as_ref())
            .map_err(|e| finish_error("write screen sample", e))?;
        if keep_output_open(final_segment || pausing, window) {
            checkpoint_end = checkpoint_end.saturating_add(interval.unwrap_or(full_end));
            continue;
        }
        if final_segment {
            if let (Some((index, previous_end)), Some(owner)) =
                (pending_prepare.take(), checkpoints.as_ref())
            {
                let (root, published) = owner.published();
                prepare.submit(
                    root,
                    published,
                    index,
                    window.first_ms.unwrap_or(previous_end).max(previous_end),
                );
            }
        }
        // Prepare the next file while the old writer still accepts samples.
        // Its private stage is not recovery proof until the preceding segment
        // has been published and the journal can reserve its single next slot.
        let next_stage = if final_segment || pausing {
            None
        } else {
            Some(
                private_stage(cfg.checkpoint.as_ref().expect("checkpoint configured"))
                    .map_err(|e| finish_error("reserve next screen writer", e))?,
            )
        };
        let next = next_stage
            .as_ref()
            .map(|stage| {
                NativeSegment::new(stage.path(), writer_size.0, writer_size.1, writer_size.2)
            })
            .transpose()
            .map_err(|e| finish_error("create next screen writer", e))?;
        let stopped_system_audio = if final_segment {
            finish::active(
                cfg,
                stop_on_error.stream,
                &writer,
                sys_tap,
                stop,
                clear_preview,
            )?
        } else {
            None
        };
        if pausing && !final_segment {
            writer
                .drain()
                .map_err(|e| finish_error("drain pictures before Pause", e))?;
        }
        let shared_stop_ms = control
            .as_ref()
            .filter(|_| final_segment)
            .map(|control| control.gate.logical_elapsed_ms_at(Instant::now()));
        let (old, boundary, sealed_input) = parts::switch_and_seal(
            &writer,
            next,
            final_segment,
            region_mode.as_ref(),
            checkpoints,
            shared_stop_ms,
            &mut input,
        )?;
        let capture_end_ms = boundary.elapsed_ms;
        // Capture is already writing the next file while this completion and
        // publication run. No sample delivery depends on their duration.

        let publish = if parts::failed_activation(cfg, start, attached_ms) {
            parts::publish_after_activation_failure
        } else {
            parts::publish
        };
        notes.extend(publish(
            checkpoints,
            segment.take(),
            writer_stage.as_ref(),
            old,
            &boundary,
            attached_ms,
            pausing,
        )?);
        writer_stage = next_stage;
        if final_segment {
            prepare.finish(checkpoints.as_ref().map(Checkpoints::published));

            stop_on_error.armed = false;
            return Ok(SegmentsDone {
                duration_ms: compact_end(checkpoints, capture_end_ms, shared_stop_ms),
                sealed_input: sealed_input.expect("Stop seals input"),
                stopped_system_audio,
                spool,
                notes,
            });
        }
        if let Some(command) = pause_command {
            let control = control.as_ref().expect("command has a registered owner");
            control.screen.reply(&command, false);
            let owner = checkpoints.as_mut().expect("pause requires checkpoints");
            if let Some(last) = owner.published().1.last() {
                pending_prepare = Some((owner.published().1.len() - 1, last.facts.end_ms));
            }
            let resumed = resume::wait(
                control,
                stop_on_error.stream,
                &mut stream_admission,
                &mut region_mode,
                &region_terminal,
                &input_source_change,
                &writer,
                writer_size,
                &mut active_target,
                start,
                command.at,
                stop,
                source_owner,
                owner,
                &mut fresh_frame,
                &mut || {
                    control.observe_audio(audio_ready);
                    if spooled_at.elapsed() >= SPOOL_EVERY {
                        spooled_at = Instant::now();
                        spool_new_sound(sys_tap.as_ref(), &mut spool);
                    }
                },
                &mut notes,
            )?;
            if let Some(resumed) = resumed {
                full_end = full_end.saturating_add(resumed.at_ms.saturating_sub(capture_end_ms));
                checkpoint_end = resumed.at_ms.saturating_add(interval.unwrap_or(full_end));
                attached_ms = resumed.at_ms;
                segment = Some(resumed.segment);
                writer_stage = Some(resumed.stage);
                continue;
            }
            let done = finish::paused(
                cfg,
                stop_on_error.stream,
                &writer,
                sys_tap,
                input.take().expect("input is owned until Stop"),
                checkpoints,
                if control.gate.screen_is_retired() {
                    u64::try_from(
                        control
                            .gate
                            .closed_at()
                            .unwrap_or_else(Instant::now)
                            .saturating_duration_since(start)
                            .as_millis(),
                    )
                    .unwrap_or(u64::MAX)
                } else {
                    capture_end_ms
                },
                clear_preview,
                prepare,
                spool,
                notes,
            )?;
            stop_on_error.armed = false;
            return Ok(done);
        }
        let owner = checkpoints
            .as_mut()
            .expect("checkpoint rotation configured");
        let (_, published) = owner.published();
        if let Some(last) = published.last() {
            let index = published.len() - 1;
            if let Some(first) = writer
                .window()
                .map_err(|e| finish_error("read next screen sample", e))?
                .first_ms
            {
                prepare.submit(
                    owner.published().0,
                    published.clone(),
                    index,
                    first.max(last.facts.end_ms),
                );
                pending_prepare = None;
            } else {
                pending_prepare = Some((index, last.facts.end_ms));
            }
        }
        attached_ms = capture_end_ms;
        segment = Some(owner.begin(capture_end_ms)?);
        checkpoint_end = checkpoint_end.saturating_add(interval.unwrap_or(full_end));
    }
}
