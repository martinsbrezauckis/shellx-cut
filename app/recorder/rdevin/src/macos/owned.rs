#![allow(improper_ctypes_definitions)]

use crate::macos::common::*;
use crate::macos_event_mask::CaptureRoute;
use crate::rdevin::{Button, Event, EventType, NativePointerSample};
use crate::OwnedListenerJoinError;
use cocoa::base::nil;
use cocoa::foundation::NSAutoreleasePool;
use core_graphics::event::{CGEventTapLocation, CGEventType};
use core_graphics::event_source::CGEventSourceStateID;
use lazy_static::lazy_static;
use std::os::raw::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

type OwnedEventCallback = Box<dyn FnMut(Event) + Send>;

lazy_static! {
    static ref OWNED_CALLBACK: Mutex<Option<OwnedEventCallback>> = Mutex::new(None);
}

/// The listener thread releases these retained Core Foundation objects. The
/// controller only asks the retained run loop to stop and wake up.
struct NativeState {
    run_loop: usize,
    source: usize,
    tap: usize,
}

struct Control {
    state: Mutex<Option<NativeState>>,
    stop_requested: AtomicBool,
}

/// Owns pointer sampling or a passive `ListenOnly` event tap on a worker thread.
/// It has no input interception or simulation path.
pub(crate) struct OwnedListener {
    control: Arc<Control>,
    thread: Option<JoinHandle<()>>,
    exited: mpsc::Receiver<Result<(), super::ListenError>>,
}

impl OwnedListener {
    pub(crate) fn start<T>(route: CaptureRoute, callback: T) -> Result<Self, super::ListenError>
    where
        T: FnMut(Event) + Send + 'static,
    {
        let control = Arc::new(Control {
            state: Mutex::new(None),
            stop_requested: AtomicBool::new(false),
        });
        let thread_control = control.clone();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (exit_tx, exit_rx) = mpsc::sync_channel(1);
        let thread = thread::spawn(move || {
            let outcome = match route {
                CaptureRoute::PollPointer => poll_pointer(callback, &thread_control, ready_tx),
                CaptureRoute::KeyboardTap(mask) => {
                    owned_listen(mask, callback, thread_control, ready_tx)
                }
            };
            let _ = exit_tx.send(outcome);
        });
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                control,
                thread: Some(thread),
                exited: exit_rx,
            }),
            Ok(Err(())) | Err(_) => match thread.join() {
                Ok(()) => match exit_rx.recv() {
                    Ok(Err(error)) => Err(error),
                    Ok(Ok(())) | Err(_) => Err(super::ListenError::ListenerThread),
                },
                Err(_) => Err(super::ListenError::ListenerThread),
            },
        }
    }

    pub(crate) fn request_stop(&self) -> Result<(), super::ListenError> {
        self.control.stop_requested.store(true, Ordering::Release);
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
        let state = self
            .control
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(state) = state.as_ref() else {
            return Ok(());
        };
        // SAFETY: `run_loop` was retained by the listener thread and remains
        // retained until that thread has returned from CFRunLoopRun and removed
        // the source/tap. Core Foundation permits stopping and waking this loop.
        unsafe {
            CFRunLoopStop(state.run_loop as CFRunLoopRef);
            CFRunLoopWakeUp(state.run_loop as CFRunLoopRef);
        }
        Ok(())
    }

    /// Wait no longer than `timeout` for the native listener to return. The
    /// final `join` happens only after its exit channel proves teardown ended.
    pub(crate) fn wait_for_exit(
        &mut self,
        timeout: Duration,
    ) -> Result<bool, OwnedListenerJoinError> {
        let Some(thread) = self.thread.take() else {
            return Ok(true);
        };
        match self.exited.recv_timeout(timeout) {
            Ok(result) => match thread.join() {
                Ok(()) => result.map(|()| true).map_err(OwnedListenerJoinError::from),
                Err(_) => Err(OwnedListenerJoinError::ThreadPanicked),
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.thread = Some(thread);
                Ok(false)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => match thread.join() {
                Ok(()) | Err(_) => Err(OwnedListenerJoinError::ThreadPanicked),
            },
        }
    }
}

// WindowServer checks Input Monitoring when creating a global event tap, even
// for a mouse-only mask. Read the cursor and button counters without a tap.
fn poll_pointer(
    mut callback: impl FnMut(Event),
    control: &Control,
    ready: mpsc::SyncSender<Result<(), ()>>,
) -> Result<(), super::ListenError> {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceCounterForEventType(state: CGEventSourceStateID, kind: CGEventType) -> u32;
    }

    const INTERVAL: Duration = Duration::from_millis(8);
    const SESSION: CGEventSourceStateID = CGEventSourceStateID::CombinedSessionState;
    const TRANSITIONS: [(CGEventType, EventType); 4] = [
        (
            CGEventType::LeftMouseDown,
            EventType::ButtonPress(Button::Left),
        ),
        (
            CGEventType::LeftMouseUp,
            EventType::ButtonRelease(Button::Left),
        ),
        (
            CGEventType::RightMouseDown,
            EventType::ButtonPress(Button::Right),
        ),
        (
            CGEventType::RightMouseUp,
            EventType::ButtonRelease(Button::Right),
        ),
    ];
    // SAFETY: The Quartz query takes only state and event type enum values.
    let counter = |kind| unsafe { CGEventSourceCounterForEventType(SESSION, kind) };
    let mut counts = TRANSITIONS.map(|(kind, _)| counter(kind));
    if ready.send(Ok(())).is_err() {
        return Err(super::ListenError::ListenerThread);
    }
    let mut previous = None;
    while !control.stop_requested.load(Ordering::Acquire) {
        if let Some((x, y)) = current_pointer_position() {
            if previous != Some((x, y)) {
                callback(pointer_event(EventType::MouseMove { x, y }, None));
                previous = Some((x, y));
            }
            // Separate counters preserve a press and release between two polls.
            // Timestamp these observations at the sampled cursor position.
            for (i, (kind, event_type)) in TRANSITIONS.iter().copied().enumerate() {
                let count = counter(kind);
                if count != counts[i] {
                    counts[i] = count;
                    callback(pointer_event(
                        event_type,
                        Some(NativePointerSample { x, y, age_ms: 0 }),
                    ));
                }
            }
        }
        thread::park_timeout(INTERVAL);
    }
    Ok(())
}

