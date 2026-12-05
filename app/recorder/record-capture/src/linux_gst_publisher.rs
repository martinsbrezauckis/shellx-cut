//! Ordered background checkpoint publication for continuous Linux GStreamer fragments.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use record_core::Result;
use record_recovery::{CheckpointFacts, PrivateStaging};

use crate::checkpoint::Checkpoints;
use crate::linux_runtime::cap_err;

/// How many closed fragments may wait for the checkpoint worker. At the 15 s
/// cadence this is two minutes of backlog; more means the disk or the video
/// check cannot keep up, and the take ends with its closed fragments kept
/// instead of growing a queue without limit.
pub(crate) const PUBLISH_QUEUE_LIMIT: usize = 8;
/// How long Stop waits for the worker to publish what is queued.
pub(crate) const PUBLISH_FINISH_WAIT: Duration = Duration::from_secs(90);
/// How long a dropped publisher waits for its worker before leaving it behind.
const PUBLISH_DROP_WAIT: Duration = Duration::from_secs(30);

/// Checkpoint owner handed back after publication, with the last fragment end.
type PublishOutcome = Result<(Option<Checkpoints>, u64)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ClosedFragment {
    pub(crate) fragment_id: u32,
    pub(crate) offset_ns: u64,
    pub(crate) duration_ns: u64,
    pub(crate) is_final: bool,
    pub(crate) stop_elapsed_ms: Option<u64>,
}

#[derive(Debug, Default)]
pub(crate) struct FragmentOrderer {
    next_expected: u32,
    buffered: BTreeMap<u32, ClosedFragment>,
}

