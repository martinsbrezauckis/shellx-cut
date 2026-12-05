//! The oldest GStreamer the Linux screen recorder runs on.
//!
//! 1.24 is what Ubuntu 24.04 ships (1.24.2) and what the Fedora releases the
//! RPM is built for carry; the DEB and RPM metadata (`tauri.conf.json`) require
//! glibc 2.39, which is that generation. Older releases lack `splitmuxsink`
//! behaviour the capture relies on (async finalize with fragment messages), so
//! the Doctor says so and Start refuses with the same sentence.
#![cfg_attr(
    not(all(target_os = "linux", feature = "capture-linux")),
    allow(dead_code)
)]

/// Oldest supported GStreamer, `(major, minor)`.
pub(crate) const MIN_GSTREAMER: (u32, u32) = (1, 24);

/// `"1.24"` for messages.
pub(crate) fn min_text() -> String {
    format!("{}.{}", MIN_GSTREAMER.0, MIN_GSTREAMER.1)
}

/// True when `(major, minor)` is at least the supported minimum.
pub(crate) fn is_supported(major: u32, minor: u32) -> bool {
    (major, minor) >= MIN_GSTREAMER
}

/// The one sentence for a GStreamer that is too old.
pub(crate) fn too_old_sentence(major: u32, minor: u32, micro: u32) -> String {
    format!(
        "GStreamer {major}.{minor}.{micro} is too old for screen recording; GStreamer {} or \
         newer is needed (the version of Ubuntu 24.04 and Fedora 40)",
        min_text()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_minimum_is_the_oldest_supported_distribution() {
        assert!(is_supported(1, 24));
        assert!(is_supported(1, 28));
        assert!(is_supported(2, 0));
        assert!(!is_supported(1, 22));
        assert!(!is_supported(0, 99));
        assert_eq!(min_text(), "1.24");
        assert!(too_old_sentence(1, 22, 6).contains("1.22.6"));
    }
}
