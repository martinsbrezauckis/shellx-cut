const PACKAGE_INACTIVITY_TIMEOUT: Duration = Duration::from_secs(15);
const PACKAGE_MAX_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const PACKAGE_PROGRESS_PERSIST_INTERVAL: Duration = Duration::from_millis(500);
const PACKAGE_PROGRESS_PERSIST_DELTA: f32 = 0.01;

#[derive(Clone)]
struct PackageActivity {
    tx: tokio::sync::watch::Sender<u64>,
}

impl PackageActivity {
    fn channel() -> (Self, tokio::sync::watch::Receiver<u64>) {
        let (tx, rx) = tokio::sync::watch::channel(0);
        (Self { tx }, rx)
    }

    fn mark(&self) {
        self.tx.send_modify(|seq| *seq = seq.wrapping_add(1));
    }
}

struct PackageProgressReporter {
    jobs: crate::jobs::JobManager,
    job_id: String,
    activity: PackageActivity,
    last_progress: f32,
    last_message: Option<String>,
    last_emit: std::time::Instant,
}

impl PackageProgressReporter {
    fn new(jobs: crate::jobs::JobManager, job_id: String, activity: PackageActivity) -> Self {
        Self {
            jobs,
            job_id,
            activity,
            last_progress: -1.0,
            last_message: None,
            last_emit: std::time::Instant::now(),
        }
    }

    fn report(&mut self, progress: f32, message: String) {
        self.activity.mark();
        let clamped = progress.clamp(0.0, 1.0);
        let message_changed = self.last_message.as_deref() != Some(message.as_str());
        let progressed = clamped - self.last_progress >= PACKAGE_PROGRESS_PERSIST_DELTA;
        let elapsed = self.last_emit.elapsed() >= PACKAGE_PROGRESS_PERSIST_INTERVAL;
        if message_changed || progressed || elapsed {
            self.last_progress = clamped;
            self.last_message = Some(message.clone());
            self.last_emit = std::time::Instant::now();
            self.jobs.progress(&self.job_id, clamped, Some(message));
        }
    }
}

/// On inactivity or overall timeout, signal the blocking worker and
/// terminalize the job immediately. Waiting for a filesystem call to return
/// would make the Cut runtime itself unavailable. The detached worker can only
/// finish private-stage work; the cancellation gate before publication prevents
/// it from exposing a package or racing a later project transition.
async fn await_bounded_package_work<T: Send + 'static>(
    inactivity_timeout: Duration,
    max_timeout: Duration,
    mut progress_rx: tokio::sync::watch::Receiver<u64>,
    work: impl Future<Output = Result<T, CutError>>,
) -> Result<T, CutError> {
    let cancellation = crate::jobs::current_job_cancellation();
    let start = tokio::time::Instant::now();
    let overall_deadline = start + max_timeout;
    let overall_sleep = tokio::time::sleep_until(overall_deadline);
    tokio::pin!(overall_sleep);
    let mut inactivity_deadline = (start + inactivity_timeout).min(overall_deadline);
    let mut watch_active = true;
    tokio::pin!(work);
    loop {
        let inactivity_sleep = tokio::time::sleep_until(inactivity_deadline);
        tokio::pin!(inactivity_sleep);
        tokio::select! {
            biased;
            result = &mut work => return result,
            _ = &mut overall_sleep => {
                cancellation.request_cancel();
                return Err(package_timeout_error(
                    "The package took longer than the maximum allowed time.",
                ));
            }
            _ = &mut inactivity_sleep => {
                cancellation.request_cancel();
                return Err(package_timeout_error(
                    "The package stopped making progress.",
                ));
            }
            changed = async {
                if watch_active {
                    progress_rx.changed().await.is_ok()
                } else {
                    std::future::pending::<bool>().await
                }
            } => {
                if changed {
                    inactivity_deadline =
                        (tokio::time::Instant::now() + inactivity_timeout).min(overall_deadline);
                } else {
                    watch_active = false;
                }
            }
        }
    }
}

fn package_timeout_error(cause: &'static str) -> CutError {
    CutError::new(error_codes::JOB_FAILED, "portable package timed out", cause)
        .with_suggested_action(
        "retry the package; if it persists, check the destination volume and available disk space",
    )
}
