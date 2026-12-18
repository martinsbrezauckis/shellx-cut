//! Take back a journaled Resume that capture never admitted.

use crate::contract::ManifestError;
use crate::journal::Entry;
use crate::manifest::ManifestOwner;
use crate::writer_fence::WriterFence;
use std::sync::atomic::Ordering;

/// The helper has not started writing.
const PENDING: u8 = 0;
/// The helper committed to the write; the caller can no longer cancel it.
const WRITING: u8 = 1;
/// The deadline passed first: the helper must write nothing.
const CANCELLED: u8 = 2;

impl ManifestOwner {
    /// Stop won while the Resume "pause ended" append at `at_ms` was running:
    /// the append is on disk, but the take never recorded after the pause.
    /// Pause again at that same instant, dropping the part reserved with it.
    /// This is the take's durable recorded-time bound: no recorded time lies
    /// between the two pauses, and the dropped part cannot be published.
    /// On any failure this owner refuses every further write.
    pub fn withdraw_resume(&mut self, at_ms: u64) -> Result<(), ManifestError> {
        let result = self.append_withdrawal(at_ms);
        if result.is_err() {
            self.write_blocked = true;
        }
        result
    }

    /// The same take-back, bounded: the append runs on a helper thread and
    /// this call returns within `deadline` even if the drive never answers.
    ///
    /// The owner is write-blocked from the moment the append is handed off. It
    /// is unblocked only when the append finished in time; on a stall or a
    /// failure it stays blocked, so the reserved part can never be published
    /// and the take is saved only up to the pause (the published checkpoints).
    /// A stalled append that completes later still writes the same correct
    /// "pause again" entry: nothing else can append to a blocked owner.
    /// `before_write` runs on the helper thread first (a test stand-in for a
    /// stalled drive).
    pub fn withdraw_resume_within(
        &mut self,
        at_ms: u64,
        deadline: std::time::Duration,
        before_write: impl FnOnce() + Send + 'static,
    ) -> Result<(), ManifestError> {
        let result = self.append_withdrawal_within(
            at_ms,
            deadline,
            before_write,
            #[cfg(test)]
            None,
        );
        if result.is_err() {
            self.write_blocked = true;
        }
        result
    }

    /// Test stand-in for a drive that stalls INSIDE the write: `in_write`
    /// runs on the helper after it has started writing.
    #[cfg(test)]
    pub(crate) fn withdraw_resume_within_stalled_in_write(
        &mut self,
        at_ms: u64,
        deadline: std::time::Duration,
        in_write: Box<dyn FnOnce() + Send>,
    ) -> Result<(), ManifestError> {
        let result = self.append_withdrawal_within(at_ms, deadline, || {}, Some(in_write));
        if result.is_err() {
            self.write_blocked = true;
        }
        result
    }

