//! Map evdev CLOCK_MONOTONIC payload time before consulting the pause gate.
use std::time::{Duration, Instant, SystemTime};

pub(super) struct KernelClock {
    at: Instant,
    stamp: SystemTime,
}
impl KernelClock {
    pub(super) fn sample() -> Option<Self> {
        Self::sample_with(|| {
            let mut stamp = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut stamp) } != 0 {
                return None;
            }
            Some(Duration::new(
                u64::try_from(stamp.tv_sec).ok()?,
                u32::try_from(stamp.tv_nsec).ok()?,
            ))
        })
    }

    pub(super) fn sample_with(read: impl FnOnce() -> Option<Duration>) -> Option<Self> {
        // The Instant must precede the native read. Its projection is a lower
        // bound, so calibration cannot shift a paused event past Resume.
        let at = Instant::now();
        let stamp = read()?;
        Some(Self {
            at,
            stamp: SystemTime::UNIX_EPOCH.checked_add(stamp)?,
        })
    }

    pub(super) fn event_at(&self, stamp: SystemTime) -> Option<Instant> {
        match stamp.duration_since(self.stamp) {
            Ok(delta) => self.at.checked_add(delta),
            Err(_) => self.at.checked_sub(self.stamp.duration_since(stamp).ok()?),
        }
    }
}
