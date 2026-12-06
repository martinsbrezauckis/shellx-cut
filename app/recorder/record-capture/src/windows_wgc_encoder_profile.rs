//! WGC Media Foundation input and output descriptor cadence.

use crate::source_preview_bitmap::SourcePreviewPixelFormat;
use crate::video_encoder::WriterCodec;
use windows::Media::Core::VideoStreamDescriptor;
use windows::Media::MediaProperties::{
    MediaEncodingProfile, MediaEncodingSubtypes, VideoEncodingProperties, VideoEncodingQuality,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM};
use windows_capture::settings::ColorFormat;

/// The pixel order of every recording capture, in the three spellings its
/// users need. All three must name the same order, and it must be the order
/// [`input_descriptor`] declares: a software encoder reads the captured bytes
/// as declared, so any other order exchanges red and blue.
pub(crate) const CAPTURE_COLOR_FORMAT: ColorFormat = ColorFormat::Bgra8;
pub(crate) const CAPTURE_TEXTURE_FORMAT: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
pub(crate) const CAPTURE_PREVIEW_FORMAT: SourcePreviewPixelFormat = SourcePreviewPixelFormat::Bgra;

fn set_cadence(properties: &VideoEncodingProperties, fps: u32) -> windows::core::Result<()> {
    properties.FrameRate()?.SetNumerator(fps)?;
    properties.FrameRate()?.SetDenominator(1)
}

/// The uncompressed BGRA input, identical for every output codec.
pub(crate) fn input_descriptor(
    width: u32,
    height: u32,
    fps: u32,
) -> windows::core::Result<VideoStreamDescriptor> {
    let input = VideoEncodingProperties::CreateUncompressed(
        &MediaEncodingSubtypes::Bgra8()?,
        width,
        height,
    )?;
    // Both sides must describe the same requested timebase. Setting only
    // the output rate lets the implicit input rate drive transcoding.
    set_cadence(&input, fps)?;
    VideoStreamDescriptor::Create(&input)
}

/// The video-only MP4 output for one codec.
pub(crate) fn output_profile(
    width: u32,
    height: u32,
    fps: u32,
    codec: WriterCodec,
) -> windows::core::Result<MediaEncodingProfile> {
    let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD1080p)?;
    profile.SetAudio(None)?;
    let output = profile.Video()?;
    output.SetSubtype(&match codec {
        WriterCodec::Hevc => MediaEncodingSubtypes::Hevc()?,
        WriterCodec::H264 => MediaEncodingSubtypes::H264()?,
    })?;
    output.SetWidth(width)?;
    output.SetHeight(height)?;
    output.SetBitrate(15_000_000)?;
    set_cadence(&output, fps)?;
    crate::windows_wgc_encoder_color::declare_sdr(&output, codec, height)?;
    Ok(profile)
}
