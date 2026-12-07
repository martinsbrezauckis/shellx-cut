use cut_core::CutError;
use std::io;

fn has_os_error_code(text: &str, code: i32) -> bool {
    let needle = format!("os error {code}");
    text.match_indices(&needle).any(|(idx, _)| {
        let rest = &text[idx + needle.len()..];
        !rest.as_bytes().first().is_some_and(u8::is_ascii_digit)
    })
}

/// Text of the promotion error only. The combined error built by
/// `retry.rs` is "job record temporary cleanup failed: {cleanup}; promotion
/// failed: {promotion}"; a lock on the temporary cleanup file (32/33) must
/// never decide the wording about the job record itself.
fn promotion_text(error: &io::Error) -> Option<String> {
    let text = error.to_string();
    text.contains("temporary cleanup failed:").then(|| {
        text.split_once("promotion failed:")
            .map(|(_, promotion)| promotion.to_string())
            .unwrap_or_default()
    })
}

fn is_sharing_or_lock_windows_write_error(error: &io::Error) -> bool {
    // Only 32 (sharing violation) and 33 (lock violation) of the promotion
    // prove another program is holding or locking the file.
    match promotion_text(error) {
        Some(text) => has_os_error_code(&text, 32) || has_os_error_code(&text, 33),
        None => matches!(error.raw_os_error(), Some(32 | 33)),
    }
}

fn is_access_denied_windows_write_error(error: &io::Error) -> bool {
    match promotion_text(error) {
        Some(text) => has_os_error_code(&text, 5),
        None => error.raw_os_error() == Some(5),
    }
}

/// Build wording when saving a live job record fails. On Windows
/// (`windows_plain`), sharing/lock contentions (`os error 32/33`) name that
/// another program is holding the file, access denied (`os error 5`) gives an
/// access-denied explanation and folder next step, and other errors use plain
/// phrases rather than Rust `ErrorKind` debug names. Non-Windows keeps the
/// fixed `ErrorKind` suffix required by untouched Unix regression tests while
/// still excluding OS error text and paths.
pub(super) fn persist_write_error(
    job_id: &str,
    error: &io::Error,
    windows_plain: bool,
) -> CutError {
    if windows_plain && is_sharing_or_lock_windows_write_error(error) {
        return CutError::new(
            cut_core::error::codes::IO,
            format!("Could not save job '{job_id}' because another program is using its file"),
            "Another program (such as antivirus software or cloud sync) is holding the job record file.",
        )
        .with_suggested_action(
            "Wait a moment and try again. If this keeps happening, pause cloud sync or scanning on the project folder.",
        );
    }

    if windows_plain && is_access_denied_windows_write_error(error) {
        return CutError::new(
            cut_core::error::codes::IO,
            format!("Could not save job '{job_id}'"),
            "Cut could not write the job record because access was denied.",
        )
        .with_suggested_action("Check the folder can be written, or pick another project folder.");
    }

    let cause = if windows_plain {
        let phrase = cut_core::error::io_kind_phrase(error.kind());
        format!("The job record could not be written because {phrase}.")
    } else {
        format!("The job record could not be written ({:?}).", error.kind())
    };
    let action = match error.kind() {
        io::ErrorKind::StorageFull => "Free disk space, then try again.",
        io::ErrorKind::PermissionDenied => {
            "Check write access to the project folder, then try again."
        }
        io::ErrorKind::NotFound => "Check that the project folder still exists, then try again.",
        _ => "Check disk space and write access to the project folder, then try again.",
    };
    CutError::new(
        cut_core::error::codes::IO,
        format!("Could not save job '{job_id}'"),
        cause,
    )
    .with_suggested_action(action)
}

