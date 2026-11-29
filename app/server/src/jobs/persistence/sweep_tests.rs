use super::*;
use std::fs::{self, File, FileTimes};
use std::time::{Duration, SystemTime};

fn capture_sweep_log(run: impl FnOnce()) -> String {
    use std::io::Write;
    use std::sync::{Arc, Mutex, OnceLock};
    // Tracing's maximum level and callsite interest are shared across the
    // process. Keep two inert registrations alive so a neighbouring test
    // dropping its subscriber cannot temporarily disable this INFO callsite.
    // The writer that captures this test's events remains thread scoped below.
    static INTEREST_ANCHORS: OnceLock<[tracing::Dispatch; 2]> = OnceLock::new();
    INTEREST_ANCHORS.get_or_init(|| {
        [
            tracing::Dispatch::new(tracing_subscriber::registry()),
            tracing::Dispatch::new(tracing_subscriber::registry()),
        ]
    });
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let output = Arc::new(Mutex::new(Vec::new()));
    let writer = output.clone();
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .with_writer(move || Capture(writer.clone()))
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        // A neighbour may have registered this callsite while no subscriber
        // wanted INFO. Refresh its shared interest after our thread has entered
        // this scoped subscriber, before the sweep emits its one log line.
        tracing::callsite::rebuild_interest_cache();
        run();
    });
    let log = String::from_utf8(output.lock().unwrap().clone()).unwrap();
    log
}

fn private_test_home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    home
}

fn old(path: &Path) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(180)))
        .unwrap();
}

fn leave_old_temporary_from_save(dir: &Path) -> std::path::PathBuf {
    let mut temporary_path = None;
    let bytes = serde_json::to_vec(&super::tests::record_for_sweep()).unwrap();
    write_atomically_with(&dir.join("job_001.json"), &bytes, |temporary| {
        temporary_path = Some(temporary.to_path_buf());
        Ok(())
    })
    .unwrap();
    let temporary_path = temporary_path.unwrap();
    fs::write(&temporary_path, b"left by interrupted save").unwrap();
    old(&temporary_path);
    temporary_path
}

#[test]
fn recovery_removes_only_old_owned_temporaries() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path().join("jobs");
    fs::create_dir(&dir).unwrap();
    let record = super::tests::record_for_sweep();
    persist(&dir.join("job_001.json"), &record).unwrap();
    let original = fs::read(dir.join("job_001.json")).unwrap();
    let stale = dir.join(".cut-job-anything.tmp");
    let fresh = dir.join(".cut-job-fresh.tmp");
    let generic = dir.join(".tmp123456");
    let folder = dir.join(".cut-job-folder.tmp");
    for path in [&stale, &fresh, &generic] {
        fs::write(path, b"temporary").unwrap();
    }
    old(&stale);
    old(&generic);
    fs::create_dir(&folder).unwrap();
    let quarantine = dir.join("quarantine");
    fs::create_dir(&quarantine).unwrap();
    let nested = quarantine.join(".cut-job-nested.tmp");
    fs::write(&nested, b"keep").unwrap();
    old(&nested);
    let recovered = recover(project.path()).unwrap();
    assert_eq!(recovered.records.len(), 1);
    assert_eq!(recovered.records[0].job_id, record.job_id);
    assert_eq!(fs::read(dir.join("job_001.json")).unwrap(), original);
    assert!(stale.exists(), "received project file must stay untouched");
    for path in [&fresh, &generic, &folder, &nested] {
        assert!(path.exists());
    }
}

#[cfg(unix)]
#[test]
fn recovery_leaves_owned_symlink_and_target() {
    use std::os::unix::fs::symlink;
    let home = private_test_home();
    owned_temp::with_test_home(home.path(), || {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path().join("jobs");
        fs::create_dir(&dir).unwrap();
        let target = project.path().join("target");
        fs::write(&target, b"keep").unwrap();
        old(&target);
        let key = match owned_temp::current_key() {
            owned_temp::KeyState::Ready(key) => key,
            owned_temp::KeyState::Unavailable(reason) => panic!("key unavailable: {reason}"),
        };
        let temporary = owned_temp::temporary_with_key(&dir, &key).unwrap();
        let link = temporary.path().to_path_buf();
        drop(temporary);
        symlink(&target, &link).unwrap();
        // Age the link itself, so the age check cannot hide a link-following bug.
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let link_name = CString::new(link.as_os_str().as_bytes()).unwrap();
        let timestamp = libc::timespec {
            tv_sec: 1,
            tv_nsec: 0,
        };
        let times = [timestamp, timestamp];
        assert_eq!(
            unsafe {
                libc::utimensat(
                    libc::AT_FDCWD,
                    link_name.as_ptr(),
                    times.as_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            },
            0
        );
        recover(project.path()).unwrap();
        assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(target).unwrap(), b"keep");
    });
}

