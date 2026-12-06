//! Transfer capture-wide callback effects only when a fresh WGC session is viable.

use super::*;

type PromoteEffects = Box<dyn FnOnce(&mut dyn FnMut()) -> Result<()> + Send>;
/// `true` = the shared gate admitted the Resume; `false` = Stop closed it first.
type FinishActivation = Box<dyn FnMut(&mut dyn FnMut() -> Result<bool>) -> Result<bool> + Send>;

/// A provisional WGC session cannot change capture-wide state until the
/// previous physical session has been retired successfully.
pub(crate) struct SessionEffects {
    promote: Option<PromoteEffects>,
    retire: Option<Box<dyn FnOnce(Option<CaptureSourceLifecycle>) + Send>>,
    promoted_lifecycle: Option<CaptureSourceLifecycle>,
    finish_activation: Option<FinishActivation>,
}

impl SessionEffects {
    pub(crate) fn provisional(
        promote: impl FnOnce(&mut dyn FnMut()) -> Result<()> + Send + 'static,
        retire: impl FnOnce(Option<CaptureSourceLifecycle>) + Send + 'static,
        lifecycle: Option<CaptureSourceLifecycle>,
    ) -> Self {
        Self {
            promote: Some(Box::new(promote)),
            retire: Some(Box::new(retire)),
            promoted_lifecycle: lifecycle,
            finish_activation: None,
        }
    }

    pub(crate) fn active(
        retire: impl FnOnce(Option<CaptureSourceLifecycle>) + Send + 'static,
    ) -> Self {
        Self {
            promote: None,
            retire: Some(Box::new(retire)),
            promoted_lifecycle: None,
            finish_activation: None,
        }
    }

    pub(crate) fn with_activation(
        mut self,
        finish: impl FnMut(&mut dyn FnMut() -> Result<bool>) -> Result<bool> + Send + 'static,
    ) -> Self {
        self.finish_activation = Some(Box::new(finish));
        self
    }
}

impl LiveWgcControl {
    /// Keep a native close callback out while publishing shared readiness.
    pub(crate) fn finish_resume_activation(
        &mut self,
        report: &mut dyn FnMut() -> Result<bool>,
    ) -> Result<bool> {
        if let Some(finish) = self
            .effects
            .as_mut()
            .and_then(|effects| effects.finish_activation.as_mut())
        {
            return finish(report);
        }
        // Synthetic controls have no native callback owner.
        if self.source_closed.load(Ordering::Acquire) || self.capture_halted.load(Ordering::Acquire)
        {
            return Err(cap_err(
                "finish Resume activation",
                "the screen source closed",
            ));
        }
        let admitted = report()?;
        self.resume_activation_pending
            .store(false, Ordering::Release);
        Ok(admitted)
    }

    pub(crate) fn promote_with(&mut self, retire_old: &mut dyn FnMut()) -> Result<()> {
        if self.source_closed.load(Ordering::Acquire) || self.capture_halted.load(Ordering::Acquire)
        {
            return Err(cap_err(
                "promote WGC session",
                "the fresh selected source closed",
            ));
        }
        let promote = self
            .effects
            .as_mut()
            .and_then(|effects| effects.promote.take())
            .ok_or_else(|| cap_err("promote WGC session", "session is not provisional"))?;
        promote(retire_old)?;
        self.source_lifecycle = self
            .effects
            .as_mut()
            .and_then(|effects| effects.promoted_lifecycle.take());
        Ok(())
    }

    pub(crate) fn retire_effects(&mut self) {
        let lifecycle = self.source_lifecycle.take();
        if let Some(retire) = self
            .effects
            .as_mut()
            .and_then(|effects| effects.retire.take())
        {
            retire(lifecycle);
        } else if let Some(lifecycle) = lifecycle {
            lifecycle.expect_segment_close();
        }
    }
}

pub(crate) struct HandlerEffects {
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) terminal_gate: Option<crate::pause_gate::PauseGateCloser>,
    pub(crate) readiness: Option<CaptureReadiness>,
    pub(crate) source_lifecycle: Option<CaptureSourceLifecycle>,
    pub(crate) window_clicks: Option<crate::windows_window_clicks::WindowClickCapture>,
    pub(crate) active_preview: Option<crate::active_capture_preview::ActiveCapturePreview>,
    pub(crate) arm_window: bool,
}

impl Handler {
    pub(crate) fn retire_effects(&mut self) {
        self.stop = Arc::new(AtomicBool::new(false));
        self.terminal_gate = None;
        self.readiness = None;
        self.source_lifecycle = None;
        self.window_clicks = None;
        self.active_preview = None;
    }

    pub(crate) fn promote_effects(
        &mut self,
        effects: HandlerEffects,
        retire_old: &mut dyn FnMut(),
    ) -> Result<()> {
        if self.source_closed.load(Ordering::Acquire) {
            return Err(cap_err(
                "promote WGC session",
                "the fresh selected source closed",
            ));
        }
        retire_old();
        if effects.arm_window {
            if let Some(lifecycle) = effects.source_lifecycle.as_ref() {
                lifecycle.arm_next_owned_segment(
                    "Windows Graphics Capture is watching the exact selected window for closure.",
                );
            }
        }
        self.stop = effects.stop;
        self.terminal_gate = effects.terminal_gate;
        self.readiness = effects.readiness;
        self.source_lifecycle = effects.source_lifecycle;
        self.window_clicks = effects.window_clicks;
        self.active_preview = effects.active_preview.and_then(|preview| {
            let generation = preview.begin_segment()?;
            if let Some((private, _)) = self.active_preview.as_ref() {
                preview.adopt_fresh_frame(generation, private);
            }
            Some((preview, generation))
        });
        Ok(())
    }
}
