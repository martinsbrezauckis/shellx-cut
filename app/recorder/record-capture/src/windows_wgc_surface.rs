//! Immutable GPU sample snapshots for the Windows encoder.

use windows::core::Interface;
use windows::Graphics::DirectX::Direct3D11::IDirect3DSurface;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, D3D11_BIND_RENDER_TARGET, D3D11_BOX, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11SurfaceFromDXGISurface, IDirect3DDxgiInterfaceAccess,
};
use windows_capture::frame::Frame;

pub(crate) fn snapshot(
    frame: &Frame<'_>,
    width: u32,
    height: u32,
) -> windows::core::Result<IDirect3DSurface> {
    let source = D3D11_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: width.min(frame.width()),
        bottom: height.min(frame.height()),
        back: 1,
    };
    snapshot_box(frame, width, height, source)
}

pub(crate) fn snapshot_box(
    frame: &Frame<'_>,
    width: u32,
    height: u32,
    source: D3D11_BOX,
) -> windows::core::Result<IDirect3DSurface> {
    let copied_width = source.right - source.left;
    let copied_height = source.bottom - source.top;
    let mut desc = *frame.desc();
    desc.Width = width;
    desc.Height = height;
    desc.MipLevels = 1;
    desc.ArraySize = 1;
    desc.CPUAccessFlags = 0;
    desc.MiscFlags = 0;
    desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
    let mut texture = None;
    // SAFETY: both callers select a contained box no larger than this separate
    // texture. No queued sample aliases the WGC source or a later sample.
    unsafe {
        frame
            .device()
            .CreateTexture2D(&desc, None, Some(&mut texture))?;
        let texture = texture.ok_or_else(windows::core::Error::empty)?;
        // Preserve the previous encoder's padding when a selected window
        // shrinks below its initially admitted geometry. Pixels outside the
        // current frame are opaque black, never uninitialized GPU memory.
        if width > copied_width || height > copied_height {
            let mut view = None;
            frame
                .device()
                .CreateRenderTargetView(&texture, None, Some(&mut view))?;
            let view = view.ok_or_else(windows::core::Error::empty)?;
            frame
                .device_context()
                .ClearRenderTargetView(&view, &[0.0, 0.0, 0.0, 1.0]);
        }
        frame.device_context().CopySubresourceRegion(
            &texture,
            0,
            0,
            0,
            0,
            frame.as_raw_texture(),
            0,
            Some(&source),
        );
        // Submit the producer copy before handing the immutable surface to
        // MediaStreamSource's consumer context, as the previous encoder did.
        frame.device_context().Flush();
        let dxgi: IDXGISurface = texture.cast()?;
        CreateDirect3D11SurfaceFromDXGISurface(&dxgi)?.cast()
    }
}

/// Retain pixels independently before Media Foundation receives the original.
/// Another COM reference alone does not establish exclusive resource ownership.
pub(crate) fn retained_copy(surface: &IDirect3DSurface) -> windows::core::Result<IDirect3DSurface> {
    let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
    // SAFETY: both resources belong to the source texture's own D3D device.
    // The copy is submitted before either surface is offered to the consumer.
    unsafe {
        let source: ID3D11Texture2D = access.GetInterface()?;
        let device = source.GetDevice()?;
        let context = device.GetImmediateContext()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        source.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.CPUAccessFlags = 0;
        desc.MiscFlags = 0;
        desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
        let mut retained = None;
        device.CreateTexture2D(&desc, None, Some(&mut retained))?;
        let retained = retained.ok_or_else(windows::core::Error::empty)?;
        context.CopyResource(&retained, &source);
        context.Flush();
        let dxgi: IDXGISurface = retained.cast()?;
        CreateDirect3D11SurfaceFromDXGISurface(&dxgi)?.cast()
    }
}
