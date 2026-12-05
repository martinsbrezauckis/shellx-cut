//! Measured dimensions of a completed macOS recording file.

use std::process::{Command, Output};
use std::time::Duration;

use cut_media::ffmpeg::{run_owned_command, OwnedProcessControl};

pub(super) fn probe_dims(path: &str, ffprobe: &str) -> Option<(u32, u32)> {
    probe_dims_with_budget(path, ffprobe, Duration::from_secs(15))
}

fn probe_dims_with_budget(path: &str, ffprobe: &str, budget: Duration) -> Option<(u32, u32)> {
    let mut command = Command::new(ffprobe);
    command.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height",
        "-of",
        "csv=p=0:s=,",
    ]);
    cut_media::ffmpeg::push_ffprobe_literal_input(&mut command, std::path::Path::new(path));
    let control = OwnedProcessControl::bounded(budget, || false);
    let output = run_owned_command(&mut command, &control, "measure recorded video").ok()?;
    parse_probe_dims(&output)
}

fn parse_probe_dims(output: &Output) -> Option<(u32, u32)> {
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.contains('\n') || line.contains('\r') {
        return None;
    }
    let mut values = line.split(',');
    let width = values.next()?.parse().ok()?;
    let height = values.next()?.parse().ok()?;
    (width > 0 && height > 0 && values.next().is_none()).then_some((width, height))
}
