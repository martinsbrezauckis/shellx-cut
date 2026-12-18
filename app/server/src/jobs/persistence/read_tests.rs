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

#[test]
fn legacy_failed_records_and_result_warnings_are_remapped_on_read() {
    let project = tempfile::tempdir().unwrap();
    let jobs = project.path().join("jobs");
    std::fs::create_dir_all(&jobs).unwrap();

    let mut r1 = record("job_001", JobState::Failed);
    r1.error = Some(cut_core::CutError::new(
        cut_core::error_codes::FFMPEG,
        "ffprobe failed on /secret/dir/clip.mp4",
        "moov atom not found (os error 2)",
    ));
    r1.persistence_error = Some(
        "io: could not persist job 'job_001' (cause: job record write failed: Sharing violation (os error 32))".into(),
    );

    let mut r2 = record("job_002", JobState::Failed);
    r2.error = Some(cut_core::CutError::new(
        cut_core::error_codes::IO,
        "Could not save the project file '/secret/dir/project.json'",
        "Permission denied (os error 13)",
    ));

    let mut r3 = record("job_003", JobState::Failed);
    r3.error = Some(cut_core::CutError::new(
        cut_core::error_codes::UNREADABLE_MEDIA,
        "clip.mp4 cannot be used",
        "/secret/dir/clip.mp4: invalid data found",
    ));

    let mut r4 = record("job_004", JobState::Done);
    r4.result = Some(serde_json::json!({
        "warnings": [
            "transcribe: perception sidecar failed (/secret/dir/audio.wav (os error 2))",
            "delivery 1: failed on C:\\Users\\secret\\out.mp4"
        ],
        "failures": [
            "delivery 1: failed on C:\\Users\\secret\\out.mp4"
        ],
        "jobs": [
            {
                "idx": 0,
                "ok": false,
                "error": {
                    "code": "io",
                    "message": "failed on C:\\Users\\secret\\out.mp4",
                    "cause": "Access is denied. (os error 5)",
                    "suggested_action": "Use the old instructions",
                    "at_ms": 120
                }
            }
        ],
        "verification_error": {
            "code": "sidecar",
            "message": "failed to run perception sidecar",
            "cause": "/secret/python: No such file or directory (os error 2)"
        },
        "verification_reason": "not measured, because failed on /secret/dir/out.mp4",
        "checks_skipped": "output-dependent checks not measured, because /secret/dir/out.mp4"
    }));

    for r in [&r1, &r2, &r3, &r4] {
        std::fs::write(
            jobs.join(format!("{}.json", r.job_id)),
            serde_json::to_vec(r).unwrap(),
        )
        .unwrap();
    }

    let recovered = recover(project.path()).unwrap();
    assert_eq!(recovered.records.len(), 4);
    let seen = serde_json::to_string(&recovered.records).unwrap();
    for needle in [
        "/secret/dir",
        "/secret/python",
        "C:\\\\Users\\\\secret",
        "os error",
        "Sharing violation",
        "Permission denied",
        "Access is denied",
        "Use the old instructions",
        "moov atom not found",
    ] {
        assert!(
            !seen.contains(needle),
            "legacy record read leaked `{needle}`: {seen}"
        );
    }
    let rec4 = recovered
        .records
        .iter()
        .find(|r| r.job_id == "job_004")
        .unwrap();
    let nested = &rec4.result.as_ref().unwrap()["jobs"][0]["error"];
    assert_eq!(nested["at_ms"], 120);
    assert_eq!(
        nested["suggested_action"],
        "Check file access and free disk space, then try again."
    );
    let rec3 = recovered
        .records
        .iter()
        .find(|r| r.job_id == "job_003")
        .unwrap();
    assert_eq!(
        rec3.error.as_ref().unwrap().message,
        "clip.mp4 cannot be used"
    );
    assert!(
        rec3.error.as_ref().unwrap().cause.starts_with("the file:"),
        "{:?}",
        rec3.error
    );
}