impl FragmentOrderer {
    pub(crate) fn push(&mut self, fragment: ClosedFragment) -> Vec<ClosedFragment> {
        self.buffered.insert(fragment.fragment_id, fragment);
        let mut ready = Vec::new();
        while let Some(next) = self.buffered.remove(&self.next_expected) {
            ready.push(next);
            self.next_expected = self.next_expected.saturating_add(1);
        }
        ready
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self.buffered.is_empty()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FragmentTiming {
    first_frame_ms: u64,
    first_offset_ns: Option<u64>,
    prev_end_ms: u64,
}

impl FragmentTiming {
    pub(crate) fn new(first_frame_ms: u64) -> Self {
        Self {
            first_frame_ms,
            first_offset_ns: None,
            prev_end_ms: first_frame_ms,
        }
    }

    pub(crate) fn next_facts(&mut self, fragment: &ClosedFragment) -> Result<CheckpointFacts> {
        let base_offset_ns = *self.first_offset_ns.get_or_insert(fragment.offset_ns);
        let rel_start_ms = fragment.offset_ns.saturating_sub(base_offset_ns) / 1_000_000;
        let rel_end_ms = fragment
            .offset_ns
            .saturating_add(fragment.duration_ns)
            .saturating_sub(base_offset_ns)
            / 1_000_000;
        let gst_start_ms = self.first_frame_ms.saturating_add(rel_start_ms);
        let gst_end_ms = self.first_frame_ms.saturating_add(rel_end_ms);
        let start_ms = if fragment.fragment_id == 0 {
            self.first_frame_ms
        } else {
            self.prev_end_ms.max(gst_start_ms)
        };
        let mut end_ms = gst_end_ms.max(start_ms.saturating_add(1));
        if fragment.is_final {
            if let Some(stop_ms) = fragment.stop_elapsed_ms {
                // The encoder may extend its last sparse packet beyond Stop.
                // The independent capture clock, not the packet, owns this end.
                if stop_ms <= start_ms {
                    return Err(cap_err(
                        "publish GStreamer fragment",
                        format!(
                            "final fragment starts at {start_ms} ms but Stop was at {stop_ms} ms"
                        ),
                    ));
                }
                end_ms = stop_ms;
            }
        }
        self.prev_end_ms = end_ms;
        Ok(CheckpointFacts {
            start_ms,
            end_ms,
            event_offset_ms: start_ms,
            audio_offset_ms: None,
        })
    }

    pub(crate) fn last_end_ms(&self) -> u64 {
        self.prev_end_ms
    }
}

enum StageAllocator {
    Checkpoints {
        root: PathBuf,
        initial_path: PathBuf,
        pending: Mutex<HashMap<u32, PrivateStaging>>,
    },
    SingleFile(PathBuf),
}

impl StageAllocator {
    fn reserve(&self, fragment_id: u32) -> std::result::Result<PathBuf, String> {
        match self {
            Self::SingleFile(path) => {
                if fragment_id != 0 {
                    return Err(format!(
                        "single-file GStreamer capture unexpectedly opened fragment {fragment_id}"
                    ));
                }
                Ok(path.clone())
            }
            Self::Checkpoints {
                root,
                initial_path,
                pending,
            } => {
                if fragment_id == 0 {
                    return Ok(initial_path.clone());
                }
                let stage = PrivateStaging::create(
                    root,
                    &format!("gst-fragment-{fragment_id:06}"),
                    "segment.mp4",
                )
                .map_err(|error| format!("reserve staging for fragment {fragment_id}: {error}"))?;
                let path = stage.path().to_path_buf();
                pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(fragment_id, stage);
                Ok(path)
            }
        }
    }

    /// Keep a closed fragment that was staged but never published: move it out
    /// of its private staging folder (which is deleted with the stage) to
    /// `unpublished-fragment-<id>.mp4` in the take's folder. Returns whether a
    /// stage was found and kept.
    fn preserve(&self, fragment_id: u32, take_dir: &Path) -> bool {
        let Some(stage) = self.take_stage(fragment_id) else {
            return false;
        };
        let kept = take_dir.join(format!("unpublished-fragment-{fragment_id:06}.mp4"));
        if let Err(error) = record_recovery::publish_new_synced(stage.path(), &kept) {
            eprintln!("fragment={fragment_id} kind={:?}", error.kind());
            // Dropping the stage would delete the file: leave the folder be.
            std::mem::forget(stage);
        }
        true
    }

    fn take_stage(&self, fragment_id: u32) -> Option<PrivateStaging> {
        match self {
            Self::SingleFile(_) => None,
            Self::Checkpoints { pending, .. } => pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&fragment_id),
        }
    }
}

#[derive(Clone)]
pub(crate) struct GstStageReserver {
    allocator: Arc<StageAllocator>,
}

impl GstStageReserver {
    pub(crate) fn reserve_fragment_path(
        &self,
        fragment_id: u32,
    ) -> std::result::Result<PathBuf, String> {
        self.allocator.reserve(fragment_id)
    }
}

pub(crate) struct BackgroundGstPublisher {
    allocator: Arc<StageAllocator>,
    sender: Option<mpsc::SyncSender<ClosedFragment>>,
    worker: Option<JoinHandle<()>>,
    /// The worker's outcome, sent as its last act.
    outcome: mpsc::Receiver<PublishOutcome>,
    first_failure: Arc<Mutex<Option<record_core::RecordError>>>,
}

impl BackgroundGstPublisher {
    pub(crate) fn start(
        checkpoints: Option<Checkpoints>,
        raw_path: PathBuf,
        root_dir: PathBuf,
        first_frame_ms: Arc<AtomicU64>,
    ) -> Result<Self> {
        Self::start_with_stall(
            checkpoints,
            raw_path,
            root_dir,
            first_frame_ms,
            Duration::ZERO,
        )
    }

