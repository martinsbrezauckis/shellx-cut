//! The fragment-closed message of every supported GStreamer, read through the
//! native parser without a pipeline, and the checks that refuse an unreadable
//! message or a missing element property with a sentence.
//!
//! GStreamer 1.24 (Ubuntu 24.04, the oldest supported release) names no
//! fragment id, offset or duration in `splitmuxsink-fragment-closed`; 1.26 and
//! newer do. Both shapes are covered here, and the shapes that fit neither.

use crate::linux_gst_native::{
    sxc_linux_gst_test_closed_message, sxc_linux_gst_test_missing_property,
};

/// What the native parser made of one message variant.
struct Parsed {
    accepted: bool,
    id: u32,
    offset_ns: u64,
    duration_ns: u64,
    why: String,
}

fn parse(variant: i32) -> Parsed {
    let (mut id, mut offset, mut duration) = (u32::MAX, 0u64, 0u64);
    let mut why = [0 as libc::c_char; 256];
    let accepted = unsafe {
        sxc_linux_gst_test_closed_message(
            variant,
            &mut id,
            &mut offset,
            &mut duration,
            why.as_mut_ptr(),
            why.len(),
        )
    } == 1;
    Parsed {
        accepted,
        id,
        offset_ns: offset,
        duration_ns: duration,
        why: unsafe { std::ffi::CStr::from_ptr(why.as_ptr()) }
            .to_string_lossy()
            .into_owned(),
    }
}

#[test]
fn gstreamer_1_24_message_gets_its_fragment_from_the_location_and_its_times_from_running_times() {
    // Variant 0: the first of two fragments; opened at 100, closed at 15099.
    let first = parse(0);
    assert!(first.accepted, "{}", first.why);
    assert_eq!(
        (first.id, first.offset_ns, first.duration_ns),
        (0, 100, 14_999)
    );
    // Variant 1: the last fragment; opened at 15100, closed at 20000.
    let last = parse(1);
    assert!(last.accepted, "{}", last.why);
    assert_eq!(
        (last.id, last.offset_ns, last.duration_ns),
        (1, 15_100, 4_900)
    );
    // Variant 6: a location and no end time: accepted, duration unknown (the
    // capture then takes the stop clock for the last fragment).
    let no_end = parse(6);
    assert!(no_end.accepted, "{}", no_end.why);
    assert_eq!(no_end.duration_ns, u64::MAX);
}

#[test]
fn gstreamer_1_26_message_is_taken_as_it_is() {
    let message = parse(2);
    assert!(message.accepted, "{}", message.why);
    assert_eq!(
        (message.id, message.offset_ns, message.duration_ns),
        (7, 5, 9)
    );
}

#[test]
fn a_message_that_names_no_fragment_is_a_diagnosed_error_not_a_silent_skip() {
    for (variant, expected) in [
        (3, "names no fragment"),
        (4, "'/elsewhere.mp4' is not one this recording handed out"),
        (5, "fragment 1 has no fragment-offset"),
    ] {
        let message = parse(variant);
        assert!(!message.accepted, "variant {variant} must be refused");
        assert!(
            message.why.contains(expected),
            "variant {variant}: {}",
            message.why
        );
    }
}

#[test]
fn a_missing_element_property_is_named_with_the_gstreamer_version() {
    let mut why = [0 as libc::c_char; 256];
    let refused = unsafe { sxc_linux_gst_test_missing_property(why.as_mut_ptr(), why.len()) };
    assert_eq!(refused, 1);
    let text = unsafe { std::ffi::CStr::from_ptr(why.as_ptr()) }.to_string_lossy();
    assert!(
        text.contains("no 'no-such-property' property") && text.contains("GStreamer 1."),
        "{text}"
    );
}

#[test]
fn the_running_gstreamer_is_at_least_the_supported_minimum() {
    super::check_gstreamer_version().expect("the build links a supported GStreamer");
}
