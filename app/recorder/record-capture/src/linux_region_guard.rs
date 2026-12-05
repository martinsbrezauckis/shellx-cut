//! Validate Region before opening a portal, microphone or output path.
use crate::CaptureRegion;
pub(crate) fn ensure(region: Option<CaptureRegion>) -> record_core::Result<()> {
    region
        .map(crate::linux_region::validate_region)
        .transpose()
        .map(|_| ())
}
#[cfg(test)]
#[path = "linux_region_guard_tests.rs"]
mod tests;
