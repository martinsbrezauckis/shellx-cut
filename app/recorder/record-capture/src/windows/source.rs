//! Resolve the exact WGC source before input or encoder setup.

use super::{cap_err, monitor_surface};
use crate::region_geometry::NativePixelCrop;
use crate::{surface_coordinates, CaptureConfig, CaptureRegion};
use record_core::Result;
use windows_capture::{monitor::Monitor as WcMonitor, window::Window as WcWindow};

#[derive(Clone, Copy)]
pub(super) enum Src {
    Monitor(WcMonitor),
    Window(WcWindow),
}

pub(super) fn initial_source(
    cfg: &CaptureConfig,
) -> Result<(Src, u32, u32, Option<surface_coordinates::CaptureSurface>)> {
    let (src, parent_w, parent_h, parent_surface) = if let Some(ref window_id) = cfg.window {
        let (win, width, height) = crate::windows_capture_source::window(
            window_id,
            crate::windows_capture_source::WindowResolution::RecordingStart,
        )?;
        (Src::Window(win), width, height, None)
    } else {
        let monitor =
            crate::windows_capture_source::monitor(cfg.monitor, cfg.monitor_id.as_deref())?;
        let width = monitor
            .width()
            .map_err(|error| cap_err("monitor width", error))?;
        let height = monitor
            .height()
            .map_err(|error| cap_err("monitor height", error))?;
        let surface = monitor_surface(&monitor);
        (Src::Monitor(monitor), width, height, surface)
    };
    Ok((src, parent_w, parent_h, parent_surface))
}

/// Resolve one admitted Resume choice with the exact native Start validators.
/// The returned item has no writer or capture effects until WGC starts it.
pub(super) fn resume_source(
    cfg: &CaptureConfig,
    choice: &crate::ResumeScreenSelection,
) -> Result<Option<(Src, Option<crate::region_geometry::NativePixelCrop>)>> {
    use crate::ResumeScreenSelection;

    let mut candidate = cfg.clone();
    candidate.window = None;
    candidate.monitor = None;
    candidate.monitor_id = None;
    candidate.region = None;
    match choice {
        ResumeScreenSelection::Keep | ResumeScreenSelection::End => return Ok(None),
        ResumeScreenSelection::Window { window_id } => {
            let (window, _, _) = crate::windows_capture_source::window(
                window_id,
                crate::windows_capture_source::WindowResolution::ReadinessCheck,
            )?;
            return Ok(Some((Src::Window(window), None)));
        }
        ResumeScreenSelection::Display { monitor_id } => {
            candidate.monitor_id = Some(monitor_id.clone());
        }
        ResumeScreenSelection::Region { monitor_id, region } => {
            candidate.monitor_id = Some(monitor_id.clone());
            candidate.region = Some(*region);
            if !crate::region_display_source::region_guard_is_current(monitor_id, *region) {
                return Err(cap_err(
                    "resume the selected Region",
                    "the selected display geometry changed; choose the Region again",
                ));
            }
        }
    }
    let (source, width, height, _) = initial_source(&candidate)?;
    let crop = candidate
        .region
        .map(|region| {
            let crop = crate::region_geometry::NativePixelCrop::from_capture_region(region)
                .ok_or_else(|| cap_err("resume the selected Region", "the crop is invalid"))?;
            if crop.parent_size() != (width, height) {
                return Err(cap_err(
                    "resume the selected Region",
                    "the selected display size changed; choose the Region again",
                ));
            }
            Ok(crop)
        })
        .transpose()?;
    Ok(Some((source, crop)))
}

pub(crate) fn validate_resume_source(
    cfg: &CaptureConfig,
    choice: &crate::ResumeScreenSelection,
) -> Result<()> {
    resume_source(cfg, choice).map(|_| ())
}

