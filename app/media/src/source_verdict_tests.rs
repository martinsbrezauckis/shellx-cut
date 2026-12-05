use super::*;

#[test]
fn round_trips_and_updates_verdict_in_one_compact_index_file() {
    let temp = tempfile::tempdir().unwrap();
    let work_root = temp.path().join("work");
    let project_dir = temp.path().join("proj.cutproj");
    std::fs::create_dir_all(&project_dir).unwrap();
    let media = temp.path().join("clip.mp4");
    std::fs::write(&media, b"video bytes").unwrap();
    let canonical = std::fs::canonicalize(&media).unwrap();
    let stat = capture_regular_file_stat(&canonical).unwrap();

    let mut index = LocalVerdictIndex::default();
    index.record(
        &canonical,
        "sha256:abc",
        LocalSourceVerdict {
            stat,
            verdict: LocalVerdictKind::Unchanged,
        },
    );
    assert!(save_project_index_in(&work_root, &project_dir, &index));

    // Only one index file (+ verdict.key) exists, regardless of entry count.
    let files: Vec<_> = std::fs::read_dir(work_root.join(SUBDIR))
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        files.len(),
        2,
        "expected key + single index file: {files:?}"
    );

    let reloaded = load_project_index_in(&work_root, &project_dir);
    assert_eq!(
        reloaded.get(&canonical, "sha256:abc"),
        Some(LocalSourceVerdict {
            stat,
            verdict: LocalVerdictKind::Unchanged,
        })
    );
    assert_eq!(reloaded.get(&canonical, "sha256:other"), None);
}

#[test]
fn damaged_and_foreign_installation_indexes_are_ignored() {
    let temp = tempfile::tempdir().unwrap();
    let install_a = temp.path().join("install-a");
    let install_b = temp.path().join("install-b");
    let project_dir = temp.path().join("proj.cutproj");
    std::fs::create_dir_all(&project_dir).unwrap();
    let media = temp.path().join("clip.mp4");
    std::fs::write(&media, b"video bytes").unwrap();
    let canonical = std::fs::canonicalize(&media).unwrap();
    let stat = capture_regular_file_stat(&canonical).unwrap();

    let mut index = LocalVerdictIndex::default();
    index.record(
        &canonical,
        "sha256:abc",
        LocalSourceVerdict {
            stat,
            verdict: LocalVerdictKind::Unchanged,
        },
    );
    assert!(save_project_index_in(&install_a, &project_dir, &index));
    assert!(save_project_index_in(
        &install_b,
        &project_dir,
        &LocalVerdictIndex::default()
    ));

    let project_key = project_index_key(&project_dir).unwrap();
    let idx_a = install_a.join(SUBDIR).join(format!("{project_key}.idx"));
    let idx_b = install_b.join(SUBDIR).join(format!("{project_key}.idx"));

    // Copy installation A's valid index into installation B: foreign MAC must fail closed.
    std::fs::copy(&idx_a, &idx_b).unwrap();
    assert!(load_project_index_in(&install_b, &project_dir).is_empty());

    // Damaged / truncated / garbage index in installation A is also treated as empty.
    std::fs::write(&idx_a, b"not a valid index").unwrap();
    assert!(load_project_index_in(&install_a, &project_dir).is_empty());

    // Wrong magic/JSON even with header prefix is treated as empty.
    std::fs::write(&idx_a, b"shellx-cut-source-verdicts-v2\n0000\n{}").unwrap();
    assert!(load_project_index_in(&install_a, &project_dir).is_empty());

    // Older v1 index (even with valid v1 MAC under installation A's key) counts as empty.
    let old_key = read_existing_key(&install_a.join(SUBDIR).join(KEY_FILE)).unwrap();
    let v1_payload = serde_json::to_vec(&serde_json::json!({"entries": []})).unwrap();
    let mut inner_pad = [0x36u8; 64];
    let mut outer_pad = [0x5cu8; 64];
    for (i, b) in old_key.iter().enumerate() {
        inner_pad[i] ^= b;
        outer_pad[i] ^= b;
    }
    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(b"shellx-cut-source-verdicts-v1\0");
    inner.update(project_key.as_bytes());
    inner.update(b"\0");
    inner.update(&v1_payload);
    let digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(digest);
    let tag_hex = hex_lower(&outer.finalize());
    let mut v1_bytes = b"shellx-cut-source-verdicts-v1\n".to_vec();
    v1_bytes.extend_from_slice(tag_hex.as_bytes());
    v1_bytes.push(b'\n');
    v1_bytes.extend_from_slice(&v1_payload);
    std::fs::write(&idx_a, &v1_bytes).unwrap();
    assert!(load_project_index_in(&install_a, &project_dir).is_empty());
}

