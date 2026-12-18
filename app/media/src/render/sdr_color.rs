//! A default (SDR BT.709) export states the colour of what goes in and what
//! comes out. Without this the graph reads a clip that names no matrix, and
//! converts stills and titles, by FFmpeg's BT.601 default, and writes a file
//! that names nothing, which players then guess differently.

use std::collections::BTreeMap;

use cut_core::{ColorSpace, Project};

use crate::video_color::{
    unnamed_matrix_for_size, ColorFacts, Matrix, SDR_BT709_ARGS, TO_SDR_BT709,
};

/// The facts of an asset's picture stream, from its stored probe, and the
/// matrix to take for it when it names none.
fn facts(asset: &cut_core::Asset) -> Option<(ColorFacts, Matrix)> {
    let probe = asset.probe.as_ref()?;
    if probe.get("kind").and_then(serde_json::Value::as_str) == Some("image") {
        return None;
    }
    probe["raw"]["streams"]
        .as_array()?
        .iter()
        .find(|s| {
            s["codec_type"] == "video"
                && s["disposition"]["attached_pic"].as_i64().unwrap_or(0) == 0
        })
        .map(|s| {
            let facts = ColorFacts::from_stream(s);
            let unnamed = unnamed_matrix_for_size(facts.width, facts.height);
            (facts, unnamed)
        })
}

/// The first overlay scale converts a title's ARGB to YUVA. FFmpeg 6.1
/// defaults to BT.601 here, before the composite takes the base's BT.709 tags.
pub(super) fn overlay_scale_options(
    asset: Option<&cut_core::Asset>,
    input: Option<ColorSpace>,
    color: &cut_core::ColorConfig,
    keep_hdr: bool,
) -> &'static str {
    if keep_hdr || !color.is_default() || input.unwrap_or_default() != ColorSpace::Rec709 {
        return "";
    }
    let Some((source, _)) = asset.and_then(facts) else {
        return "";
    };
    if matches!(
        source.pix_fmt.as_deref(),
        Some("argb" | "rgba" | "bgra" | "abgr")
    ) && !matches!(
        source.transfer.as_deref(),
        Some("smpte2084" | "arib-std-b67")
    ) && matches!(source.matrix.as_deref(), None | Some("gbr" | "bt709"))
    {
        ":out_color_matrix=bt709"
    } else {
        ""
    }
}

/// Declare missing YUV color facts by picture size, convert matrices that
/// clip PREP does not handle, and end the picture in
/// declared BT.709 limited range. Other working or output spaces are left as
/// they are, and so is the opt-in GPU graph, which cannot convert in video memory.
pub(super) fn state_sdr_bt709(
    filter: &mut String,
    video_out: &mut String,
    project: &Project,
    input_idx: &BTreeMap<String, usize>,
) {
    let color = &project.settings.color;
    if color.working != ColorSpace::Rec709 || color.output != ColorSpace::Rec709 {
        return;
    }
    for (id, index) in input_idx {
        let declare = project
            .assets
            .get(id)
            .and_then(facts)
            .and_then(|(facts, unnamed)| {
                // A named BT.601 picture goes through source_prep after conform.
                // Its colorspace filter explicitly reads BT.601, so converting
                // the samples here too would apply the matrix twice.
                if matches!(facts.matrix.as_deref(), Some("smpte170m" | "bt470bg")) {
                    facts.declaration(unnamed)
                } else {
                    facts.into_sdr_bt709(unnamed)
                }
            });
        if let Some(declare) = declare {
            // Each clip chain starts by trimming its input.
            *filter = filter.replace(
                &format!("[{index}:v]trim="),
                &format!("[{index}:v]{declare},trim="),
            );
        }
    }
    if !filter.is_empty() && !filter.ends_with(['\n', ';']) {
        filter.push(';');
    }
    filter.push_str(&format!("[{video_out}]{TO_SDR_BT709}[vsdr];\n"));
    *video_out = "vsdr".to_string();
}

/// Output-stream color TAGGING flags for the final encode (`-colorspace`/
/// `-color_primaries`/`-color_trc`) so the delivered file names its OUTPUT color
/// space. The default rec709 output names BT.709 limited range: an unnamed file
/// is read as BT.601 by FFmpeg and guessed by size by players. The graph already
/// converted the PIXELS (`sdr_color`, or the per-clip `zscale`).
pub(super) fn output_color_args(color: &cut_core::ColorConfig) -> Vec<String> {
    if color.output == cut_core::ColorSpace::Rec709 {
        return SDR_BT709_ARGS.map(String::from).to_vec();
    }
    vec![
        "-colorspace".into(),
        color.output.zs_matrix().to_string(),
        "-color_primaries".into(),
        color.output.zs_primaries().to_string(),
        "-color_trc".into(),
        color.output.zs_transfer().to_string(),
    ]
}

#[test]
fn overlay_matrix_only_for_sdr_rgb_alpha_video() {
    let asset = |pix: &str, transfer: &str| {
        serde_json::from_value(serde_json::json!({
            "path": "overlay.mov", "hash": "test",
            "probe": {"kind":"video", "raw":{"streams":[
                {"codec_type":"video", "pix_fmt":pix, "color_transfer":transfer}
            ]}}
        }))
        .unwrap()
    };
    let default = cut_core::ColorConfig::default();
    let title = asset("argb", "unknown");
    let scale = |a: &cut_core::Asset, input, color: &cut_core::ColorConfig, hdr| {
        overlay_scale_options(Some(a), input, color, hdr)
    };
    assert_eq!(
        scale(&title, None, &default, false),
        ":out_color_matrix=bt709"
    );
    assert_eq!(scale(&title, None, &default, true), "");
    assert_eq!(
        scale(&title, Some(ColorSpace::Rec2020), &default, false),
        ""
    );
    for other in [
        asset("yuva420p", "bt709"),
        asset("argb", "smpte2084"),
        asset("rgba", "arib-std-b67"),
    ] {
        assert_eq!(scale(&other, None, &default, false), "");
    }
}
