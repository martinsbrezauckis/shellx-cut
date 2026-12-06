//! Server-boundary capture cadence construction.
//!
//! Final media facts are deliberately assembled by `CaptureOutput` from the
//! existing record-recovery verification path; this module never starts a probe.

use record_core::CaptureCadence;

pub(crate) fn from_server_fps(value: f64) -> Result<CaptureCadence, cut_core::CutError> {
    CaptureCadence::from_server_fps(value).map_err(|_| {
        cut_core::CutError::new(
            cut_core::error_codes::INVALID_ARGS,
            "Cut could not use this frame rate.",
            "The supplied value cannot be saved as an exact decimal frame rate.",
        )
        .with_suggested_action("Enter a supported frame rate in fps, such as 30 or 29.97.")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_decimal_preserves_fractional_request_and_backend_policy() {
        let cadence = from_server_fps(29.97).unwrap();
        assert_eq!(cadence.requested.num, 2_997);
        assert_eq!(cadence.requested.den, 100);
        assert_eq!(cadence.backend_requested.num, 30);
        assert_eq!(cadence.backend_requested.den, 1);
    }

    #[test]
    fn invalid_server_fps_refusal_explains_cause_and_supported_examples() {
        for bad in [f64::NAN, f64::INFINITY, 0.0, -30.0, 1e30] {
            let err = from_server_fps(bad).unwrap_err();
            assert_eq!(err.code, cut_core::error_codes::INVALID_ARGS);
            assert_eq!(err.message, "Cut could not use this frame rate.");
            assert_eq!(
                err.cause,
                "The supplied value cannot be saved as an exact decimal frame rate."
            );
            assert!(
                err.suggested_action
                    .as_deref()
                    .is_some_and(|a| a.contains("30 or 29.97")),
                "{err:?}"
            );
        }
    }
}
