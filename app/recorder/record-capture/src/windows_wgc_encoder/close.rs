//! Bounded WGC transcode worker close and background reaper on timeout.

use super::*;
use std::time::Duration;
use windows::Win32::Media::MediaFoundation::MF_E_SINK_NO_SAMPLES_PROCESSED;

/// How long closing a WGC encoder may wait for Media Foundation's transcode
/// worker to flush and exit, matching Windows camera Stop's 10-second bound.
pub(super) const CLOSE_DEADLINE: Duration = Duration::from_secs(10);

type Transcode = JoinHandle<windows::core::Result<()>>;
type Joined = std::thread::Result<windows::core::Result<()>>;

pub(super) struct Worker {
    pub(super) handle: Transcode,
    pub(super) reaper: Reaper,
}

/// Prepare the join thread before starting MF. Even a failed thread launch
/// then needs no synchronous fallback and cannot strand a running worker.
pub(super) struct Reaper {
    slot: reaper_registry::WorkerSlot,
    join: mpsc::Sender<Transcode>,
    joined: mpsc::Receiver<Joined>,
    retain: mpsc::Sender<RetainedClose>,
}

impl Reaper {
    pub(super) fn start() -> Result<Self, Error> {
        Self::start_with(|job| {
            std::thread::Builder::new()
                .name("cut-wgc-encoder-reaper".into())
                .spawn(job)
                .map(drop)
        })
    }

    pub(super) fn start_with(
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    ) -> Result<Self, Error> {
        let slot =
            reaper_registry::reserve_worker_slot().ok_or_else(crate::wgc_reaper_active_error)?;
        let (join, worker) = mpsc::channel::<Transcode>();
        // A rendezvous makes delivery exclusive: either close receives the
        // result, or the receiver disconnects and cleanup belongs here.
        let (complete, joined) = mpsc::sync_channel(0);
        let (retain, retained) = mpsc::channel();
        spawn(Box::new(move || {
            // Setup may fail before the encoder is created.
            let Ok(worker) = worker.recv() else { return };
            if let Err(mpsc::SendError(result)) = complete.send(worker.join()) {
                if let Ok(close) = retained.recv() {
                    finish_retained_close(close, result);
                }
            }
        }))?;
        Ok(Self {
            slot,
            join,
            joined,
            retain,
        })
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReaperOutcome {
    Ok,
    Empty,
    Error(u32),
    Panic,
}

struct RetainedClose {
    source: Option<crate::windows_wgc_encoder_setup::SampleSource>,
    scheduling_failure: Arc<Mutex<Option<windows::core::Error>>>,
    stage: Option<record_recovery::PrivateStaging>,
    slot: reaper_registry::WorkerSlot,
    #[cfg(test)]
    observer: Option<std::sync::mpsc::Sender<ReaperOutcome>>,
}

pub(super) fn timeout_message(deadline: Duration) -> String {
    if deadline == CLOSE_DEADLINE {
        "WGC video encoder did not finish closing within ten seconds".into()
    } else if deadline.subsec_nanos() == 0 {
        format!(
            "WGC video encoder did not finish closing within {} seconds",
            deadline.as_secs()
        )
    } else {
        format!(
            "WGC video encoder did not finish closing within {} ms",
            deadline.as_millis()
        )
    }
}

pub(super) fn close_with_deadline(
    encoder: &mut WgcVideoEncoder,
    deadline: Duration,
) -> Result<(), Error> {
    // Closing the channel supplies EOS to every pending sample request.
    encoder.sender.take();
    let Some(worker) = encoder.worker.take() else {
        let retired = retire_source(&mut encoder.source);
        if let Some(error) = take_scheduling_failure(&encoder.scheduling_failure) {
            return Err(error.into());
        }
        retired?;
        return Ok(());
    };
    let Reaper {
        slot,
        join,
        joined,
        retain,
    } = worker.reaper;
    // The prestarted reaper has no exit before receiving this handle.
    join.send(worker.handle)
        .expect("WGC reaper awaiting transcode");
    let result = match joined.recv_timeout(deadline) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            return Err("WGC reaper terminated early".into())
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            drop(joined);
            let stage = encoder
                .stage
                .as_ref()
                .and_then(record_recovery::SharedPrivateStaging::take);
            let slot =
                slot.register_timeout(stage.as_ref().map(|stage| stage.path().to_path_buf()));
            // Stop admitting samples now. Leave WinRT handler removal to
            // SampleSource::drop on the reaper so a stalled MF source can't
            // make the caller wait in RemoveSampleRequested after timeout.
            if let Some(source) = &encoder.source {
                source.feed.retire();
            }
            retain
                .send(RetainedClose {
                    source: encoder.source.take(),
                    scheduling_failure: encoder.scheduling_failure.clone(),
                    stage,
                    slot,
                    #[cfg(test)]
                    observer: encoder.reaper_observer.take(),
                })
                .expect("WGC reaper awaiting timed-out resources");
            return Err(timeout_message(deadline).into());
        }
    };
    let result = result
        .map_err(|_| Error::from("WGC transcoder thread panicked"))
        .and_then(|result| result.map_err(Error::from))
        .or_else(|error| {
            crate::windows_wgc_empty_segment::close_result(encoder.offered_samples > 0, error)
                .map(|_| ())
        });
    let retired = retire_source(&mut encoder.source);
    result?;
    if let Some(error) = take_scheduling_failure(&encoder.scheduling_failure) {
        return Err(error.into());
    }
    retired?;
    Ok(())
}

fn retire_source(
    source: &mut Option<crate::windows_wgc_encoder_setup::SampleSource>,
) -> windows::core::Result<()> {
    if let Some(source) = source.as_mut() {
        source.retire()?;
    }
    Ok(())
}

fn take_scheduling_failure(
    scheduling_failure: &Arc<Mutex<Option<windows::core::Error>>>,
) -> Option<windows::core::Error> {
    scheduling_failure
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

fn finish_retained_close(mut retained: RetainedClose, result: Joined) {
    let outcome = log_late_result(result);
    // Keep SampleSource and scheduling state alive until MF's worker exits.
    drop(retained.source.take());
    drop(retained.scheduling_failure);
    if let Some(stage) = retained.stage.take() {
        if let Err(err) = stage.cleanup() {
            eprintln!(
                "wgc_encoder_reaper outcome=stage_cleanup_failed kind={:?}",
                err.kind()
            );
        }
    }
    drop(retained.slot);
    #[cfg(test)]
    if let Some(observer) = retained.observer.take() {
        let _ = observer.send(outcome);
    }
    let _ = outcome;
}

fn log_late_result(result: Joined) -> ReaperOutcome {
    match result {
        Ok(Ok(())) => {
            eprintln!("wgc_encoder_reaper outcome=late_ok");
            ReaperOutcome::Ok
        }
        Ok(Err(err)) => {
            let hresult = err.code().0 as u32;
            if err.code() == MF_E_SINK_NO_SAMPLES_PROCESSED {
                eprintln!("wgc_encoder_reaper outcome=late_empty hresult=0x{hresult:08x}");
                ReaperOutcome::Empty
            } else {
                eprintln!("wgc_encoder_reaper outcome=late_error hresult=0x{hresult:08x}");
                ReaperOutcome::Error(hresult)
            }
        }
        Err(_) => {
            eprintln!("wgc_encoder_reaper outcome=late_panic");
            ReaperOutcome::Panic
        }
    }
}
