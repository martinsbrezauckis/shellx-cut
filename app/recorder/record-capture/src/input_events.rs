//! Transform accepted native events without retaining paused samples.
use super::*;

pub(super) fn record_event(
    state: &Mutex<InputState>,
    clock: &InputClock,
    capture_keys: bool,
    observer: &mut Option<InputObserver>,
    event: rdevin::Event,
    now: Instant,
) {
    let Some(timestamp_ms) = clock.elapsed_ms(now) else {
        return;
    };
    append_if_accepting(state, |state| {
        seed::flush_initial(state, clock, false);
        let input = &mut state.input;
        // Recheck under the sample mutex: a callback queued before a pause or
        // seal cannot notify its observer after it wins admission.
        if clock.elapsed_ms(now).is_none()
            || event
                .native_pointer
                .as_ref()
                .is_some_and(|p| !clock.accepts_age(now, p.age_ms))
        {
            return;
        }
        if let Some(observer) = observer.as_mut() {
            observer(&event, timestamp_ms, now);
        }
        match event.event_type {
            rdevin::EventType::MouseMove { x, y } => {
                input.last = (x, y);
                input.has_absolute_position = true;
                input.cursor.push(record_core::CursorSample {
                    t_ms: timestamp_ms,
                    x,
                    y,
                });
            }
            rdevin::EventType::ButtonPress(button) => push_click(
                input,
                timestamp_ms,
                map_button(button),
                true,
                event.native_pointer.as_ref(),
            ),
            rdevin::EventType::ButtonRelease(button) => push_click(
                input,
                timestamp_ms,
                map_button(button),
                false,
                event.native_pointer.as_ref(),
            ),
            rdevin::EventType::Wheel { delta_x, delta_y } => {
                let (x, y) = input.last;
                input.scrolls.push(record_core::ScrollSample {
                    t_ms: timestamp_ms,
                    x,
                    y,
                    dx: delta_x as f64,
                    dy: delta_y as f64,
                });
            }
            rdevin::EventType::KeyPress(key) if capture_keys => {
                input.keys.push(record_core::KeySample {
                    t_ms: timestamp_ms,
                    key: format!("{key:?}"),
                    down: true,
                });
            }
            rdevin::EventType::KeyRelease(key) if capture_keys => {
                input.keys.push(record_core::KeySample {
                    t_ms: timestamp_ms,
                    key: format!("{key:?}"),
                    down: false,
                });
            }
            _ => {}
        }
    });
}

pub(super) fn seed_initial_position(
    input: &mut Input,
    timestamp_ms: u64,
    point: Option<(f64, f64)>,
) {
    if input.has_absolute_position {
        return;
    }
    let Some((x, y)) = point.filter(|(x, y)| x.is_finite() && y.is_finite()) else {
        return;
    };
    input.last = (x, y);
    input.has_absolute_position = true;
    input.cursor.push(record_core::CursorSample {
        t_ms: timestamp_ms,
        x,
        y,
    });
}

pub(super) fn push_click(
    input: &mut Input,
    timestamp_ms: u64,
    button: record_core::MouseButton,
    down: bool,
    native: Option<&rdevin::NativePointerSample>,
) {
    let (t_ms, x, y, position_quality) = match native {
        Some(point) => {
            // A queued event from before this take does not belong to its timeline.
            let Some(t_ms) = timestamp_ms.checked_sub(u64::from(point.age_ms)) else {
                return;
            };
            let fresh = point.age_ms <= 100 && point.x.is_finite() && point.y.is_finite();
            if fresh {
                // This is a real button payload position, even without a preceding
                // MouseMove. Window capture discards this synthetic cursor track.
                input.last = (point.x, point.y);
                input.has_absolute_position = true;
                input.cursor.push(record_core::CursorSample {
                    t_ms,
                    x: point.x,
                    y: point.y,
                });
            }
            let (x, y) = if point.x.is_finite() && point.y.is_finite() {
                (point.x, point.y)
            } else {
                (0.0, 0.0)
            };
            (
                t_ms,
                x,
                y,
                if fresh {
                    ClickPositionQuality::Exact
                } else {
                    ClickPositionQuality::Unavailable
                },
            )
        }
        None => (
            timestamp_ms,
            input.last.0,
            input.last.1,
            click_quality(input),
        ),
    };
    input.clicks.push(record_core::ClickSample {
        t_ms,
        x,
        y,
        button,
        down,
        position_quality,
    });
}

fn click_quality(input: &Input) -> ClickPositionQuality {
    if input.has_absolute_position {
        ClickPositionQuality::Exact
    } else {
        ClickPositionQuality::Unavailable
    }
}

#[cfg(all(windows, feature = "capture-windows"))]
#[derive(Clone)]
pub(crate) struct InputSeedHandle {
    pub(super) state: Arc<Mutex<InputState>>,
    pub(super) has_native: bool,
    pub(super) clock: InputClock,
}

#[cfg(all(windows, feature = "capture-windows"))]
impl InputSeedHandle {
    pub(crate) fn seed_at_origin(&self) {
        self.seed_with(rdevin::current_pointer_position);
    }

    pub(super) fn seed_with(&self, read: impl FnOnce() -> Option<(f64, f64)>) {
        if self.has_native {
            seed::read_initial(&self.state, &self.clock, Some(0), read);
        }
    }
}