#[cfg(unix)]
#[test]
fn recovery_keeps_owned_name_with_two_links_or_a_directory() {
    let home = private_test_home();
    owned_temp::with_test_home(home.path(), || {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path().join("jobs");
        fs::create_dir(&dir).unwrap();
        let key = match owned_temp::current_key() {
            owned_temp::KeyState::Ready(key) => key,
            owned_temp::KeyState::Unavailable(reason) => panic!("key unavailable: {reason}"),
        };
        let linked_temp = owned_temp::temporary_with_key(&dir, &key).unwrap();
        let linked = linked_temp.path().to_path_buf();
        linked_temp.keep().unwrap();
        let other = project.path().join("other");
        fs::hard_link(&linked, &other).unwrap();
        old(&linked);
        let folder_temp = owned_temp::temporary_with_key(&dir, &key).unwrap();
        let folder = folder_temp.path().to_path_buf();
        drop(folder_temp);
        fs::create_dir(&folder).unwrap();
        recover(project.path()).unwrap();
        assert!(linked.exists());
        assert!(other.exists());
        assert!(folder.is_dir());
    });
}

#[test]
fn removal_error_is_nonfatal() {
    let home = private_test_home();
    owned_temp::with_test_home(home.path(), || {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path().join("jobs");
        fs::create_dir(&dir).unwrap();
        let key = match owned_temp::current_key() {
            owned_temp::KeyState::Ready(key) => key,
            owned_temp::KeyState::Unavailable(reason) => panic!("key unavailable: {reason}"),
        };
        let temporary = owned_temp::temporary_with_key(&dir, &key).unwrap();
        let path = temporary.path().to_path_buf();
        temporary.keep().unwrap();
        fs::write(&path, b"keep").unwrap();
        old(&path);
        let mut calls = 0;
        let recovered = recover_with_sweep(project.path(), LoadBudget::default(), |_| {
            calls += 1;
            Err(io::Error::other("injected"))
        });
        assert!(recovered.is_ok());
        assert_eq!(calls, 1);
        assert!(path.exists());
    });
}

#[test]
fn only_old_temporaries_signed_by_this_installation_are_removed() {
    let home = private_test_home();
    owned_temp::with_test_home(home.path(), || {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path().join("jobs");
        fs::create_dir(&dir).unwrap();
        let owned = leave_old_temporary_from_save(&dir);

        let key = match owned_temp::current_key() {
            owned_temp::KeyState::Ready(key) => key,
            owned_temp::KeyState::Unavailable(reason) => panic!("key unavailable: {reason}"),
        };
        let young_temp = owned_temp::temporary_with_key(&dir, &key).unwrap();
        let young = young_temp.path().to_path_buf();
        young_temp.keep().unwrap();
        let foreign_key = [0x5au8; 32];
        let foreign_temp = owned_temp::temporary_with_key(&dir, &foreign_key).unwrap();
        let foreign = foreign_temp.path().to_path_buf();
        foreign_temp.keep().unwrap();
        old(&foreign);

        let valid = owned.file_name().unwrap().to_str().unwrap();
        let (front, tail) = valid.rsplit_once('-').unwrap();
        let wrong_tag = dir.join(format!("{front}-{}.tmp", "0".repeat(32)));
        let truncated = dir.join(format!("{front}-{}.tmp", &tail[..31]));
        let upper = dir.join(format!(".cut-job-{}-{tail}", "AB".repeat(16)));
        let extra = dir.join(format!("{}x.tmp", valid.trim_end_matches(".tmp")));
        let maximum = dir.join(format!(".cut-job-{}.tmp", "a".repeat(242)));
        let planted = [wrong_tag, truncated, upper, extra, maximum];
        for path in &planted {
            assert!(path.file_name().unwrap().len() <= 255);
            fs::write(path, b"keep").unwrap();
            old(path);
        }
        recover(project.path()).unwrap();
        assert!(!owned.exists(), "old owned temporary must be removed");
        for path in [&young, &foreign].into_iter().chain(planted.iter()) {
            assert!(
                path.exists(),
                "unverified or young file was removed: {}",
                path.display()
            );
        }
    });
}