/// Plain-language summary stored in `JobRecord.persistence_error` when a live
/// job record write fails. Never exposes `code: message (cause: ...)` or Rust
/// `ErrorKind` debug names.
pub(crate) fn plain_persistence_notice(error: &CutError) -> String {
    let msg = error.message.trim().trim_end_matches('.');
    let cause = error.cause.trim();
    match error.suggested_action.as_deref().map(str::trim) {
        Some(action) if !action.is_empty() => format!("{msg}. {cause} {action}"),
        _ => format!("{msg}. {cause}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_sharing_write_error_32_and_33_explain_another_program_in_plain_words() {
        for code in [32, 33] {
            let io_err = io::Error::from_raw_os_error(code);
            let cut_err = persist_write_error("job_009", &io_err, true);
            let notice = plain_persistence_notice(&cut_err);
            assert!(
                notice.to_ascii_lowercase().contains("another program"),
                "os error {code}: {notice}"
            );
            assert!(
                !notice.contains("os error")
                    && !notice.contains("PermissionDenied")
                    && !notice.contains("could not persist")
                    && !notice.contains("io:"),
                "os error {code} leaked technical detail: {notice}"
            );
        }
    }

    #[test]
    fn windows_access_denied_error_5_explains_access_denied_not_another_program() {
        let cases = [
            io::Error::from_raw_os_error(5),
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "job record temporary cleanup failed: Access is denied. (os error 5); promotion failed: Access is denied. (os error 5)",
            ),
        ];
        for io_err in cases {
            let cut_err = persist_write_error("job_009", &io_err, true);
            let notice = plain_persistence_notice(&cut_err);
            let lower = notice.to_ascii_lowercase();
            assert!(
                lower.contains("cut could not write the job record because access was denied"),
                "os error 5 missing access-denied explanation: {notice}"
            );
            assert!(
                lower.contains("check") && lower.contains("pick another project folder"),
                "os error 5 missing folder next step: {notice}"
            );
            assert!(
                !lower.contains("another program"),
                "os error 5 must not claim another program holds the file: {notice}"
            );
            assert!(
                !notice.contains("os error")
                    && !notice.contains("PermissionDenied")
                    && !notice.contains("could not persist")
                    && !notice.contains("io:"),
                "os error 5 leaked technical detail: {notice}"
            );
        }
    }

    #[test]
    fn combined_cleanup_and_promotion_error_classifies_the_promotion_only() {
        let combined = |cleanup: i32, promotion: i32| {
            io::Error::other(format!(
                    "job record temporary cleanup failed: x (os error {cleanup}); promotion failed: y (os error {promotion})"
                ),
            )
        };
        for (cleanup, promotion, sharing) in
            [(32, 5, false), (33, 5, false), (5, 32, true), (5, 33, true)]
        {
            let notice = plain_persistence_notice(&persist_write_error(
                "job_011",
                &combined(cleanup, promotion),
                true,
            ))
            .to_ascii_lowercase();
            assert_eq!(
                notice.contains("another program"),
                sharing,
                "cleanup {cleanup} promotion {promotion}: {notice}"
            );
            if !sharing {
                assert!(
                    notice.contains("access was denied")
                        && notice.contains("pick another project folder"),
                    "cleanup {cleanup} promotion {promotion}: {notice}"
                );
            }
        }
    }

    #[test]
    fn non_busy_write_error_uses_plain_phrase_and_never_debug_enum_names() {
        for (kind, expected) in [
            (io::ErrorKind::StorageFull, "the disk is full"),
            (io::ErrorKind::PermissionDenied, "access was denied"),
            (io::ErrorKind::NotFound, "not found"),
            (io::ErrorKind::Other, "unexpected file error"),
        ] {
            let io_err = io::Error::new(kind, "raw os message");
            let cut_err = persist_write_error("job_010", &io_err, true);
            let notice = plain_persistence_notice(&cut_err);
            assert!(notice.contains(expected), "{kind:?}: {notice}");
            assert!(!notice.contains("raw os message"), "{kind:?}: {notice}");
            assert!(
                !notice.contains(&format!("({kind:?})")),
                "{kind:?}: {notice}"
            );
            let non_win = plain_persistence_notice(&persist_write_error("job_010", &io_err, false));
            assert!(!non_win.contains("raw os message"), "{kind:?}: {non_win}");
            assert!(
                !non_win.contains("could not persist"),
                "{kind:?}: {non_win}"
            );
            assert!(!non_win.contains("io:"), "{kind:?}: {non_win}");
        }
    }
}
