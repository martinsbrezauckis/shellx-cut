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

/// Bring every YUV clip into BT.709 at its input (naming what it does not name,
/// by picture size, and converting other matrices there), and end the picture in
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
            .and_then(|(facts, unnamed)| facts.into_sdr_bt709(unnamed));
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
