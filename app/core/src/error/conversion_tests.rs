use super::*;
use std::io::{Error, ErrorKind};

#[test]
fn file_errors_explain_the_problem_and_next_step_without_system_text() {
    for (kind, message, action) in [
        (ErrorKind::NotFound, "was not found", "location"),
        (ErrorKind::PermissionDenied, "denied access", "permissions"),
        (ErrorKind::StorageFull, "disk is full", "Free disk space"),
        (ErrorKind::InvalidData, "damaged", "another copy"),
        (ErrorKind::UnexpectedEof, "incomplete", "another copy"),
        (ErrorKind::ReadOnlyFilesystem, "read-only", "location"),
        (ErrorKind::AlreadyExists, "already exists", "different name"),
        (ErrorKind::Other, "could not finish", "Try again"),
        (ErrorKind::TimedOut, "could not finish", "Try again"),
    ] {
        let error = CutError::from(Error::new(kind, "RAW_DETAIL (os error 13)"));
        assert_eq!(error.code, codes::IO);
        assert!(error.message.contains(message), "{error}");
        assert!(error.suggested_action.as_deref().unwrap().contains(action));
        assert_eq!(error.io_diagnostic.as_ref().unwrap().kind, kind);
        assert!(!error.carries_outside_text());
        let wire = serde_json::to_string(&VerbResult::err(error)).unwrap();
        assert!(
            !wire.contains("RAW_DETAIL") && !wire.contains("os error"),
            "{wire}"
        );
    }
}

#[test]
fn damaged_data_keeps_the_location_without_echoing_parser_input() {
    for (input, reason) in [
        ("1e", "incomplete"),
        ("\n?", "damaged"),
        (r#""RAW_DETAIL""#, "value"),
    ] {
        let source = serde_json::from_str::<u64>(input).unwrap_err();
        let position = format!("line {}, column {}", source.line(), source.column());
        let error = CutError::from(source);
        assert_eq!(error.code, codes::INVALID_ARGS);
        assert!(error.cause.contains(reason), "{error}");
        assert!(error.cause.contains(&position), "{error}");
        assert!(error.suggested_action.is_some());
        assert!(!error.carries_outside_text());
        assert!(!error.cause.contains("RAW_DETAIL"));
    }
    let source = serde_json::from_value::<u64>(serde_json::json!("RAW_DETAIL")).unwrap_err();
    let error = CutError::from(source);
    assert_eq!(
        error.cause,
        "A value is missing or in a format Cut cannot use."
    );
}

#[test]
fn json_io_keeps_the_contract_code_and_diagnoses_the_underlying_failure() {
    let source = serde_json::Error::io(Error::new(ErrorKind::StorageFull, "RAW_DETAIL"));
    let error = CutError::from(source);
    assert_eq!(error.code, codes::INVALID_ARGS);
    assert_eq!(error.message, "The disk is full");
    assert_eq!(
        error.io_diagnostic.as_ref().unwrap().kind,
        ErrorKind::StorageFull
    );
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Free disk space, then try again.")
    );
    assert!(!error.cause.contains("RAW_DETAIL"));
}
