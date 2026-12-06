//! Deadline and environment control for owned children.

use super::{current_render_process_control, RenderProcessControl};
use std::time::{Duration, Instant};

pub(crate) fn bounded_current_control(timeout: Duration) -> RenderProcessControl {
    let mut control = current_render_process_control()
        .unwrap_or_else(|| RenderProcessControl::bounded(timeout, || false));
    control.deadline = control.deadline.min(Instant::now() + timeout);
    control
}

impl RenderProcessControl {
    /// Children get only the variables set on `Command` (`Command::env_clear`,
    /// which stable Rust does not expose to custom spawners).
    pub fn with_clean_env(mut self, clean_env: bool) -> Self {
        self.clean_env = clean_env;
        self
    }
}