#[test]
fn index_never_writes_into_project_folder_and_is_bounded() {
    let temp = tempfile::tempdir().unwrap();
    let work_root = temp.path().join("work");
    let project_dir = temp.path().join("proj.cutproj");
    std::fs::create_dir_all(&project_dir).unwrap();

    let mut index = LocalVerdictIndex::default();
    for i in 0..500u64 {
        let fake_path = temp.path().join(format!("clip-{i:03}.mp4"));
        index.record(
            &fake_path,
            &format!("sha256:{i:064x}"),
            LocalSourceVerdict {
                stat: FileStat {
                    len: 1024 + i,
                    mtime_nanos: 1_700_000_000_000_000_000 + i128::from(i),
                    ino: None,
                    ctime_nanos: None,
                },
                verdict: LocalVerdictKind::Unchanged,
            },
        );
    }
    assert_eq!(index.len(), 500);
    assert!(save_project_index_in(&work_root, &project_dir, &index));
    assert_eq!(
        std::fs::read_dir(&project_dir).unwrap().count(),
        0,
        "nothing may be written inside the project folder"
    );

    let reloaded = load_project_index_in(&work_root, &project_dir);
    assert_eq!(reloaded.len(), 500);

    // Bounded entries: inserting past MAX_ENTRIES evicts oldest entries.
    let mut huge = LocalVerdictIndex::default();
    for i in 0..(MAX_ENTRIES as u64 + 10) {
        let fake_path = temp.path().join(format!("many-{i}.mp4"));
        huge.record(
            &fake_path,
            "sha256:fixed",
            LocalSourceVerdict {
                stat: FileStat {
                    len: i,
                    mtime_nanos: 1,
                    ino: None,
                    ctime_nanos: None,
                },
                verdict: LocalVerdictKind::Unchanged,
            },
        );
    }
    assert_eq!(huge.len(), MAX_ENTRIES);
    assert_eq!(
        huge.get(&temp.path().join("many-0.mp4"), "sha256:fixed"),
        None
    );
    assert!(huge
        .get(
            &temp.path().join(format!("many-{}.mp4", MAX_ENTRIES + 9)),
            "sha256:fixed"
        )
        .is_some());
}

#[cfg(unix)]
#[test]
fn local_record_dir_key_and_index_are_owner_only_and_reject_links() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let work_root = temp.path().join("work");
    let project_dir = temp.path().join("proj.cutproj");
    std::fs::create_dir_all(&project_dir).unwrap();

    let mut index = LocalVerdictIndex::default();
    index.record(
        &temp.path().join("a.mp4"),
        "sha256:11",
        LocalSourceVerdict {
            stat: FileStat {
                len: 10,
                mtime_nanos: 20,
                ino: None,
                ctime_nanos: None,
            },
            verdict: LocalVerdictKind::Changed,
        },
    );
    assert!(save_project_index_in(&work_root, &project_dir, &index));

    let dir = work_root.join(SUBDIR);
    let dir_mode = std::fs::symlink_metadata(&dir)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700);

    let key_mode = std::fs::symlink_metadata(dir.join(KEY_FILE))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(key_mode, 0o600);

    let project_key = project_index_key(&project_dir).unwrap();
    let idx_path = dir.join(format!("{project_key}.idx"));
    let idx_mode = std::fs::symlink_metadata(&idx_path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(idx_mode, 0o600);

    // A symlink replacing the index file is never read.
    let decoy = temp.path().join("decoy.idx");
    std::fs::copy(&idx_path, &decoy).unwrap();
    std::fs::remove_file(&idx_path).unwrap();
    std::os::unix::fs::symlink(&decoy, &idx_path).unwrap();
    assert!(load_project_index_in(&work_root, &project_dir).is_empty());
}

#[test]
fn fresh_and_future_mtimes_are_not_rememberable() {
    let now = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_750_000_000);
    let make_stat = |secs: u64| FileStat {
        len: 100,
        mtime_nanos: i128::from(secs) * 1_000_000_000,
        ino: None,
        ctime_nanos: None,
    };

    assert!(!is_stat_rememberable_at(make_stat(1_750_000_000), now));
    assert!(!is_stat_rememberable_at(make_stat(1_749_999_998), now));
    assert!(!is_stat_rememberable_at(make_stat(1_750_000_060), now));
    assert!(is_stat_rememberable_at(make_stat(1_749_999_997), now));
    assert!(is_stat_rememberable_at(make_stat(1_749_999_940), now));
}

