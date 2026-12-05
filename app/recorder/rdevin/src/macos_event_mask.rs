// CoreGraphics event type numbers. Preserve the existing pointer events:
// left/right button transitions, movement, dragging and scroll.
const POINTER_EVENTS: u64 =
    (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 6) | (1 << 7) | (1 << 22);
// KeyDown, KeyUp and FlagsChanged.
const KEYBOARD_EVENTS: u64 = (1 << 10) | (1 << 11) | (1 << 12);

pub(crate) enum CaptureRoute {
    PollPointer,
    KeyboardTap(u64),
}

pub(crate) fn capture_route(pointer: bool, keys: bool) -> Option<CaptureRoute> {
    match (pointer, keys) {
        (false, false) => None,
        (true, false) => Some(CaptureRoute::PollPointer),
        (false, true) => Some(CaptureRoute::KeyboardTap(KEYBOARD_EVENTS)),
        (true, true) => Some(CaptureRoute::KeyboardTap(POINTER_EVENTS | KEYBOARD_EVENTS)),
    }
}