    fn append_withdrawal_within(
        &mut self,
        at_ms: u64,
        deadline: std::time::Duration,
        before_write: impl FnOnce() + Send + 'static,
        #[cfg(test)] in_write: Option<Box<dyn FnOnce() + Send>>,
    ) -> Result<(), ManifestError> {
        let (pauses, dropped) = self.plan_withdrawal(at_ms)?;
        let bytes = serde_json::to_vec(&Entry::PauseStart {
            at_ms,
            dropped_open_sequence: dropped,
        })?;
        let path = self.root.join(crate::manifest::MANIFEST_FILE);
        let file = self
            .file
            .try_clone()
            .map_err(|source| crate::manifest::io(&path, source))?;
        // Closed for every other writer until the append is known to be done.
        self.write_blocked = true;
        // Fence the journal until the helper finishes with its file, even
        // if the caller times out before then (see `writer_fence`).
        let writer_fence = WriterFence::enter(&self.root, &file)?;
        let state = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(PENDING));
        let helper_state = std::sync::Arc::clone(&state);
        let (sender, receiver) = std::sync::mpsc::channel();
        let helper_path = path.clone();
        std::thread::Builder::new()
            .name("resume-take-back".into())
            .spawn(move || {
                // Dropped last: the fence outlives the file handle and any
                // rollback, so a rollback only ever runs as the fenced writer.
                let fence = writer_fence;
                let mut file = file;
                before_write();
                // The write lock of the journal: a writer that is inside its
                // write (rollback included) finishes first, so the length read
                // below is read after it. Anything that arrives later finds
                // the fence registered and refuses.
                // Inside it the journal at the path must still be this
                // file: if the torn-tail repair replaced it meanwhile, the
                // take-back is refused like a cancelled one and writes nothing.
                let result = match fence.section(&file) {
                    Err(error) => {
                        let _ = helper_state.compare_exchange(
                            PENDING,
                            CANCELLED,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        );
                        Err(error)
                    }
                    Ok(section) => {
                        // Past the deadline the caller cancels a helper that has not
                        // started: it then writes nothing at all.
                        if helper_state
                            .compare_exchange(PENDING, WRITING, Ordering::AcqRel, Ordering::Acquire)
                            .is_err()
                        {
                            return;
                        }
                        #[cfg(test)]
                        if let Some(in_write) = in_write {
                            in_write();
                        }
                        crate::manifest_append::append_bytes_checked(
                            section,
                            &mut file,
                            &helper_path,
                            &bytes,
                            #[cfg(test)]
                            None,
                        )
                        .map_err(|(error, _)| error)
                    }
                };
                // The caller can reopen the journal as soon as it receives
                // either result. Release the file and then its fence first.
                drop(file);
                drop(fence);
                let _ = sender.send(result);
            })
            .map_err(|source| crate::manifest::io(&path, source))?;
        match receiver.recv_timeout(deadline) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                // Cancelled if it has not started writing. If it has, a thread
                // blocked inside the OS write cannot be stopped: its record is
                // the valid take-back and nothing else can write meanwhile.
                let _ =
                    state.compare_exchange(PENDING, CANCELLED, Ordering::AcqRel, Ordering::Acquire);
                return Err(ManifestError::Invalid(
                    "the paused recording's take-back did not finish in time".into(),
                ));
            }
        }
        self.write_blocked = false;
        self.manifest.openings.clear();
        self.manifest.pauses = pauses;
        if let Some(staging) = self.staging.take() {
            let _ = staging.cleanup();
        }
        Ok(())
    }

    /// Validate the take-back at `at_ms`: the pause list after it and the
    /// sequence of the reserved part it drops.
    fn plan_withdrawal(
        &self,
        at_ms: u64,
    ) -> Result<(crate::pause::PauseSpans, Option<u64>), ManifestError> {
        self.ensure_writable()?;
        let refused = || ManifestError::Invalid("no resume at this instant to take back".into());
        if self.manifest.receipt.is_some()
            || self.manifest.pauses.open_start_ms().is_some()
            || self.manifest.pauses.last_end_ms() != Some(at_ms)
        {
            return Err(refused());
        }
        // A camera-only Resume reserves no screen part.
        let dropped = match self.manifest.openings.as_slice() {
            [] => None,
            [open] if open.start_ms == at_ms => Some(open.sequence),
            _ => return Err(refused()),
        };
        let last_checkpoint_end = self
            .manifest
            .checkpoints
            .last()
            .map_or(0, |checkpoint| checkpoint.facts.end_ms);
        let mut pauses = self.manifest.pauses.clone();
        pauses.push_open(at_ms, last_checkpoint_end)?;
        Ok((pauses, dropped))
    }

    fn append_withdrawal(&mut self, at_ms: u64) -> Result<(), ManifestError> {
        let (pauses, dropped) = self.plan_withdrawal(at_ms)?;
        self.append(&Entry::PauseStart {
            at_ms,
            dropped_open_sequence: dropped,
        })?;
        self.manifest.openings.clear();
        self.manifest.pauses = pauses;
        if let Some(staging) = self.staging.take() {
            let _ = staging.cleanup();
        }
        Ok(())
    }
}
