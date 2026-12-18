//! Assemble extracted timeline frames into a single JPEG contact sheet.

use crate::ffmpeg;
use cut_core::CutError;
use std::path::Path;

/// Tile the engine-owned `f000.jpg`, `f001.jpg`, … sequence in a scratch directory.
/// The caller reserves the output file and publishes it after assembly succeeds.
pub fn assemble(
    scratch_dir: &Path,
    cols: usize,
    rows: usize,
    tw: u32,
    th: u32,
    out_path: &Path,
) -> Result<(), CutError> {
    let pattern = Path::new(&ffmpeg::escape_image2_pattern_dir(scratch_dir)).join("f%03d.jpg");
    let vf = format!(
        "scale={tw}:{th}:force_original_aspect_ratio=decrease,\
         pad={tw}:{th}:-1:-1:color=black,tile={cols}x{rows}:padding=4:color=black"
    );
    ffmpeg::run_ffmpeg_image_sequence(&[
        "-y".into(),
        "-framerate".into(),
        "1".into(),
        "-pattern_type".into(),
        "sequence".into(),
        "-i".into(),
        pattern.to_string_lossy().into_owned(),
        "-vf".into(),
        vf,
        "-frames:v".into(),
        "1".into(),
        "-update".into(),
        "1".into(),
        out_path.to_string_lossy().into_owned(),
    ])
}
