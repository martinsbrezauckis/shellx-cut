//! Serialize writer publication and pause facts under the one manifest owner.

use super::*;
use record_recovery::{CheckpointFacts, EmptyOpenPart};

pub(super) fn run_publication(
    mut checkpoints: Checkpoints,
    receiver: &Receiver<Publication>,
    first_path: PathBuf,
    prepare: Option<SyncSender<PreparePart>>,
    ffmpeg: &str,
    ffprobe: &str,
) -> Result<Checkpoints> {
    let mut logical = Some((0_u64, first_path));
    let mut expected_start = 0;
    for command in receiver {
        let (part, pause_reply) = match command {
            Publication::PreparePrevious(next_media_start_ms) => {
                let (root, published) = checkpoints.published();
                if let (Some(preparer), Some(index)) = (&prepare, published.len().checked_sub(1)) {
                    let _ = preparer.try_send(PreparePart {
                        root,
                        published,
                        index,
                        next_media_start_ms,
                    });
                }
                continue;
            }
            Publication::Resume(at_ms, settings_cut, reply) => {
                let result = if logical.is_some() {
                    Err(error("Windows recording already has an open writer"))
                } else {
                    checkpoints
                        .resume_segment_with_settings(at_ms, true, settings_cut)
                        .map(|slot| {
                            logical = Some(slot);
                            expected_start = at_ms;
                        })
                };
                // A failed private resume leaves the original paused prefix
                // available for Stop or a later retry on this same owner.
                let _ = reply.send(result);
                continue;
            }
            Publication::WithdrawResume(at_ms, reply) => {
                let result = if logical.is_some() && expected_start == at_ms {
                    // The reserved part is never published, even if the
                    // journal cannot take it back.
                    logical = None;
                    checkpoints.withdraw_resume(at_ms)
                } else {
                    Err(error("Windows has no resumed part to take back"))
                };
                let _ = reply.send(result);
                continue;
            }
            Publication::CameraOnlyResume(at_ms, generation, settings_cut, reply) => {
                let result = if logical.is_some() {
                    Err(error("Windows camera-only cut has an open screen writer"))
                } else {
                    checkpoints.resume_camera_segment(at_ms, generation, settings_cut)
                };
                let _ = reply.send(result);
                continue;
            }
            Publication::CameraOnlyPause(at_ms, reply) => {
                let result = if logical.is_some() {
                    Err(error("Windows camera-only pause has an open screen writer"))
                } else {
                    checkpoints.pause_start(at_ms)
                };
                let _ = reply.send(result);
                continue;
            }
            Publication::Finish if logical.is_none() => return Ok(checkpoints),
            Publication::Finish => break,
            Publication::Part(part) => (part, None),
            Publication::Pause(part, reply) => (part, Some(reply)),
        };
        let Some(slot) = logical.as_ref() else {
            let _ = (part.close_writer)();
            return Err(error("Windows writer arrived while the journal is paused"));
        };
        let paused = pause_reply.is_some();
        let result = publish_part(
            &mut checkpoints,
            slot,
            expected_start,
            part,
            paused,
            ffmpeg,
            ffprobe,
        );
        if let Some(reply) = pause_reply {
            let result = result.map(|_| ()).map_err(|_| {
                error("The paused recording could not be saved. Check the recording folder.")
            });
            let _ = reply.send(result.clone());
            result?;
            logical = None;
        } else if let Some((next_start_ms, next_media_start)) = result? {
            let prepare_start_ms = preparation_start(next_start_ms, next_media_start);
            let (root, published) = checkpoints.published();
            logical = Some(checkpoints.begin_windows_wgc(next_start_ms)?);
            expected_start = next_start_ms;
            if let Some(preparer) = &prepare {
                let _ = preparer.try_send(PreparePart {
                    root,
                    index: published.len() - 1,
                    published,
                    next_media_start_ms: prepare_start_ms,
                });
            }
        } else {
            return Ok(checkpoints);
        }
    }
    Err(error(
        "Windows checkpoint worker ended before the final writer",
    ))
}

