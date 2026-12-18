//! Durable admission facts for jobs waiting on shared local capacity.

use super::{JobManager, JobState};
use serde::{Deserialize, Serialize};
use std::future::Future;

/// Why a queued job has not started yet. Optional and backward-compatible so
/// older records remain readable and non-limited jobs keep the compact shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobQueueInfo {
    /// Shared limiter key, such as `render`, `analysis`, or `proxy`.
    pub resource: String,
    /// Maximum jobs that may hold this resource concurrently.
    pub max_running: usize,
}

impl JobManager {
    /// Spawn behind a per-key limiter. The durable record names the constrained
    /// resource until its task actually acquires a slot.
    pub fn spawn_limited<F>(&self, job_id: &str, key: &str, max_running: usize, future: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.spawn_limited_after(job_id, key, max_running, None, future);
    }

    /// Keep a dependent job cancellable while it waits for its own proxy.
    /// No analysis permit is held during that wait.
    pub(crate) fn spawn_limited_after<F>(
        &self,
        job_id: &str,
        key: &str,
        max_running: usize,
        wait: Option<(String, tokio::sync::oneshot::Receiver<()>)>,
        future: F,
    ) where
        F: Future<Output = ()> + Send + 'static,
    {
        let capacity = max_running.max(1);
        let queue = JobQueueInfo {
            resource: key.to_string(),
            max_running: capacity,
        };
        self.update(job_id, |record| {
            record.state = JobState::Queued;
            if let Some((id, _)) = &wait {
                record.waiting_on = Some(super::JobDependencyInfo {
                    job_id: id.clone(),
                    kind: "proxy".into(),
                });
            } else {
                record.queue = Some(queue.clone());
            }
        });
        let limiter = self.limiter(key, capacity);
        let manager = self.clone();
        let owned_job_id = job_id.to_string();
        self.spawn(job_id, async move {
            if let Some((_, ready)) = wait {
                // A failed or cancelled proxy still allows analysis of the source.
                let _ = ready.await;
                manager.update(&owned_job_id, |record| {
                    record.waiting_on = None;
                    record.queue = Some(queue);
                });
            }
            let _permit = limiter.acquire_owned().await.expect("job limiter closed");
            manager.update(&owned_job_id, |record| {
                record.state = JobState::Running;
                record.queue = None;
            });
            future.await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::EventBus;
    use tokio::sync::oneshot;
    use tokio::time::{timeout, Duration};

    #[tokio::test]
    async fn proxy_first_leaves_analysis_free_and_releases_on_failure() {
        for failed in [false, true] {
            let jobs = JobManager::new(EventBus::new());
            let job = jobs.create("enrich");
            let (done, wait) = oneshot::channel();
            let (start, started) = oneshot::channel();
            jobs.spawn_limited_after(
                &job.job_id,
                "analysis",
                1,
                Some(("proxy-id".into(), wait)),
                async move {
                    start.send(()).unwrap();
                },
            );
            tokio::task::yield_now().await;
            let queued = jobs.get(&job.job_id).unwrap();
            assert_eq!(queued.state, JobState::Queued);
            assert_eq!(queued.waiting_on.unwrap().job_id, "proxy-id");
            assert!(queued.queue.is_none());
            timeout(
                Duration::from_secs(2),
                jobs.with_limit("analysis", 1, async {
                    if failed {
                        drop(done);
                    } else {
                        done.send(()).unwrap();
                    }
                    while jobs.get(&job.job_id).unwrap().waiting_on.is_some() {
                        tokio::task::yield_now().await;
                    }
                    let waiting = jobs.get(&job.job_id).unwrap();
                    assert_eq!(waiting.state, JobState::Queued);
                    assert!(waiting.waiting_on.is_none());
                    assert_eq!(waiting.queue.unwrap().resource, "analysis");
                }),
            )
            .await
            .unwrap();
            timeout(Duration::from_secs(2), started)
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn cancelling_enrichment_during_proxy_wait_never_launches_analysis() {
        let jobs = JobManager::new(EventBus::new());
        let job = jobs.create("enrich");
        let (done, wait) = oneshot::channel();
        let (start, started) = oneshot::channel();
        jobs.spawn_limited_after(
            &job.job_id,
            "analysis",
            1,
            Some(("proxy-id".into(), wait)),
            async move {
                let _ = start.send(());
            },
        );
        assert!(jobs.abort(&job.job_id).await.unwrap());
        assert!(done.send(()).is_err());
        assert!(started.await.is_err());
        assert!(jobs.get(&job.job_id).unwrap().waiting_on.is_none());
    }
}
