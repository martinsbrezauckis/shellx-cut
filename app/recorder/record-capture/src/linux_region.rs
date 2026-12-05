//! Exact Linux stream-pixel crops. No fallback, scaling guess or alignment repair.

use crate::CaptureRegion;
use record_core::{error_codes, RecordError, Result};

pub(crate) fn region_error(cause: impl Into<String>) -> RecordError {
    RecordError::new(
        error_codes::CAPTURE,
        "The selected recording area is no longer available.",
        cause,
    )
    .with_action("Keep the saved part, then choose the display and area again.")
}

pub(crate) fn validate_region(region: CaptureRegion) -> Result<CaptureRegion> {
    let (left, top, width, height, parent_width, parent_height) = region.native_parts();
    if width < 32 || height < 32 {
        return Err(region_error(
            "The recording area must be at least 32 × 32 pixels.",
        ));
    }
    CaptureRegion::new(left, top, width, height, parent_width, parent_height)
        .map(|_| region)
        .ok_or_else(|| region_error("Use an even, contained rectangle in stream pixels."))
}

/// Maps a known physical display rectangle only when every edge is an exact
/// stream-pixel boundary. Callers must establish source identity independently;
/// matching dimensions alone never establish that it is the requested display.
#[allow(dead_code)] // Used by Linux target admission after portal selection.
pub(crate) fn map_display_region(
    region: CaptureRegion,
    stream_width: u32,
    stream_height: u32,
) -> Result<CaptureRegion> {
    validate_region(region)?;
    let (left, top, width, height, display_width, display_height) = region.native_parts();
    let exact = |value: u32, stream: u32, display: u32| -> Result<u32> {
        let scaled = u64::from(value) * u64::from(stream);
        if stream == 0 || display == 0 || !scaled.is_multiple_of(u64::from(display)) {
            return Err(region_error(
                "The display rectangle cannot map exactly to this stream's pixels.",
            ));
        }
        u32::try_from(scaled / u64::from(display))
            .map_err(|_| region_error("The stream rectangle is too large."))
    };
    let mapped = CaptureRegion::new(
        exact(left, stream_width, display_width)?,
        exact(top, stream_height, display_height)?,
        exact(width, stream_width, display_width)?,
        exact(height, stream_height, display_height)?,
        stream_width,
        stream_height,
    )
    .ok_or_else(|| region_error("The mapped area must have even positions and dimensions."))?;
    validate_region(mapped)
}

/// Layout of only the admitted rows within a producer-initialized memory slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RegionFrameLayout {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub offset: usize,
    row_bytes: usize,
}

impl RegionFrameLayout {
    pub(crate) fn write(self, out: &mut impl std::io::Write, pixels: &[u8]) -> bool {
        // Validate the final byte before emitting anything, including after a
        // caller accidentally supplies a shorter slice than the planned one.
        let end = (self.height as usize)
            .checked_sub(1)
            .and_then(|row| row.checked_mul(self.stride))
            .and_then(|bytes| bytes.checked_add(self.offset))
            .and_then(|bytes| bytes.checked_add(self.row_bytes));
        if end.is_none_or(|end| end > pixels.len()) {
            return false;
        }
        for row in 0..self.height as usize {
            let start = self.offset + row * self.stride;
            if out
                .write_all(&pixels[start..start + self.row_bytes])
                .is_err()
            {
                return false;
            }
        }
        true
    }
}

pub(crate) fn region_frame_layout(
    region: Option<CaptureRegion>,
    frame_size: (u32, u32),
    bpp: usize,
    stride: usize,
    offset: usize,
    initialized_len: usize,
) -> Option<RegionFrameLayout> {
    let (frame_width, frame_height) = frame_size;
    if frame_width == 0 || frame_height == 0 || !matches!(bpp, 3 | 4) {
        return None;
    }
    let parent_row_bytes = (frame_width as usize).checked_mul(bpp)?;
    let stride = if stride == 0 {
        parent_row_bytes
    } else {
        stride
    };
    if stride < parent_row_bytes {
        return None;
    }
    let parent_end = (frame_height as usize)
        .checked_sub(1)?
        .checked_mul(stride)?
        .checked_add(offset)?
        .checked_add(parent_row_bytes)?;
    if parent_end > initialized_len {
        return None;
    }
    let (left, top, width, height) = if let Some(region) = region {
        validate_region(region).ok()?;
        let (left, top, width, height, pw, ph) = region.native_parts();
        if (pw, ph) != frame_size {
            return None;
        }
        (left, top, width, height)
    } else {
        (0, 0, frame_width, frame_height)
    };
    Some(RegionFrameLayout {
        width,
        height,
        stride,
        offset: offset
            .checked_add((top as usize).checked_mul(stride)?)?
            .checked_add((left as usize).checked_mul(bpp)?)?,
        row_bytes: (width as usize).checked_mul(bpp)?,
    })
}

/// Freeze the complete raw-pixel layout, not merely width and height: retaining
/// an old BGRx interpretation after a new RGB format would corrupt crop bytes.
pub(crate) fn validate_region_format(
    region: Option<CaptureRegion>,
    previous: Option<(u32, u32, u32)>,
    current: (u32, u32, u32),
) -> Result<()> {
    let Some(region) = region else { return Ok(()) };
    validate_region(region)?;
    let (_, _, _, _, width, height) = region.native_parts();
    if (width, height) != (current.0, current.1) || previous.is_some_and(|p| p != current) {
        return Err(region_error("The shared display's pixel size or format changed. Recording stopped before saving changed pixels."));
    }
    Ok(())
}
