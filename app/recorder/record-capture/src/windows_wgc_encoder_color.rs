//! The colour facts of the Windows screen capture: SDR, limited range.
//!
//! Without them Media Foundation writes a file that names no matrix, and every
//! FFmpeg step reads it as BT.601, which shifts the recording's colours. The
//! matrix is BT.709, except for small H.264 pictures: see [`written_matrix`].

use crate::video_encoder::WriterCodec;
use windows::core::GUID;
use windows::Foundation::PropertyValue;
use windows::Media::MediaProperties::VideoEncodingProperties;
use windows::Win32::Media::MediaFoundation::{
    MFNominalRange_16_235, MFVideoPrimaries_BT709, MFVideoTransFunc_709,
    MFVideoTransferMatrix_BT601, MFVideoTransferMatrix_BT709, MF_MT_TRANSFER_FUNCTION,
    MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
};

/// Media Foundation's software H.264 path turns the captured RGB into YUV with
/// BT.601 up to this many lines and BT.709 above, whatever the writer declares
/// (measured; the width does not matter).
const SOFTWARE_H264_BT601_MAX_HEIGHT: u32 = 576;

/// The matrix to name for one writer. A graphics encoder converts with the
/// matrix it is told, the software path with its own choice; naming that choice
/// keeps the file true on both. Later steps convert every part to BT.709.
fn written_matrix(codec: WriterCodec, height: u32) -> i32 {
    if codec == WriterCodec::H264 && height <= SOFTWARE_H264_BT601_MAX_HEIGHT {
        MFVideoTransferMatrix_BT601.0
    } else {
        MFVideoTransferMatrix_BT709.0
    }
}

pub(crate) fn declare_sdr(
    output: &VideoEncodingProperties,
    codec: WriterCodec,
    height: u32,
) -> windows::core::Result<()> {
    let facts: [(GUID, i32); 4] = [
        (MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0),
        (MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0),
        (MF_MT_YUV_MATRIX, written_matrix(codec, height)),
        (MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0),
    ];
    let properties = output.Properties()?;
    for (key, value) in facts {
        properties.Insert(key, &PropertyValue::CreateUInt32(value as u32)?)?;
    }
    Ok(())
}
