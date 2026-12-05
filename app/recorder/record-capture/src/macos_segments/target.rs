//! A source query cannot block Stop or start unbounded parallel native queries.
use super::*;

#[derive(Default)]
pub(super) struct TargetCheck {
    pending: Option<thread::JoinHandle<std::result::Result<(), String>>>,
}

impl TargetCheck {
    pub(super) fn verify(
        &mut self,
        window: Option<&str>,
        monitor: Option<&str>,
        stop: &AtomicBool,
    ) -> std::result::Result<(), String> {
        if self.pending.as_ref().is_some_and(|job| !job.is_finished()) {
            return Err("the screen source is still being checked".into());
        }
        if let Some(done) = self.pending.take() {
            let _ = done.join();
        }
        let window = window.map(str::to_owned);
        let monitor = monitor.map(str::to_owned);
        self.pending = Some(
            thread::Builder::new()
                .name("cut-resume-source".into())
                .spawn(move || validate_target(window.as_deref(), monitor.as_deref()))
                .map_err(|_| "the screen source could not be checked".to_owned())?,
        );
        self.wait(stop, Instant::now() + Duration::from_secs(5))
    }

    fn wait(&mut self, stop: &AtomicBool, deadline: Instant) -> std::result::Result<(), String> {
        loop {
            if stop.load(Ordering::Acquire) {
                return Err("the recording is ending".into());
            }
            if self
                .pending
                .as_ref()
                .is_some_and(thread::JoinHandle::is_finished)
            {
                return self
                    .pending
                    .take()
                    .expect("finished source query")
                    .join()
                    .unwrap_or_else(
                        |_| Err("the screen source check stopped unexpectedly".into()),
                    );
            }
            if Instant::now() >= deadline {
                return Err("the screen source did not answer in time".into());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn validate_target(
    window: Option<&str>,
    monitor_id: Option<&str>,
) -> std::result::Result<(), String> {
    crate::macos::sck_init_cg();
    let content = SCShareableContent::get()
        .map_err(|_| "the screen source could not be checked".to_string())?;
    if let Some(window) = window {
        let id = crate::window_target::parse_macos_window_id(window);
        if !content
            .windows()
            .iter()
            .any(|w| Some(w.window_id()) == id && w.is_on_screen())
        {
            return Err("the selected window is closed or hidden".into());
        }
    } else if let Some(id) = monitor_id {
        if !content
            .displays()
            .iter()
            .any(|d| crate::macos_monitor_target::monitor_id(d).as_deref() == Some(id))
        {
            return Err("the selected screen is disconnected".into());
        }
    } else {
        return Err("the original screen could not be identified".into());
    }
    Ok(())
}