#[test]
fn a_signed_name_copied_to_another_project_is_not_owned_there() {
    let home = private_test_home();
    owned_temp::with_test_home(home.path(), || {
        let own = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let own_jobs = own.path().join("jobs");
        let other_jobs = other.path().join("jobs");
        fs::create_dir(&own_jobs).unwrap();
        fs::create_dir(&other_jobs).unwrap();
        let owned = leave_old_temporary_from_save(&own_jobs);
        let copied = other_jobs.join(owned.file_name().unwrap());
        fs::copy(&owned, &copied).unwrap();
        old(&copied);

        recover(other.path()).unwrap();
        assert!(copied.exists(), "another project's copy must stay");
        recover(own.path()).unwrap();
        assert!(
            !owned.exists(),
            "the original old temporary must be removed"
        );
    });
}

#[test]
fn failed_removal_log_does_not_disclose_a_signed_name_or_system_text() {
    let home = private_test_home();
    owned_temp::with_test_home(home.path(), || {
        let project = tempfile::tempdir().unwrap();
        let jobs = project.path().join("jobs");
        fs::create_dir(&jobs).unwrap();
        let owned = leave_old_temporary_from_save(&jobs);
        let name = owned.file_name().unwrap().to_str().unwrap();
        let tag = name.trim_end_matches(".tmp").rsplit_once('-').unwrap().1;
        let log = capture_sweep_log(|| {
            recover_with_sweep(project.path(), LoadBudget::default(), |_| {
                Err(io::Error::other("private system text"))
            })
            .unwrap();
        });
        assert!(
            log.contains("could not remove old job temporaries"),
            "{log}"
        );
        assert!(!log.contains(name), "verified name was logged");
        assert!(!log.contains(tag), "tag was logged");
        assert!(
            !log.contains("private system text"),
            "system text was logged"
        );
        assert!(owned.exists());
    });
}

#[cfg(unix)]
#[test]
fn missing_key_in_read_only_state_home_keeps_saving_and_disables_sweep() {
    use std::os::unix::fs::PermissionsExt;
    let home = private_test_home();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o500)).unwrap();
    owned_temp::with_test_home(home.path(), || {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path().join("jobs");
        fs::create_dir(&dir).unwrap();
        let legacy = dir.join(".cut-job-anything.tmp");
        fs::write(&legacy, b"keep").unwrap();
        old(&legacy);
        let fallback = leave_old_temporary_from_save(&dir);
        assert_eq!(recover(project.path()).unwrap().records.len(), 1);
        assert!(fallback.exists());
        assert!(legacy.exists());
        assert!(!home.path().join("job-temporary-key").exists());
    });
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(unix)]
#[test]
fn existing_group_writable_state_home_is_made_private_and_cleanup_works() {
    use std::os::unix::fs::PermissionsExt;
    let home = private_test_home();
    fs::set_permissions(home.path(), fs::Permissions::from_mode(0o775)).unwrap();
    owned_temp::with_test_home(home.path(), || {
        let project = tempfile::tempdir().unwrap();
        let jobs = project.path().join("jobs");
        fs::create_dir(&jobs).unwrap();
        let temporary = leave_old_temporary_from_save(&jobs);
        assert!(home.path().join("job-temporary-key").is_file());
        recover(project.path()).unwrap();
        assert!(!temporary.exists());
        assert_eq!(
            fs::metadata(home.path()).unwrap().permissions().mode() & 0o777,
            0o700
        );
    });
}

