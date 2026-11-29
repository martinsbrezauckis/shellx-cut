#[test]
fn recording_file_failure_is_plain() {
    let error = super::io_error("internal example", "Keep the recording.");
    assert_eq!(
        error.message,
        "The saved recording information could not be read or saved"
    );
    assert_eq!(
        error.cause,
        "Cut could not read or save the recording information"
    );
    assert!(!error.message.contains("journal"));
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Keep the recording.")
    );
}