/// Revalidate the actual target immediately before WGC opens a new writer.
/// A replacement may differ in dimensions because every frame fits the
/// original recording canvas. The original source keeps its existing guard.
pub(super) fn select_for_wgc_start(
    cfg: &CaptureConfig,
    initial: Src,
    parent_size: (u32, u32),
    original_crop: Option<crate::region_geometry::NativePixelCrop>,
    fresh: bool,
    choice: Option<&crate::ResumeScreenSelection>,
) -> Result<(Src, Option<crate::region_geometry::NativePixelCrop>, bool)> {
    if let Some((source, crop)) = choice
        .map(|choice| resume_source(cfg, choice))
        .transpose()?
        .flatten()
    {
        return Ok((source, crop, true));
    }
    let source = if !fresh {
        initial
    } else if let Some(id) = cfg.window.as_deref() {
        let (window, _, _) = crate::windows_capture_source::window(
            id,
            crate::windows_capture_source::WindowResolution::ReadinessCheck,
        )?;
        Src::Window(window)
    } else if cfg.monitor_id.is_some() {
        Src::Monitor(crate::windows_capture_source::monitor(
            cfg.monitor,
            cfg.monitor_id.as_deref(),
        )?)
    } else {
        initial
    };
    if let (true, Src::Monitor(monitor)) = (fresh, source) {
        let width = monitor
            .width()
            .map_err(|cause| cap_err("resume monitor width", cause))?;
        let height = monitor
            .height()
            .map_err(|cause| cap_err("resume monitor height", cause))?;
        if (width, height) != parent_size {
            return Err(cap_err("resume monitor", "display geometry changed"));
        }
    }
    Ok((source, original_crop, false))
}

/// Apply controller exclusion and preview safety for the selected WGC source.
pub(super) fn configure_preview(cfg: &CaptureConfig, src: Src) {
    crate::windows_controller_exclusion::admit_controller_placement(
        cfg.controller_placement.as_ref(),
        matches!(src, Src::Window(_)),
    );
    if let Some(preview) = cfg.active_preview.as_ref() {
        if matches!(src, Src::Window(_)) {
            preview.set_controller_safety(
                crate::active_capture_preview::RecursionStatus::Possible,
                crate::active_capture_preview::ControllerExclusionStatus::NotApplicable,
            );
        } else {
            let excluded = cfg.controller_placement.as_ref().is_some_and(|placement| {
                placement.status().state == crate::CaptureControllerPlacementState::Excluded
            });
            preview.set_controller_safety(
                if excluded {
                    crate::active_capture_preview::RecursionStatus::None
                } else {
                    crate::active_capture_preview::RecursionStatus::Possible
                },
                if excluded {
                    crate::active_capture_preview::ControllerExclusionStatus::ConfirmedExcluded
                } else {
                    crate::active_capture_preview::ControllerExclusionStatus::NotConfirmed
                },
            );
        }
        preview.enable();
    }
}

/// Validate the selected Region against the exact monitor it was drawn on and
/// return the capture size, the cropped surface and the native crop.
pub(super) fn region_target(
    cfg: &CaptureConfig,
    region: CaptureRegion,
    src: Src,
    parent_w: u32,
    parent_h: u32,
    parent_surface: Option<surface_coordinates::CaptureSurface>,
) -> Result<(
    u32,
    u32,
    Option<surface_coordinates::CaptureSurface>,
    Option<NativePixelCrop>,
)> {
    if !cfg
        .monitor_id
        .as_deref()
        .is_some_and(|id| crate::region_display_source::region_guard_is_current(id, region))
    {
        return Err(cap_err(
            "capture the selected Region",
            "the selected display changed before WGC started; choose the region again",
        ));
    }
    if matches!(src, Src::Window(_)) {
        return Err(cap_err(
            "capture the selected Region",
            "a Region must be bound to one exact monitor, not a window",
        ));
    }
    let crop = NativePixelCrop::from_capture_region(region)
        .ok_or_else(|| cap_err("capture the selected Region", "the native crop is invalid"))?;
    if crop.parent_size() != (parent_w, parent_h) {
        return Err(cap_err(
            "capture the selected Region",
            "the selected display changed size before WGC started",
        ));
    }
    let subsurface = parent_surface
        .and_then(|surface| surface.subsurface_from_native_crop(crop, parent_w, parent_h))
        .ok_or_else(|| {
            cap_err(
                "capture the selected Region",
                "the selected display geometry no longer maps to the native crop",
            )
        })?;
    let (width, height) = crop.output_size();
    Ok((
        width,
        height,
        Some(subsurface.capture_surface()),
        Some(crop),
    ))
}