#[cfg(unix)]
#[test]
fn invalid_key_entries_are_never_replaced_or_used() {
    use std::os::unix::fs::symlink;
    for case in ["symlink", "hardlink", "empty", "long", "format"] {
        let home = private_test_home();
        let key_path = home.path().join("job-temporary-key");
        let other = home.path().join("other");
        match case {
            "symlink" => {
                fs::write(&other, [7u8; 32]).unwrap();
                symlink(&other, &key_path).unwrap();
            }
            "hardlink" => {
                fs::write(&key_path, [7u8; 32]).unwrap();
                fs::hard_link(&key_path, &other).unwrap();
            }
            "empty" => {
                fs::write(&key_path, b"").unwrap();
            }
            "long" => {
                fs::write(&key_path, [7u8; 512]).unwrap();
            }
            "format" => {
                fs::write(&key_path, [7u8; 59]).unwrap();
            }
            _ => unreachable!(),
        }
        let before = fs::symlink_metadata(&key_path).unwrap();
        let bytes_before = fs::read(&key_path).unwrap();
        owned_temp::with_test_home(home.path(), || {
            let project = tempfile::tempdir().unwrap();
            let dir = project.path().join("jobs");
            fs::create_dir(&dir).unwrap();
            let old_file = dir.join(".cut-job-anything.tmp");
            fs::write(&old_file, b"keep").unwrap();
            old(&old_file);
            let fallback = leave_old_temporary_from_save(&dir);
            assert_eq!(recover(project.path()).unwrap().records.len(), 1);
            assert!(fallback.exists(), "{case}");
            assert!(old_file.exists(), "{case}");
        });
        let after = fs::symlink_metadata(&key_path).unwrap();
        assert_eq!(before.len(), after.len(), "{case}");
        assert_eq!(
            before.file_type().is_symlink(),
            after.file_type().is_symlink(),
            "{case}"
        );
        assert_eq!(fs::read(&key_path).unwrap(), bytes_before, "{case}");
    }
}

#[test]
fn sweep_log_counts_unverified_files_without_disclosing_the_key() {
    let home = private_test_home();
    owned_temp::with_test_home(home.path(), || {
        let key = match owned_temp::current_key() {
            owned_temp::KeyState::Ready(key) => key,
            owned_temp::KeyState::Unavailable(reason) => panic!("key unavailable: {reason}"),
        };
        let project = tempfile::tempdir().unwrap();
        let dir = project.path().join("jobs");
        fs::create_dir(&dir).unwrap();
        let planted = dir.join(".cut-job-anything.tmp");
        fs::write(&planted, b"keep").unwrap();
        old(&planted);
        let log = capture_sweep_log(|| {
            sweep::sweep_with_budget(
                &dir,
                |path| fs::remove_file(path),
                &mut std::time::Duration::from_millis(1550),
            );
        });
        assert!(log.contains("unverified_kept=1"), "{log}");
        assert!(
            !log.contains(&hex::encode(key)),
            "installation key appeared in log"
        );
        assert!(planted.exists());
    });

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let closed_home = tempfile::tempdir().unwrap();
        fs::set_permissions(closed_home.path(), fs::Permissions::from_mode(0o500)).unwrap();
        owned_temp::with_test_home(closed_home.path(), || {
            let project = tempfile::tempdir().unwrap();
            let dir = project.path().join("jobs");
            fs::create_dir(&dir).unwrap();
            let log = capture_sweep_log(|| {
                sweep::sweep_with_budget(
                    &dir,
                    |path| fs::remove_file(path),
                    &mut std::time::Duration::from_millis(1550),
                );
            });
            assert!(log.contains("job temporary cleanup is off"), "{log}");
            assert!(log.contains("state home is read-only"), "{log}");
            assert!(!log.contains(&closed_home.path().display().to_string()));
        });
        fs::set_permissions(closed_home.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[test]
fn scoped_sweep_capture_survives_an_earlier_unsubscribed_sweep() {
    let home = private_test_home();
    owned_temp::with_test_home(home.path(), || {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path().join("jobs");
        fs::create_dir(&dir).unwrap();
        sweep::sweep_with_budget(&dir, |_| Ok(()), &mut Duration::from_millis(1550));
    });
    sweep_log_counts_unverified_files_without_disclosing_the_key();
}

#[test]
fn fresh_writer_survives_recovery_before_promotion() {
    let project = tempfile::tempdir().unwrap();
    let dir = project.path().join("jobs");
    fs::create_dir(&dir).unwrap();
    let path = dir.join("job_001.json");
    write_atomically_with(&path, b"record", |temporary| {
        assert!(temporary.exists());
        assert!(recover(project.path()).is_ok());
        assert!(temporary.exists());
        Ok(())
    })
    .unwrap();
    assert_eq!(fs::read(path).unwrap(), b"record");
}