#[test]
fn unix_ctime_and_windows_mtime_clock_skew_and_2035_rules() {
    let now_secs: u64 = 1_750_000_000;
    let now = std::time::UNIX_EPOCH + std::time::Duration::from_secs(now_secs);
    let y2035_secs: u64 = 2_051_222_400; // 2035-01-01T00:00:00Z
    let ns = |secs: u64| i128::from(secs) * 1_000_000_000;

    // 1) Unix rule (ctime_nanos = Some): uses ctime, whatever mtime says.
    let make_unix = |mtime_secs: u64, ctime_secs: u64| FileStat {
        len: 100,
        mtime_nanos: ns(mtime_secs),
        ino: Some(42),
        ctime_nanos: Some(ns(ctime_secs)),
    };
    // Camera file dated 2035 copied/written >= 3s ago: remembered on Unix.
    assert!(is_stat_rememberable_at(
        make_unix(y2035_secs, now_secs - 60),
        now
    ));
    assert!(is_stat_rememberable_at(
        make_unix(y2035_secs, now_secs - 3),
        now
    ));
    // Old mtime but changed just now (fresh ctime): NOT remembered.
    assert!(!is_stat_rememberable_at(
        make_unix(now_secs - 60, now_secs - 2),
        now
    ));
    assert!(!is_stat_rememberable_at(
        make_unix(now_secs - 60, now_secs),
        now
    ));
    // Small future ctime (< 10 minutes / up to 10 minutes ahead): NOT remembered.
    assert!(!is_stat_rememberable_at(
        make_unix(now_secs, now_secs + 1),
        now
    ));
    assert!(!is_stat_rememberable_at(
        make_unix(now_secs, now_secs + 60),
        now
    ));
    assert!(!is_stat_rememberable_at(
        make_unix(now_secs, now_secs + 599),
        now
    ));
    assert!(!is_stat_rememberable_at(
        make_unix(now_secs, now_secs + 600),
        now
    ));
    // Large future ctime (> 10 minutes ahead, e.g. clock jumped back or NAS far ahead): remembered.
    assert!(is_stat_rememberable_at(
        make_unix(now_secs, now_secs + 601),
        now
    ));
    assert!(is_stat_rememberable_at(
        make_unix(y2035_secs, y2035_secs),
        now
    ));
    // Large past ctime: remembered.
    assert!(is_stat_rememberable_at(
        make_unix(y2035_secs, now_secs - 86_400),
        now
    ));

    // 2) Windows rule (ctime_nanos = None and is_windows_stat_rememberable_at): uses mtime, callable on every system.
    let make_win = |mtime_secs: u64| FileStat {
        len: 100,
        mtime_nanos: ns(mtime_secs),
        ino: None,
        ctime_nanos: None,
    };
    let check_win = |mtime_secs: u64| {
        let win_stat = make_win(mtime_secs);
        let unix_stat = make_unix(mtime_secs, now_secs);
        let via_general = is_stat_rememberable_at(win_stat, now);
        let via_direct = is_windows_stat_rememberable_at(unix_stat, now);
        assert_eq!(via_general, via_direct);
        via_direct
    };
    // Changed just now (< 3s before now): NOT remembered.
    assert!(!check_win(now_secs));
    assert!(!check_win(now_secs - 2));
    // At least 3s before now: remembered.
    assert!(check_win(now_secs - 3));
    assert!(check_win(now_secs - 86_400));
    // Up to 10 minutes after now: NOT remembered.
    assert!(!check_win(now_secs + 1));
    assert!(!check_win(now_secs + 60));
    assert!(!check_win(now_secs + 599));
    assert!(!check_win(now_secs + 600));
    // Further in the future (> 10 minutes ahead, e.g. 2035 camera): remembered.
    assert!(check_win(now_secs + 601));
    assert!(check_win(y2035_secs));
}