type NextPart = Option<(u64, Option<Box<dyn FnOnce() -> Option<u64> + Send>>)>;

fn publish_part(
    checkpoints: &mut Checkpoints,
    logical: &(u64, PathBuf),
    expected_start: u64,
    part: RetiredPart,
    pause: bool,
    ffmpeg: &str,
    ffprobe: &str,
) -> Result<NextPart> {
    let empty_boundary = part.timing.accepted_frames() == 0
        && part.end_ms == part.reserved_start_ms
        && part.next_start_ms.is_none();
    let valid = if empty_boundary {
        true
    } else {
        valid_boundaries(part.reserved_start_ms, part.end_ms, part.next_start_ms)
    };
    if part.reserved_start_ms != expected_start || !valid {
        let _ = (part.close_writer)();
        return Err(error("Windows writer boundaries are out of order"));
    }
    let RetiredPart {
        mut stage,
        reserved_start_ms,
        media_start_ms,
        end_ms,
        boundary_at,
        next_start_ms,
        next_media_start,
        timing,
        close_writer,
    } = part;
    // Sequence zero can be reused after a zero-frame pause. Only the initial
    // writer uses the journal slot; later writers always use private stages.
    if matches!(stage, WriterStage::Journal) && logical.0 != 0 {
        let _ = close_writer();
        return Err(error(
            "Windows writer stage does not match its journal sequence",
        ));
    }
    let close_result = close_writer();
    timing.writer_sealed(boundary_at, close_result.is_ok());
    close_result?;
    if empty_boundary {
        let encoder_path = match &stage {
            WriterStage::Journal => logical.1.clone(),
            WriterStage::Private(private) => private
                .path()
                .ok_or_else(|| error("The empty recording part has no private stage."))?,
        };
        remove_empty_writer_header(&encoder_path)?;
        let empty = EmptyOpenPart {
            accepted_frames: 0,
            writer_closed: true,
            encoder_path: &encoder_path,
        };
        if pause {
            checkpoints.pause_start_dropping_empty(end_ms, logical.0, empty)?;
        } else {
            checkpoints.discard_empty_open_at_stop(logical.0, end_ms, empty)?;
        }
    } else {
        install_closed_stage(&mut stage, &logical.1)?;
        let start_ms =
            placed_media_start_ms(media_start_ms, reserved_start_ms, logical.0, &timing)?;
        if start_ms >= end_ms {
            return Err(error("Windows writer has no positive media span"));
        }
        checkpoints.publish_with_tools(
            logical.0,
            &logical.1,
            CheckpointFacts {
                start_ms,
                end_ms,
                event_offset_ms: start_ms,
                audio_offset_ms: None,
            },
            ffmpeg,
            ffprobe,
            Some(&timing),
        )?;
        if pause {
            checkpoints.pause_start(end_ms)?;
        }
    }
    let _ = timing.persist();
    Ok(next_start_ms.map(|next| (next, next_media_start)))
}

fn remove_empty_writer_header(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| error("The empty recording part has no private directory."))?;
    if !record_recovery::is_plain_dir(parent).map_err(|cause| error(&cause.to_string()))? {
        return Err(error("The empty recording directory is no longer local."));
    }
    match std::fs::symlink_metadata(path) {
        Err(cause) if cause.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => {
            if !record_recovery::is_plain_regular_file(path)
                .map_err(|cause| error(&cause.to_string()))?
            {
                return Err(error(
                    "The empty recording part is not an owned regular file.",
                ));
            }
            // Only a closed writer with zero accepted frames reaches here.
            // Its private reservation may contain MF headers, never pictures.
            std::fs::remove_file(path).map_err(|cause| error(&cause.to_string()))
        }
        Err(cause) => Err(error(&cause.to_string())),
    }
}
