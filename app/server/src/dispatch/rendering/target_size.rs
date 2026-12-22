use super::*;

pub(super) fn target_size_video_kbps(
    target_size_mb: f64,
    duration_ms: u64,
    audio_kbps_budget: u32,
) -> Result<u32, CutError> {
    if !(target_size_mb.is_finite() && target_size_mb > 0.0) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("invalid target_size_mb {target_size_mb}"),
            "target_size_mb is a positive number of megabytes (e.g. 25)",
        )
        .with_suggested_action("Pass a positive target_size_mb, such as 25, to render.final."));
    }
    let dur_sec = std::time::Duration::from_millis(duration_ms)
        .as_secs_f64()
        .max(0.1);
    let total_kbps = (target_size_mb * 8.0 * 1024.0) / dur_sec;
    let vkbps = ((total_kbps - f64::from(audio_kbps_budget)) * 0.90).floor();
    if vkbps < 50.0 {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("target_size_mb {target_size_mb} is too small for a {dur_sec:.1}s timeline"),
            format!("after {audio_kbps_budget}k audio there is < 50 kbps left for video"),
        )
        .with_suggested_action(
            "raise target_size_mb, shorten the timeline, or lower audio_bitrate",
        ));
    }
    if !vkbps.is_finite() || vkbps > f64::from(u32::MAX) {
        return Err(CutError::new(
            error_codes::INVALID_ARGS,
            format!("target_size_mb {target_size_mb} is too large for a {dur_sec:.1}s timeline"),
            format!("computed video bitrate {vkbps:.0} kbps exceeds u32::MAX"),
        )
        .with_suggested_action("lower target_size_mb or pass an explicit bitrate"));
    }
    floor_f64_to_u32(vkbps).ok_or_else(|| {
        CutError::new(
            error_codes::INVALID_ARGS,
            "target_size_mb could not be converted to video bitrate",
            format!("computed video bitrate {vkbps:.0} kbps is outside u32 range"),
        )
        .with_suggested_action(
            "Choose a smaller target_size_mb or a longer output range in render.final.",
        )
    })
}

fn floor_f64_to_u32(value: f64) -> Option<u32> {
    if !value.is_finite() || value < 0.0 || value > f64::from(u32::MAX) {
        return None;
    }
    let mut lo = 0u32;
    let mut hi = u32::MAX;
    while lo < hi {
        let span = hi - lo;
        let mid = lo + (span / 2) + (span % 2);
        if f64::from(mid) <= value {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Some(lo)
}

// VideoToolbox can substantially exceed its average-rate request at low
// bitrates. Use software only for this constraint, and report the decision.
pub(super) fn software_for_size(
    target: Option<f64>,
    encoder: &str,
) -> Option<cut_media::hwencode::SoftwareFallback> {
    (target.is_some() && encoder.ends_with("_videotoolbox")).then(|| cut_media::hwencode::SoftwareFallback {
        message: "Using software encoding to keep the export within the requested file size. This may take longer.".into(),
        detail: None,
    })
}

pub(super) fn byte_limit(mb: f64, encoder: &str) -> Option<u64> {
    // The bitrate planner has already validated the positive, finite target.
    // ProRes is fixed-rate and explicitly excluded by the format contract.
    (!encoder.contains("prores")).then_some((mb * 1_048_576.0).floor() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_size_limits_only_requested_outputs() {
        assert_eq!(byte_limit(4.0, "libx264"), Some(4_194_304));
        assert_eq!(byte_limit(0.5, "libx265"), Some(524_288));
        assert_eq!(byte_limit(4.0, "prores_ks"), None);
        for hw in ["h264_videotoolbox", "hevc_videotoolbox"] {
            assert!(software_for_size(Some(4.0), hw).is_some());
            assert!(software_for_size(None, hw).is_none());
        }
        assert!(software_for_size(Some(4.0), "h264_nvenc").is_none());
    }
}