#[test]
fn failed_os_random_saves_no_index_and_wrong_length_key_rotates_cleanly() {
    let temp = tempfile::tempdir().unwrap();
    let project_dir = temp.path().join("proj.cutproj");
    std::fs::create_dir_all(&project_dir).unwrap();
    let media = temp.path().join("clip.mp4");
    std::fs::write(&media, b"video bytes").unwrap();
    let canonical = std::fs::canonicalize(&media).unwrap();
    let stat = capture_regular_file_stat(&canonical).unwrap();

    let mut index = LocalVerdictIndex::default();
    index.record(
        &canonical,
        "sha256:abc",
        LocalSourceVerdict {
            stat,
            verdict: LocalVerdictKind::Unchanged,
        },
    );

    // 1) If OS random bytes cannot be had, save_project_index_in returns false and writes no key or index.
    let work_rng_fail = temp.path().join("work-rng-fail");
    FORCE_KEY_RNG_ERROR.with(|flag| flag.set(true));
    let saved_rng_fail = save_project_index_in(&work_rng_fail, &project_dir, &index);
    FORCE_KEY_RNG_ERROR.with(|flag| flag.set(false));
    assert!(!saved_rng_fail);
    assert!(!work_rng_fail.join(SUBDIR).join(KEY_FILE).exists());
    let project_key = project_index_key(&project_dir).unwrap();
    assert!(!work_rng_fail
        .join(SUBDIR)
        .join(format!("{project_key}.idx"))
        .exists());

    // 2) Short wrong-length key: load returns empty, save moves damaged key aside, creates a new 32-byte key, and succeeds.
    let work_short = temp.path().join("work-short");
    assert!(save_project_index_in(&work_short, &project_dir, &index));
    let key_path = work_short.join(SUBDIR).join(KEY_FILE);
    std::fs::write(&key_path, b"short").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(load_project_index_in(&work_short, &project_dir).is_empty());
    assert!(save_project_index_in(&work_short, &project_dir, &index));
    assert_eq!(
        std::fs::read(work_short.join(SUBDIR).join("verdict.key.damaged-0")).unwrap(),
        b"short"
    );
    assert_eq!(std::fs::read(&key_path).unwrap().len(), KEY_BYTES);
    assert_eq!(load_project_index_in(&work_short, &project_dir).len(), 1);

    // 3) Oversized wrong-length key: also rotated aside and starts fresh cleanly.
    std::fs::write(&key_path, vec![0x55u8; 64]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(load_project_index_in(&work_short, &project_dir).is_empty());
    assert!(save_project_index_in(&work_short, &project_dir, &index));
    assert_eq!(
        std::fs::read(work_short.join(SUBDIR).join("verdict.key.damaged-1"))
            .unwrap()
            .len(),
        64
    );
    assert_eq!(std::fs::read(&key_path).unwrap().len(), KEY_BYTES);
    assert_eq!(load_project_index_in(&work_short, &project_dir).len(), 1);
}

#[cfg(unix)]
#[test]
fn key_file_refuses_symlink_wrong_owner_and_broad_permissions() {
    use std::os::unix::fs::PermissionsExt;

    // Wrong-owner / broad-permission guard logic.
    assert!(is_owner_and_mode_ok(1000, 0o600, 1000));
    assert!(!is_owner_and_mode_ok(1000, 0o600, 1001));
    assert!(!is_owner_and_mode_ok(1000, 0o640, 1000));
    assert!(!is_owner_and_mode_ok(1000, 0o604, 1000));

    let temp = tempfile::tempdir().unwrap();
    let project_dir = temp.path().join("proj.cutproj");
    std::fs::create_dir_all(&project_dir).unwrap();
    let index = LocalVerdictIndex::default();

    // 1) Broad permissions on verdict.key: refused on both load and save, never moved aside.
    let work_broad = temp.path().join("work-broad");
    assert!(save_project_index_in(&work_broad, &project_dir, &index));
    let broad_key = work_broad.join(SUBDIR).join(KEY_FILE);
    std::fs::set_permissions(&broad_key, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(load_project_index_in(&work_broad, &project_dir).is_empty());
    assert!(!save_project_index_in(&work_broad, &project_dir, &index));
    assert!(!work_broad
        .join(SUBDIR)
        .join("verdict.key.damaged-0")
        .exists());

    // 2) Symlink at verdict.key: refused on both load and save, never moved aside.
    let work_link = temp.path().join("work-link");
    let dir_link = ensure_private_dir(&work_link).unwrap();
    let decoy = temp.path().join("decoy.key");
    std::fs::write(&decoy, [0x42u8; KEY_BYTES]).unwrap();
    std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&decoy, dir_link.join(KEY_FILE)).unwrap();
    assert!(load_project_index_in(&work_link, &project_dir).is_empty());
    assert!(!save_project_index_in(&work_link, &project_dir, &index));
    assert!(!dir_link.join("verdict.key.damaged-0").exists());
}
