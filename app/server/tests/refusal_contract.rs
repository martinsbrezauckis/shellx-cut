#[cfg(target_os = "linux")]
use std::{path::Path, process::Command};

#[cfg(target_os = "linux")]
#[test]
fn new_and_audited_refusals_carry_cause_and_next_action() {
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/private-tests/refusal-contract.py"
    );
    if !Path::new(script).exists() {
        eprintln!("private refusal source contract is absent from this public export");
        return;
    }
    let result = Command::new("python3")
        .arg(script)
        .output()
        .expect("run refusal source contract");
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
