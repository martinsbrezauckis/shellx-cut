//! Exact GPU-only Region samples without writing into WGC-owned textures.

use windows::core::{Error, Result, HRESULT};
use windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
use windows::Win32::Graphics::Direct3D11::D3D11_BOX;
use windows_capture::frame::Frame;

use crate::region_geometry::NativePixelCrop;

pub(crate) fn source_box_for_frame(frame: &Frame<'_>, crop: NativePixelCrop) -> Result<D3D11_BOX> {
    if (frame.width(), frame.height()) != crop.parent_size() {
        return Err(Error::new(
            HRESULT(0x80070057_u32 as i32),
            "the WGC frame no longer matches the selected Region parent",
        ));
    }
    let (left, top, width, height) = crop.origin_and_size();
    Ok(D3D11_BOX {
        left,
        top,
        front: 0,
        right: left + width,
        bottom: top + height,
        back: 1,
    })
}

/// The encoder receives an independent crop-sized surface. Windows owns the
/// source texture and can recycle it as soon as the callback returns.
pub(crate) fn snapshot_region(
    frame: &Frame<'_>,
    crop: NativePixelCrop,
) -> Result<IDirect3DSurface> {
    let source = source_box_for_frame(frame, crop)?;
    let (width, height) = crop.output_size();
    crate::windows_wgc_surface::snapshot_box(frame, width, height, source)
}

/// Ordinary display samples use their existing top-left snapshot. A Region
/// may use this writer only when its admitted size still matches the encoder.
pub(crate) fn snapshot_for_encoder(
    frame: &Frame<'_>,
    width: u32,
    height: u32,
    crop: Option<NativePixelCrop>,
) -> Result<IDirect3DSurface> {
    match crop {
        None => crate::windows_wgc_surface::snapshot(frame, width, height),
        Some(crop) if crop.output_size() == (width, height) => snapshot_region(frame, crop),
        Some(_) => Err(Error::new(
            HRESULT(0x80070057_u32 as i32),
            "the Region size no longer matches the WGC encoder",
        )),
    }
}
