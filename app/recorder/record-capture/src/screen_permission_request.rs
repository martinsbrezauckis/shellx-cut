//! The explicit screen permission request, called by the desktop button.

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

pub(super) fn screen_permission_granted() -> bool {
    // SAFETY: CoreGraphics owns the permission state and takes no Rust pointers.
    unsafe { CGPreflightScreenCaptureAccess() }
}

pub(super) fn request_screen_permission() {
    // SAFETY: CoreGraphics owns the permission state and takes no Rust pointers.
    let _ = unsafe { CGRequestScreenCaptureAccess() };
}