    /// `start`, with the worker pausing `stall` before each fragment: a slow
    /// disk or a long video check, for the tests of the bounded queue and wait.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn start_with_stall(
        mut checkpoints: Option<Checkpoints>,
        raw_path: PathBuf,
        root_dir: PathBuf,
        first_frame_ms: Arc<AtomicU64>,
        stall: Duration,
    ) -> Result<Self> {
        let initial_reservation = checkpoints
            .as_mut()
            .map(|owner| owner.begin(0))
            .transpose()?;
        let allocator = Arc::new(match initial_reservation {
            Some((sequence, initial_path)) => {
                if sequence != 0 {
                    return Err(cap_err(
                        "start GStreamer checkpoint publisher",
                        format!("expected initial checkpoint sequence 0, got {sequence}"),
                    ));
                }
                StageAllocator::Checkpoints {
                    root: root_dir,
                    initial_path,
                    pending: Mutex::new(HashMap::new()),
                }
            }
            None => StageAllocator::SingleFile(raw_path),
        });
        let (sender, receiver) = mpsc::sync_channel::<ClosedFragment>(PUBLISH_QUEUE_LIMIT);
        let (outcome_tx, outcome) = mpsc::channel::<PublishOutcome>();
        let first_failure = Arc::new(Mutex::new(None));
        let worker_allocator = allocator.clone();
        let worker_first_ms = first_frame_ms.clone();
        let worker_failure = first_failure.clone();
        let worker = thread::Builder::new()
            .name("cut-gst-checkpoints".into())
            .spawn(move || {
                let result = run_worker(
                    checkpoints,
                    worker_allocator,
                    worker_first_ms,
                    &receiver,
                    stall,
                );
                if let Err(failure) = &result {
                    *worker_failure
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(failure.clone());
                }
                let _ = outcome_tx.send(result);
            })
            .map_err(|error| cap_err("spawn GStreamer checkpoint worker", error))?;
        Ok(Self {
            allocator,
            sender: Some(sender),
            worker: Some(worker),
            outcome,
            first_failure,
        })
    }

    pub(crate) fn stage_reserver(&self) -> GstStageReserver {
        GstStageReserver {
            allocator: self.allocator.clone(),
        }
    }

    pub(crate) fn submit(&self, fragment: ClosedFragment) -> Result<()> {
        if let Some(failure) = self.failure() {
            return Err(failure);
        }
        let sender = self
            .sender
            .as_ref()
            .ok_or_else(|| cap_err("publish GStreamer fragment", "checkpoint worker closed"))?;
        sender.try_send(fragment).map_err(|error| match error {
            mpsc::TrySendError::Full(_) => cap_err(
                "publish GStreamer fragment",
                format!(
                    "the recording is {PUBLISH_QUEUE_LIMIT} saved pieces ahead of the disk or the \
                     video check; the pieces closed so far are kept and the recording ends here"
                ),
            ),
            mpsc::TrySendError::Disconnected(_) => {
                cap_err("publish GStreamer fragment", "checkpoint worker exited")
            }
        })
    }

    /// Stage allocator shared with the capture's format-location callback.
    pub(crate) fn allocator_handle(&self) -> GstFragmentKeeper {
        GstFragmentKeeper {
            allocator: self.allocator.clone(),
        }
    }

