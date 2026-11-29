use super::{
    is_transient_windows_replace_error, paths, platform_replace_retry_delays,
    read_retry::retry_busy, JobPersistenceNotice,
};
use cut_core::CutError;
use std::path::Path;

pub(super) fn quarantine(
    jobs_dir: &Path,
    source: &Path,
    filename: &str,
    reason: &str,
) -> Result<JobPersistenceNotice, CutError> {
    quarantine_with(
        jobs_dir,
        source,
        filename,
        reason,
        cfg!(windows),
        platform_replace_retry_delays(),
        |from, to| std::fs::rename(from, to),
    )
}

fn quarantine_with(
    jobs_dir: &Path,
    source: &Path,
    filename: &str,
    reason: &str,
    recognize_busy: bool,
    delays: &[std::time::Duration],
    mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<JobPersistenceNotice, CutError> {
    let quarantine_dir = paths::prepare_quarantine_dir(jobs_dir)?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let destination = quarantine_dir.join(format!(
        "{filename}.corrupt.{}.{}",
        std::process::id(),
        nonce
    ));
    paths::validate_jobs_dir(jobs_dir)?;
    let mut budget = std::time::Duration::from_millis(775);
    retry_busy(delays, &mut budget, || rename(source, &destination)).map_err(|error| {
        CutError::new(
            cut_core::error::codes::IO,
            format!("could not quarantine corrupt job record '{filename}'"),
            format!("{}: {error}", source.display()),
        )
        .with_suggested_action(
            if recognize_busy && is_transient_windows_replace_error(&error) {
                "Another program is using the file. Wait a moment and open the project again."
            } else {
                "Check disk space and write access to the project folder, then reopen the project."
            },
        )
    })?;
    let quarantine = destination
        .strip_prefix(jobs_dir)
        .unwrap_or(&destination)
        .to_string_lossy()
        .into_owned();
    tracing::warn!(record = %filename, quarantine = %quarantine, reason, "quarantined corrupt job record");
    Ok(JobPersistenceNotice {
        code: "job_record_quarantined".into(),
        record: filename.into(),
        message: reason.into(),
        quarantine,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::time::Duration;

    #[test]
    fn busy_rename_is_retried() {
        let project = tempfile::tempdir().unwrap();
        let jobs = project.path().join("jobs");
        std::fs::create_dir(&jobs).unwrap();
        let path = jobs.join("job_1.json");
        std::fs::write(&path, b"bad").unwrap();
        let mut attempts = 0;
        let notice = quarantine_with(
            &jobs,
            &path,
            "job_1.json",
            "bad",
            true,
            &[Duration::ZERO],
            |from, to| {
                attempts += 1;
                if attempts == 1 {
                    Err(io::Error::from_raw_os_error(32))
                } else {
                    std::fs::rename(from, to)
                }
            },
        )
        .unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(notice.code, "job_record_quarantined");
        assert!(!path.exists());
    }

    #[test]
    fn busy_rename_refusal_explains_what_to_do() {
        let project = tempfile::tempdir().unwrap();
        let jobs = project.path().join("jobs");
        std::fs::create_dir(&jobs).unwrap();
        let path = jobs.join("job_1.json");
        std::fs::write(&path, b"bad").unwrap();
        let error = quarantine_with(
            &jobs,
            &path,
            "job_1.json",
            "bad",
            true,
            &[Duration::ZERO],
            |_, _| Err(io::Error::from_raw_os_error(32)),
        )
        .unwrap_err();
        let text = format!("{error:?}");
        assert!(text.contains("job_1.json"));
        assert!(text.contains("Another program"));
        assert!(text.contains("open the project again"));
        assert_eq!(std::fs::read(path).unwrap(), b"bad");
    }
}
