use super::tests::record;
use super::*;
use crate::jobs::JobState;
use std::time::Duration;

#[test]
fn busy_record_is_retried_and_recovered() {
    let project = tempfile::tempdir().unwrap();
    let jobs = project.path().join("jobs");
    std::fs::create_dir(&jobs).unwrap();
    let path = jobs.join("job_001.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&record("job_001", JobState::Done)).unwrap(),
    )
    .unwrap();
    let mut attempts = 0;
    let recovered = recover_with_read(
        project.path(),
        LoadBudget::default(),
        |p| std::fs::remove_file(p),
        true,
        |p, budget| {
            super::read_retry::retry_busy(&[Duration::ZERO], budget, || {
                attempts += 1;
                if attempts == 1 {
                    Err(io::Error::from_raw_os_error(32))
                } else {
                    cut_core::store::read_bounded_cache_detailed(p, MAX_JOB_RECORD_BYTES)
                }
            })
        },
    )
    .unwrap();
    assert_eq!(attempts, 2);
    assert_eq!(recovered.records.len(), 1);
    assert!(recovered.notices.is_empty());
    assert!(!jobs.join("quarantine").exists());
}

#[test]
fn busy_record_stays_in_place_and_counts_toward_next_sequence() {
    let project = tempfile::tempdir().unwrap();
    let jobs = project.path().join("jobs");
    std::fs::create_dir(&jobs).unwrap();
    let bytes = serde_json::to_vec(&record("job_099", JobState::Done)).unwrap();
    let busy = jobs.join("job_099.json");
    std::fs::write(&busy, &bytes).unwrap();
    std::fs::write(
        jobs.join("job_001.json"),
        serde_json::to_vec(&record("job_001", JobState::Done)).unwrap(),
    )
    .unwrap();
    let mut busy_attempts = 0;
    let recovered = recover_with_read(
        project.path(),
        LoadBudget::default(),
        |p| std::fs::remove_file(p),
        true,
        |p, budget| {
            super::read_retry::retry_busy(&[Duration::ZERO; 5], budget, || {
                if p == busy {
                    busy_attempts += 1;
                    Err(io::Error::from_raw_os_error(32))
                } else {
                    cut_core::store::read_bounded_cache_detailed(p, MAX_JOB_RECORD_BYTES)
                }
            })
        },
    )
    .unwrap();
    assert_eq!(busy_attempts, 6);
    assert_eq!(std::fs::read(&busy).unwrap(), bytes);
    assert_eq!(recovered.records.len(), 1);
    assert_eq!(recovered.next_seq, 99);
    assert_eq!(recovered.notices[0].code, "job_record_busy");
    assert!(!jobs.join("quarantine").exists());
}

#[cfg(windows)]
#[test]
fn windows_real_no_sharing_reader_preserves_twenty_records_on_fifty_opens() {
    struct Reader {
        process: std::process::Child,
        stop: std::path::PathBuf,
    }
    impl Drop for Reader {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.stop, b"stop");
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                if self.process.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
    let project = tempfile::tempdir().unwrap();
    let jobs = project.path().join("jobs");
    std::fs::create_dir(&jobs).unwrap();
    let mut originals = Vec::new();
    for id in 1..=20 {
        let id = format!("job_{id:03}");
        let path = jobs.join(format!("{id}.json"));
        let bytes = serde_json::to_vec(&record(&id, JobState::Done)).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        originals.push((path, bytes));
    }
    let ready = project.path().join("reader-ready");
    let stop = project.path().join("reader-stop");
    let script = r#"
        $count = 0
        while (-not (Test-Path -LiteralPath $env:CUT_READER_STOP)) {
            Get-ChildItem -LiteralPath $env:CUT_READER_JOBS -Filter 'job_*.json' -File | ForEach-Object {
                try {
                    $f = [IO.File]::Open($_.FullName, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::None)
                    $count++
                    [IO.File]::WriteAllText($env:CUT_READER_READY, "$count")
                    Start-Sleep -Milliseconds 2
                    $f.Dispose()
                } catch { }
            }
        }
    "#;
    let process = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("CUT_READER_JOBS", &jobs)
        .env("CUT_READER_READY", &ready)
        .env("CUT_READER_STOP", &stop)
        .spawn()
        .unwrap();
    let reader = Reader { process, stop };
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !ready.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(ready.exists(), "reader did not open a record");
    for run in 1..=50 {
        let recovered = recover(project.path()).unwrap();
        assert_eq!(
            recovered.records.len()
                + recovered
                    .notices
                    .iter()
                    .filter(|n| n.code == "job_record_busy")
                    .count(),
            20,
            "open {run}"
        );
        assert!(!jobs.join("quarantine").exists(), "open {run}");
    }
    drop(reader);
    for (path, bytes) in originals {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    let reader_opens: usize = std::fs::read_to_string(ready).unwrap().parse().unwrap();
    assert!(reader_opens > 1, "reader did not continue through recovery");
    println!("windows=50/50 quarantined=0 reader_opens={reader_opens}");
}

#[test]
fn busy_reads_share_one_retry_sleep_budget() {
    let mut budget = Duration::from_millis(3);
    let delays = [Duration::from_millis(1), Duration::from_millis(2)];
    let mut attempts = 0;
    for _ in 0..2 {
        let result: io::Result<()> = super::read_retry::retry_busy(&delays, &mut budget, || {
            attempts += 1;
            Err(io::Error::from_raw_os_error(32))
        });
        assert_eq!(result.unwrap_err().raw_os_error(), Some(32));
    }
    assert_eq!(attempts, 4);
    assert_eq!(budget, Duration::ZERO);
}