    pub(crate) fn failure(&self) -> Option<record_core::RecordError> {
        self.first_failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Close the queue and wait up to `wait` for the worker to publish what is
    /// queued. A worker that does not finish in time is left behind (its thread
    /// ends when its current step does) and the caller gets a sentence.
    pub(crate) fn finish(mut self, wait: Duration) -> Result<(Option<Checkpoints>, u64)> {
        self.sender.take();
        match self.outcome.recv_timeout(wait) {
            Ok(outcome) => {
                if let Some(worker) = self.worker.take() {
                    let _ = worker.join();
                }
                outcome
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.worker.take();
                Err(cap_err(
                    "finish GStreamer checkpoints",
                    format!(
                        "saving the last pieces of the recording took longer than {:.0} seconds; \
                         the pieces already saved are kept",
                        wait.as_secs_f64().max(1.0)
                    ),
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(cap_err(
                "finish GStreamer checkpoints",
                "checkpoint worker panicked",
            )),
        }
    }
}

/// What can still be rescued from the stage allocator after the publisher is
/// gone: closed fragments that were staged but never published.
pub(crate) struct GstFragmentKeeper {
    allocator: Arc<StageAllocator>,
}

impl GstFragmentKeeper {
    /// Keep closed-but-unpublished fragments and report how many were kept.
    pub(crate) fn keep_closed(&self, closed_ids: &[u32], take_dir: &Path) -> usize {
        closed_ids
            .iter()
            .filter(|&&id| self.allocator.preserve(id, take_dir))
            .count()
    }
}

impl Drop for BackgroundGstPublisher {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            match self.outcome.recv_timeout(PUBLISH_DROP_WAIT) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                _ => {
                    let _ = worker.join();
                }
            }
        }
    }
}

fn run_worker(
    mut checkpoints: Option<Checkpoints>,
    allocator: Arc<StageAllocator>,
    first_frame_ms: Arc<AtomicU64>,
    receiver: &mpsc::Receiver<ClosedFragment>,
    stall: Duration,
) -> Result<(Option<Checkpoints>, u64)> {
    let mut timing: Option<FragmentTiming> = None;
    let mut published_any = false;
    for fragment in receiver {
        if !stall.is_zero() {
            thread::sleep(stall);
        }
        let timing = timing
            .get_or_insert_with(|| FragmentTiming::new(first_frame_ms.load(Ordering::Acquire)));
        let facts = match timing.next_facts(&fragment) {
            Ok(facts) => facts,
            Err(cause) => {
                if let Some(owner) = checkpoints.as_mut() {
                    if fragment.fragment_id == 0 {
                        if let Err(kind) = owner.preserve_failed_linux_gst_fragment(0) {
                            eprintln!("fragment=0 kind={kind:?}");
                        }
                    } else if let StageAllocator::Checkpoints { root, .. } = &*allocator {
                        allocator.preserve(fragment.fragment_id, root);
                    }
                }
                return Err(cause);
            }
        };
        if let Some(owner) = checkpoints.as_mut() {
            let seq = u64::from(fragment.fragment_id);
            let staging_path = if fragment.fragment_id == 0 {
                match &*allocator {
                    StageAllocator::Checkpoints { initial_path, .. } => initial_path.clone(),
                    StageAllocator::SingleFile(_) => unreachable!(),
                }
            } else {
                let stage = allocator.take_stage(fragment.fragment_id).ok_or_else(|| {
                    cap_err(
                        "publish GStreamer fragment",
                        format!(
                            "missing private stage for fragment {}",
                            fragment.fragment_id
                        ),
                    )
                })?;
                let (reserved_seq, reserved_path) = match owner.begin(facts.start_ms) {
                    Ok(reserved) => reserved,
                    Err(cause) => {
                        // Recovery can sweep the closed gst-fragment stage later.
                        std::mem::forget(stage);
                        return Err(cause);
                    }
                };
                if reserved_seq != seq {
                    std::mem::forget(stage);
                    return Err(cap_err(
                        "publish GStreamer fragment",
                        format!("checkpoint sequence mismatch: expected {seq}, got {reserved_seq}"),
                    ));
                }
                if let Err(cause) =
                    record_recovery::publish_new_synced(stage.path(), &reserved_path)
                {
                    // The allocator no longer owns this stage. Retain the
                    // closed MP4 instead of letting PrivateStaging unlink it.
                    std::mem::forget(stage);
                    return Err(cap_err(
                        "publish GStreamer fragment",
                        format!("install closed fragment {seq}: {cause}"),
                    ));
                }
                drop(stage);
                reserved_path
            };
            if let Err(cause) =
                owner.publish_linux_gst(seq, &staging_path, facts, fragment.is_final)
            {
                if let Err(kind) = owner.preserve_failed_linux_gst_fragment(seq) {
                    eprintln!("fragment={seq} kind={kind:?}");
                }
                return Err(cause);
            }
        }
        published_any = true;
    }
    if !published_any {
        return Err(cap_err(
            "capture screen",
            "GStreamer capture ended without a closed video fragment",
        ));
    }
    let final_end_ms = timing.map_or(0, |t| t.last_end_ms());
    Ok((checkpoints, final_end_ms))
}