#[test]
fn malformed_nested_error_objects_in_legacy_records_are_replaced_with_fixed_text() {
    let project = tempfile::tempdir().unwrap();
    let jobs = project.path().join("jobs");
    std::fs::create_dir_all(&jobs).unwrap();

    let mut rec = record("job_011", JobState::Done);
    rec.result = Some(serde_json::json!({
        "jobs": [
            {
                "idx": 0,
                "ok": false,
                "error": {
                    "code": "io",
                    "suggested_action": "arbitrary malformed action",
                    "extra": "arbitrary malformed queue token /secret/queue"
                }
            }
        ],
        "verification_error": {
            "code": "sidecar",
            "message": "arbitrary malformed verification token /secret/verify",
            "cause": 42
        },
        "checks": [
            {
                "name": "lufs",
                "pass": false,
                "details": {
                    "status": "unmeasured",
                    "runtime_error": {
                        "code": "ffmpeg",
                        "message": ["arbitrary malformed runtime token /secret/check"]
                    }
                }
            }
        ]
    }));

    std::fs::write(jobs.join("job_011.json"), serde_json::to_vec(&rec).unwrap()).unwrap();

    let recovered = recover(project.path()).unwrap();
    assert_eq!(recovered.records.len(), 1);
    let seen = serde_json::to_string(&recovered.records[0]).unwrap();
    for needle in [
        "arbitrary malformed",
        "/secret/queue",
        "/secret/verify",
        "/secret/check",
    ] {
        assert!(
            !seen.contains(needle),
            "malformed nested error object leaked `{needle}`: {seen}"
        );
    }
    let result = recovered.records[0].result.as_ref().unwrap();
    assert_eq!(result["verification_error"]["code"], "sidecar");
    assert!(result["verification_error"]["message"]
        .as_str()
        .is_some_and(|m| !m.is_empty()));
    assert_eq!(result["jobs"][0]["error"]["code"], "io");
    assert_eq!(
        result["jobs"][0]["error"]["suggested_action"],
        "Check file access and free disk space, then try again."
    );
    assert_eq!(
        result["verification_error"]["suggested_action"],
        "Check the analysis tools in Settings, then run the analysis again."
    );
    assert_eq!(
        result["checks"][0]["details"]["runtime_error"]["suggested_action"],
        "Check that the source media plays, then try again."
    );
    assert_eq!(
        result["checks"][0]["details"]["runtime_error"]["code"],
        "ffmpeg"
    );
}

#[cfg(windows)]
#[test]
fn windows_live_busy_job_record_write_explains_in_plain_words() {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, OPEN_EXISTING,
    };

    let dir = tempfile::tempdir().unwrap();
    let mgr = crate::jobs::JobManager::new(crate::events::EventBus::new());
    mgr.attach_project(dir.path()).unwrap();
    let job = mgr.create("render");
    let path = dir.path().join("jobs").join(format!("{}.json", job.job_id));
    let wide_path = path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // Hold open without FILE_SHARE_DELETE so live update replacement fails
    // on Windows with ERROR_ACCESS_DENIED (os error 5).
    let handle = unsafe {
        CreateFileW(
            wide_path.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(handle, INVALID_HANDLE_VALUE);
    mgr.progress(&job.job_id, 0.5, Some("encoding".into()));
    unsafe { CloseHandle(handle) };

    let message = mgr
        .get(&job.job_id)
        .unwrap()
        .persistence_error
        .expect("blocked live write must record persistence_error");
    assert!(
        message.contains("Cut could not write the job record because access was denied"),
        "expected plain access-denied explanation for Windows error 5, got: {message}"
    );
    assert!(
        message.contains("Check the folder can be written, or pick another project folder"),
        "expected folder next step for Windows error 5, got: {message}"
    );
    assert!(
        !message.to_ascii_lowercase().contains("another program"),
        "Windows error 5 must not claim another program holds the file: {message}"
    );
    assert!(
        !message.contains("os error") && !message.contains("(PermissionDenied)"),
        "persistence_error leaked technical jargon: {message}"
    );
}
