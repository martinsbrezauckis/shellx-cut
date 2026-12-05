//! Fit replacement WGC samples into the recording’s fixed canvas.

use super::*;

impl WgcVideoEncoder {
    /// Fit a replacement source into the original encoder canvas. Each sample
    /// clears its own bars before the queued texture can be reused.
    pub(crate) fn send_fitted_frame(
        &mut self,
        frame: &Frame<'_>,
        crop: Option<crate::region_geometry::NativePixelCrop>,
    ) -> Result<Option<crate::window_frame_fit::WindowFrameFit>, Error> {
        let source_size = crop.map_or((frame.width(), frame.height()), |crop| crop.output_size());
        let fit =
            crate::window_frame_fit::WindowFrameFit::new(source_size, (self.width, self.height))
                .ok_or("invalid replacement source fit dimensions")?;
        let native = frame.timestamp()?.Duration;
        let (surface, fit) = if fit.is_identity() {
            (
                crate::windows_gpu_crop::snapshot_for_encoder(
                    frame,
                    self.width,
                    self.height,
                    crop,
                )?,
                fit,
            )
        } else {
            if self.window_fitter.is_none() {
                self.window_fitter = Some(crate::windows_wgc_window_fit::WindowFrameFitter::new(
                    frame.device(),
                )?);
            }
            let fitter = self
                .window_fitter
                .as_mut()
                .ok_or("replacement source fitter unavailable")?;
            match crop {
                Some(crop) => fitter.snapshot_region(frame, crop, (self.width, self.height))?,
                None => fitter.snapshot(frame, (self.width, self.height))?,
            }
        };
        Ok(self
            .send_snapshot(surface, native, Instant::now())?
            .then_some(fit))
    }
}
