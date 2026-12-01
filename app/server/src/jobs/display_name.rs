//! Optional human-facing job label, independent of the stable job kind.

use super::{JobManager, JobRecord};

impl JobManager {
    /// Create a queued job with its optional human-facing `display_name`
    /// included in the initial admission write.
    pub(crate) fn create_with_display_name(
        &self,
        kind: &str,
        display_name: Option<&str>,
    ) -> JobRecord {
        self.create_queued(kind, None, display_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{Event, EventBus};
    use crate::jobs::JobState;
    use crate::state::AppState;
    use cut_core::Actor;
    use serde_json::json;

    #[tokio::test]
    async fn display_name_survives_progress_without_changing_kind() {
        let bus = EventBus::new();
        let mut events = bus.subscribe();
        let jobs = JobManager::new(bus);
        let job =
            jobs.create_with_display_name("import_chain", Some("Adding recording to the project"));
        jobs.progress(&job.job_id, 0.2, Some("probing".into()));
        let saved = jobs.get(&job.job_id).unwrap();
        assert_eq!(saved.kind, "import_chain");
        assert_eq!(
            saved.display_name.as_deref(),
            Some("Adding recording to the project")
        );
        let Event::JobProgress {
            kind, display_name, ..
        } = events.recv().await.unwrap()
        else {
            panic!("expected progress")
        };
        assert_eq!(kind, "import_chain");
        assert_eq!(display_name.as_deref(), saved.display_name.as_deref());
    }

    #[tokio::test]
    async fn display_name_persists_at_admission_and_survives_restart_and_reopen() {
        let root = tempfile::tempdir().unwrap();
        let project_dir = root.path().join("display-name.cutproj");

        // 1) Admitted job record has display_name on disk immediately in its first write,
        // and a failing later write does not fail the job or lose display_name.
        let mgr = JobManager::new(EventBus::new());
        std::fs::create_dir_all(&project_dir).unwrap();
        mgr.attach_project(&project_dir).unwrap();
        let job =
            mgr.create_with_display_name("import_chain", Some("Adding recording to the project"));
        assert_eq!(job.persistence_error, None);
        let on_disk: JobRecord = serde_json::from_str(
            &std::fs::read_to_string(
                project_dir
                    .join("jobs")
                    .join(format!("{}.json", job.job_id)),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(on_disk.kind, "import_chain");
        assert_eq!(
            on_disk.display_name.as_deref(),
            Some("Adding recording to the project")
        );

        // Simulate engine restart while the job was active: attach_project marks it interrupted
        // and preserves display_name.
        let restarted = JobManager::new(EventBus::new());
        restarted.attach_project(&project_dir).unwrap();
        let recovered = restarted.get(&job.job_id).unwrap();
        assert_eq!(recovered.state, JobState::Failed);
        assert_eq!(recovered.kind, "import_chain");
        assert_eq!(
            recovered.display_name.as_deref(),
            Some("Adding recording to the project")
        );

        // If later writes fail after admission, the active job keeps running in memory with its name.
        let jobs_dir = project_dir.join("jobs");
        std::fs::remove_dir_all(&jobs_dir).unwrap();
        std::fs::write(&jobs_dir, b"not a directory").unwrap();
        mgr.progress(&job.job_id, 0.5, Some("probing".into()));
        let live = mgr.get(&job.job_id).unwrap();
        assert_eq!(live.state, JobState::Running);
        assert!(live.persistence_error.is_some());
        assert_eq!(
            live.display_name.as_deref(),
            Some("Adding recording to the project")
        );

        // 2) Full AppState reopen + jobs.list preserves display_name and kind.
        let reopen_dir = root.path().join("reopen-name.cutproj");
        let state = AppState::new();
        let created = crate::dispatch::dispatch(
            &state,
            "project.create",
            json!({"name": "reopen-name", "dir": reopen_dir}),
            Actor::system(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let named = state
            .jobs
            .create_with_display_name("import_chain", Some("Adding recording to the project"));
        state
            .jobs
            .finish(&named.job_id, json!({"placement": {"placed": false}}));

        let reopened = AppState::new();
        let open = crate::dispatch::dispatch(
            &reopened,
            "project.open",
            json!({"path": reopen_dir}),
            Actor::system(),
        )
        .await;
        assert!(open.ok, "{:?}", open.error);
        let listed =
            crate::dispatch::dispatch(&reopened, "jobs.list", json!({}), Actor::system()).await;
        assert!(listed.ok, "{:?}", listed.error);
        let jobs_json = listed.result.unwrap()["jobs"].as_array().unwrap().clone();
        let found = jobs_json
            .iter()
            .find(|row| row["job_id"] == named.job_id)
            .expect("named job in jobs.list after reopen");
        assert_eq!(found["kind"], "import_chain");
        assert_eq!(found["display_name"], "Adding recording to the project");
    }
}
