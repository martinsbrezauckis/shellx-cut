/// Run a state-home fixture in its own process so other tests cannot observe
/// its environment or lose their files when its temporary directory is dropped.
pub(super) fn run_with_private_home(test: &str) -> bool {
    const CHILD: &str = "SHELLX_CUT_PRIVATE_HOME_TEST";
    if std::env::var(CHILD).as_deref() == Ok(test) {
        return false;
    }
    let home = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(CHILD, test)
        .env("SHELLX_CUT_HOME", home.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated {test} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    true
}
