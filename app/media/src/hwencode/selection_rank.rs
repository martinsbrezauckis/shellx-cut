//! One ordered choice for automatic, feature-specific and doctor selection.
use super::FfmpegCaps;

/// Prefer acceleration, then the number of available card capabilities. A
/// complete tie keeps the first candidate in the existing search order.
pub fn best_ffmpeg<'a>(
    candidates: impl IntoIterator<Item = &'a FfmpegCaps>,
) -> Option<&'a FfmpegCaps> {
    candidates.into_iter().fold(None, |best, candidate| {
        let key = |c: &FfmpegCaps| {
            (
                c.rank(),
                [c.libass, c.zscale]
                    .into_iter()
                    .chain(c.export_caps)
                    .filter(|x| *x)
                    .count(),
            )
        };
        match best {
            Some(previous) if key(previous) >= key(candidate) => Some(previous),
            _ => Some(candidate),
        }
    })
}

impl FfmpegCaps {
    /// Short backend label from any detected encoder (nvenc|qsv|amf|videotoolbox).
    pub fn backend(&self) -> Option<String> {
        self.hw
            .h264
            .as_deref()
            .or(self.hw.hevc.as_deref())
            .or(self.hw.av1.as_deref())
            .and_then(|e| e.rsplit('_').next())
            .map(|b| b.to_string())
    }
    /// Acceleration rank used to pick the BEST candidate (higher = better):
    /// 3 = full GPU fast-track (cuda filters + nvenc), 2 = HW encode only,
    /// 1 = runnable software, 0 = not runnable. At equal hardware level,
    /// `best_ffmpeg` counts listed captions, stabilization, color, HEVC, VP9
    /// and AV1, then keeps the earlier search result. 10-bit probes do not rank.
    pub fn rank(&self) -> u8 {
        if self.cuda_filters {
            3
        } else if self.hw.any() {
            2
        } else if self.version.is_some() {
            1
        } else {
            0
        }
    }
}
