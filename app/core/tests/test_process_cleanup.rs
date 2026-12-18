//! Check cleanup after a real isolated test process exits.
use std::process::Command;

cut_core::isolate_test_process!();

#[test]
fn private_home_is_removed_after_process_exit() {
    if std::env::var_os("CUT_CLEANUP_CHILD").is_some() {
        let state = std::path::PathBuf::from(std::env::var_os("SHELLX_CUT_HOME").unwrap());
        std::fs::write(state.join("cleanup-proof"), b"owned").unwrap();
        println!("cleanup child ran");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "private_home_is_removed_after_process_exit",
            "--nocapture",
        ])
        .env("CUT_CLEANUP_CHILD", "1")
        .env_remove(cut_core::test_isolation::MARKER)
        .env("TMPDIR", temp.path())
        .env("TEMP", temp.path())
        .env("TMP", temp.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("cleanup child ran"));
    let leftovers: Vec<_> = std::fs::read_dir(temp.path()).unwrap().collect();
    assert!(
        leftovers.is_empty(),
        "private test home remains: {leftovers:?}"
    );
}

#[test]
fn inherited_home_is_not_removed_by_the_child() {
    let state = std::path::PathBuf::from(std::env::var_os("SHELLX_CUT_HOME").unwrap());
    let proof = state.join("inherited-cleanup-proof");
    if std::env::var_os("CUT_INHERITED_CLEANUP_CHILD").is_some() {
        std::fs::write(proof, b"parent owns this").unwrap();
        println!("inherited child ran");
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "inherited_home_is_not_removed_by_the_child",
            "--nocapture",
        ])
        .env("CUT_INHERITED_CLEANUP_CHILD", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("inherited child ran"));
    assert_eq!(std::fs::read(&proof).unwrap(), b"parent owns this");
    std::fs::remove_file(proof).unwrap();
}

#[test]
fn replaced_home_is_not_removed_after_process_exit() {
    if std::env::var_os("CUT_REPLACED_HOME_CHILD").is_some() {
        let state = std::path::PathBuf::from(std::env::var_os("SHELLX_CUT_HOME").unwrap());
        let home = state.parent().unwrap().to_path_buf();
        let moved = home
            .parent()
            .unwrap()
            .join(format!("original-{}", std::process::id()));
        std::fs::rename(&home, &moved).unwrap();
        std::fs::create_dir(&home).unwrap();
        std::fs::write(home.join("survivor.txt"), b"do-not-delete").unwrap();
        println!("replaced child ran");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "replaced_home_is_not_removed_after_process_exit",
            "--nocapture",
        ])
        .env("CUT_REPLACED_HOME_CHILD", "1")
        .env_remove(cut_core::test_isolation::MARKER)
        .env("TMPDIR", temp.path())
        .env("TEMP", temp.path())
        .env("TMP", temp.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("replaced child ran"));
    let mut survivors = Vec::new();
    for entry in std::fs::read_dir(temp.path()).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("cut-test-process-") {
            survivors.push(entry.path());
        }
    }
    assert_eq!(
        survivors.len(),
        1,
        "replaced test home directory must be left untouched: {survivors:?}"
    );
    assert_eq!(
        std::fs::read(survivors[0].join("survivor.txt")).unwrap(),
        b"do-not-delete"
    );
}

#[cfg(unix)]
#[test]
fn symlink_replaced_home_is_not_removed_after_process_exit() {
    if std::env::var_os("CUT_SYMLINK_REPLACED_HOME_CHILD").is_some() {
        let state = std::path::PathBuf::from(std::env::var_os("SHELLX_CUT_HOME").unwrap());
        let home = state.parent().unwrap().to_path_buf();
        let temp_root = home.parent().unwrap().to_path_buf();
        let target = temp_root.join("outside-target");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("survivor.txt"), b"keep-target").unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(&target, &home).unwrap();
        println!("symlink replaced child ran");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "symlink_replaced_home_is_not_removed_after_process_exit",
            "--nocapture",
        ])
        .env("CUT_SYMLINK_REPLACED_HOME_CHILD", "1")
        .env_remove(cut_core::test_isolation::MARKER)
        .env("TMPDIR", temp.path())
        .env("TEMP", temp.path())
        .env("TMP", temp.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("symlink replaced child ran"));
    let links: Vec<_> = std::fs::read_dir(temp.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("cut-test-process-"))
        })
        .collect();
    assert_eq!(
        links.len(),
        1,
        "symlink at test home path must not be removed: {links:?}"
    );
    assert!(std::fs::symlink_metadata(&links[0])
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        std::fs::read(temp.path().join("outside-target/survivor.txt")).unwrap(),
        b"keep-target"
    );
}

#[cfg(unix)]
#[test]
fn symlink_inside_home_does_not_delete_outside_target() {
    if std::env::var_os("CUT_INNER_SYMLINK_CHILD").is_some() {
        let state = std::path::PathBuf::from(std::env::var_os("SHELLX_CUT_HOME").unwrap());
        let home = state.parent().unwrap();
        let outside = home.parent().unwrap().join("outside-keep");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), b"outside").unwrap();
        std::os::unix::fs::symlink(&outside, home.join("escape")).unwrap();
        println!("inner symlink child ran");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "symlink_inside_home_does_not_delete_outside_target",
            "--nocapture",
        ])
        .env("CUT_INNER_SYMLINK_CHILD", "1")
        .env_remove(cut_core::test_isolation::MARKER)
        .env("TMPDIR", temp.path())
        .env("TEMP", temp.path())
        .env("TMP", temp.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("inner symlink child ran"));
    let leftovers: Vec<_> = std::fs::read_dir(temp.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("cut-test-process-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "private test home remains: {leftovers:?}"
    );
    assert_eq!(
        std::fs::read(temp.path().join("outside-keep/keep.txt")).unwrap(),
        b"outside"
    );
}

#[test]
fn identity_follows_the_directory_across_a_rename() {
    use cut_core::test_isolation::directory_identity;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let moved = temp.path().join("moved");
    std::fs::create_dir(&home).unwrap();
    let pinned = directory_identity(&home).expect("a plain directory has an identity");
    std::fs::rename(&home, &moved).unwrap();
    assert_eq!(directory_identity(&moved), Some(pinned));
    assert_eq!(directory_identity(&home), None);

    std::fs::write(&home, b"file").unwrap();
    assert_eq!(directory_identity(&home), None);
}

#[cfg(windows)]
#[test]
fn a_deleted_and_recreated_directory_has_a_new_identity() {
    // NTFS file system tunnelling gives a folder that is deleted and created
    // again under the same name within a few seconds the OLD creation time, so
    // the creation time alone cannot tell "the folder I made" from a copy.
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("home");
    let mut seen = std::collections::HashSet::new();
    for round in 0..20 {
        std::fs::create_dir(&dir).unwrap();
        let identity = cut_core::test_isolation::directory_identity(&dir)
            .expect("a plain directory has an identity");
        assert!(
            seen.insert(identity),
            "round {round}: a recreated directory repeated an earlier identity {identity:?}"
        );
        std::fs::remove_dir(&dir).unwrap();
    }
}

#[cfg(windows)]
#[test]
fn a_junction_has_no_identity() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("target");
    let junction = temp.path().join("junction");
    std::fs::create_dir(&target).unwrap();
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&target)
        .output()
        .unwrap();
    assert!(made.status.success(), "mklink /J failed: {made:?}");
    assert!(cut_core::test_isolation::directory_identity(&target).is_some());
    assert_eq!(
        cut_core::test_isolation::directory_identity(&junction),
        None,
        "a junction is never the folder"
    );
}
