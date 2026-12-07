//! A still source needs one newly captured picture after Resume.

use super::*;
use screencapturekit::screenshot_manager::SCScreenshotManager;

pub(crate) struct FreshFrame {
    filter: SCContentFilter,
    config: SCStreamConfiguration,
    writer: ScreenWriter,
    clock: crate::CaptureClock,
    source: Arc<SourceStatus>,
    region_mode: Option<crate::macos_region_mode::RegionModeGuard>,
    wanted: Option<(Instant, Instant)>,
    pending: Option<thread::JoinHandle<std::result::Result<(), String>>>,
    pending_activation: Option<(u64, Instant)>,
    pending_admission: Option<StreamAdmission>,
}

pub(super) struct FreshTarget {
    filter: SCContentFilter,
    config: SCStreamConfiguration,
    region_mode: Option<crate::macos_region_mode::RegionModeGuard>,
}

impl FreshFrame {
    pub(crate) fn new(
        filter: SCContentFilter,
        config: SCStreamConfiguration,
        writer: ScreenWriter,
        clock: Option<crate::CaptureClock>,
        source: Arc<SourceStatus>,
        region_mode: Option<crate::macos_region_mode::RegionModeGuard>,
    ) -> Self {
        Self {
            filter,
            config,
            writer,
            clock: clock
                .unwrap_or_default()
                .with_resume_activation_stream(crate::RecordingStream::ScreenVideo),
            source,
            region_mode,
            wanted: None,
            pending: None,
            pending_activation: None,
            pending_admission: None,
        }
    }

    pub(super) fn request(&mut self, opened: Instant) {
        self.wanted = Some((opened, Instant::now()));
    }

    /// An older screenshot request can finish after a Resume command. Refuse
    /// a target change until it has settled so it cannot seed the new writer.
    pub(super) fn replace_target(
        &mut self,
        filter: SCContentFilter,
        config: SCStreamConfiguration,
        region_mode: Option<crate::macos_region_mode::RegionModeGuard>,
    ) -> std::result::Result<FreshTarget, String> {
        if self.pending.is_some() {
            return Err("the previous screen picture request is still in progress".into());
        }
        let prior = FreshTarget {
            filter: std::mem::replace(&mut self.filter, filter),
            config: std::mem::replace(&mut self.config, config),
            region_mode: std::mem::replace(&mut self.region_mode, region_mode),
        };
        self.wanted = None;
        self.pending_activation = None;
        Ok(prior)
    }

    pub(super) fn restore_target(&mut self, previous: FreshTarget) {
        if let Some(admission) = self.pending_admission.take() {
            *admission
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        }
        // The outstanding OS request keeps its original filter and its own
        // revoked admission. Restoring the prior stream never waits for it.
        self.filter = previous.filter;
        self.config = previous.config;
        self.region_mode = previous.region_mode;
        self.wanted = None;
        self.pending_activation = None;
    }

    fn fail(&self, generation: u64, reason: String) {
        self.source
            .fail_activation(&self.clock, generation, Instant::now(), reason);
    }

    pub(super) fn poll(&mut self, notes: &mut Vec<String>) {
        if self
            .pending
            .as_ref()
            .is_some_and(thread::JoinHandle::is_finished)
        {
            if let Some(worker) = self.pending.take() {
                let result = worker.join().unwrap_or_else(|_| {
                    Err("The screen picture request stopped unexpectedly.".into())
                });
                if result.is_err() {
                    let reason = "the first screen picture after Resume could not be refreshed";
                    if let Some((generation, _)) = self.pending_activation.take() {
                        self.fail(generation, reason.into());
                    }
                    notes.push(super::pause::resume_refusal_message(reason));
                }
                self.pending_activation = None;
                self.pending_admission = None;
            }
        }
        if self.pending.is_some() {
            // One OS request may stall, but a Resume must still return a cause.
            // Keep its handle until completion rather than spawning more work.
            if self
                .pending_activation
                .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(5))
            {
                let (generation, _) = self.pending_activation.take().expect("expired request");
                self.fail(
                    generation,
                    "the first screen picture did not arrive within five seconds".into(),
                );
            }
            if self
                .wanted
                .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(5))
            {
                self.wanted = None;
                if let Some(generation) = self.source.activation_generation(&self.clock) {
                    self.fail(
                        generation,
                        "the previous screen picture request has not finished".into(),
                    );
                }
            }
            return;
        }
        let Some((opened, _)) = self.wanted.take() else {
            return;
        };
        if !self
            .clock
            .pause_gate()
            .is_some_and(|gate| gate.screen_active_since() == Some(opened))
        {
            return;
        }
        if self.writer.window().is_ok_and(|window| window.frames > 0) {
            return;
        }
        let generation = self.source.activation_generation(&self.clock);
        let (filter, config, writer) = (
            self.filter.clone(),
            self.config.clone(),
            self.writer.clone(),
        );
        let region_mode = self.region_mode.clone();
        let clock = self.clock.clone();
        self.pending_activation = generation.map(|generation| (generation, Instant::now()));
        let admission = Arc::new(std::sync::RwLock::new(true));
        self.pending_admission = Some(admission.clone());
        // SCK's completion may wait on the OS. Keep Stop and Pause responsive,
        // and admit its result only in this interval, never a later Resume.
        self.pending = Some(thread::spawn(move || {
            crate::macos::sck_init_cg();
            let in_interval = || {
                *admission
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    && clock
                        .pause_gate()
                        .is_some_and(|gate| gate.screen_active_since() == Some(opened))
            };
            let display_changed = std::cell::Cell::new(false);
            // One try: a screenshot, then its entry into the resumed file. A
            // picture the writer rejects (for example one stamped before the
            // Resume edge) is retried like a failed screenshot.
            let attempt = || -> std::result::Result<(), ()> {
                let sample =
                    SCScreenshotManager::capture_sample_buffer(&filter, &config).map_err(|_| ())?;
                // The read lock is held through the seed so a Pause or Stop
                // cannot revoke admission halfway.
                let admitted = admission
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !*admitted
                    || !clock
                        .pause_gate()
                        .is_some_and(|gate| gate.screen_active_since() == Some(opened))
                {
                    return Ok(());
                }
                if region_mode
                    .as_ref()
                    .is_some_and(|mode| !mode.check(Some(&sample)))
                {
                    display_changed.set(true);
                    return Ok(());
                }
                if !writer.seed_after_resume(&sample, opened)
                    && writer.window().is_ok_and(|window| window.frames == 0)
                {
                    return Err(());
                }
                Ok(())
            };
            match super::fresh_retry::capture_with_retry(
                attempt,
                in_interval,
                || writer.window().is_ok_and(|window| window.frames > 0),
                super::fresh_retry::REFRESH_BUDGET,
                super::fresh_retry::REFRESH_PAUSE,
            ) {
                _ if display_changed.get() => {
                    Err("the selected display changed before the refreshed picture arrived".into())
                }
                super::fresh_retry::Refresh::Failed => {
                    Err("The first screen picture after Resume could not be refreshed.".into())
                }
                _ => Ok(()),
            }
        }));
    }
}