fn pointer_event(event_type: EventType, native_pointer: Option<NativePointerSample>) -> Event {
    Event {
        event_type,
        time: SystemTime::now(),
        unicode: None,
        platform_code: 0,
        position_code: 0,
        usb_hid: 0,
        extra_data: 0,
        native_pointer,
    }
}

fn owned_listen<T>(
    event_mask: CGEventMask,
    callback: T,
    control: Arc<Control>,
    ready: mpsc::SyncSender<Result<(), ()>>,
) -> Result<(), super::ListenError>
where
    T: FnMut(Event) + Send + 'static,
{
    *OWNED_CALLBACK.lock().unwrap() = Some(Box::new(callback));
    // The owned listener runs off the app main thread; key-layout translation
    // is dispatched back to that thread by the maintained converter.
    set_is_main_thread(false);
    let _pool = unsafe { NSAutoreleasePool::new(nil) };
    let tap = unsafe {
        CGEventTapCreate(
            CGEventTapLocation::HID,
            kCGHeadInsertEventTap,
            CGEventTapOption::ListenOnly,
            event_mask,
            event_callback,
            nil,
        )
    };
    if tap.is_null() {
        *OWNED_CALLBACK.lock().unwrap() = None;
        let _ = ready.send(Err(()));
        return Err(super::ListenError::EventTapError);
    }
    let source = unsafe { CFMachPortCreateRunLoopSource(nil, tap, 0) };
    if source.is_null() {
        unsafe { CFRelease(tap) };
        *OWNED_CALLBACK.lock().unwrap() = None;
        let _ = ready.send(Err(()));
        return Err(super::ListenError::LoopSourceError);
    }
    let run_loop = unsafe { CFRunLoopGetCurrent() };
    if run_loop.is_null() {
        unsafe {
            CFRelease(source as *const c_void);
            CFRelease(tap);
        }
        *OWNED_CALLBACK.lock().unwrap() = None;
        let _ = ready.send(Err(()));
        return Err(super::ListenError::RunLoopError);
    }
    unsafe {
        CFRetain(run_loop as *const c_void);
        CFRunLoopAddSource(run_loop, source, kCFRunLoopCommonModes);
        CGEventTapEnable(tap, true);
    }
    {
        let mut state = control.state.lock().unwrap();
        *state = Some(NativeState {
            run_loop: run_loop as usize,
            source: source as usize,
            tap: tap as usize,
        });
    }
    if ready.send(Ok(())).is_err() {
        let _ = stop(&control);
        free_state(&control);
        *OWNED_CALLBACK.lock().unwrap() = None;
        return Err(super::ListenError::ListenerThread);
    }

    // `request_stop` can arrive immediately after the start acknowledgement.
    // Check before entering the run loop so a pre-run stop cannot strand a tap.
    if control.stop_requested.load(Ordering::Acquire) {
        free_state(&control);
        *OWNED_CALLBACK.lock().unwrap() = None;
        return Ok(());
    }

    unsafe { CFRunLoopRun() };
    free_state(&control);
    *OWNED_CALLBACK.lock().unwrap() = None;
    Ok(())
}

fn stop(control: &Control) -> Result<(), super::ListenError> {
    control.stop_requested.store(true, Ordering::Release);
    let state = control
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(state) = state.as_ref() else {
        return Ok(());
    };
    unsafe {
        CFRunLoopStop(state.run_loop as CFRunLoopRef);
        CFRunLoopWakeUp(state.run_loop as CFRunLoopRef);
    }
    Ok(())
}

fn free_state(control: &Control) {
    let state = control
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    if let Some(state) = state {
        unsafe {
            let run_loop = state.run_loop as CFRunLoopRef;
            let source = state.source as CFRunLoopSourceRef;
            let tap = state.tap as CFMachPortRef;
            CGEventTapEnable(tap, false);
            CFRunLoopRemoveSource(run_loop, source, kCFRunLoopCommonModes);
            CFRelease(source as *const c_void);
            CFRelease(tap);
            CFRelease(run_loop as *const c_void);
        }
    }
}

unsafe extern "C" fn event_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    if let Ok(mut state) = KEYBOARD_STATE.lock() {
        if let Some(keyboard) = state.as_mut() {
            if let Some(event) = convert(event_type, &event, keyboard) {
                if let Some(callback) = OWNED_CALLBACK.lock().unwrap().as_mut() {
                    callback(event);
                }
            }
        }
    }
    // ListenOnly means preserve and return the original event without change.
    event
}
