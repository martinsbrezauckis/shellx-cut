//! Names and input limits shared by camera Stop and interrupted-take recovery.

/// A take may contribute at most this many complete camera files to one clip.
pub const MAX_CAMERA_RUNS: usize = 16;
/// One run is bounded before any copy or media tool reads it.
pub const MAX_CAMERA_RUN_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// Bound the cumulative input read by a single camera join.
pub const MAX_CAMERA_TOTAL_BYTES: u64 = 64 * 1024 * 1024 * 1024;

/// A run listed from the published camera folder or the private macOS stage.
/// Other relative paths and legacy loose camera names are not run-family input.
pub fn camera_run_leaf(name: &str) -> Option<&str> {
    let leaf = name.strip_prefix(".camera-staging/").unwrap_or(name);
    camera_run_index(leaf).map(|_| leaf)
}

/// Recognize the native camera artifact's exact run-file names.
///
/// Run zero keeps the published one-file name. Later files append a fixed-width
/// decimal index to that same stem. Both native camera writers already use a
/// 32-character lowercase hexadecimal artifact hash after `camera_`.
pub fn camera_run_index(name: &str) -> Option<(&str, usize)> {
    let stem = name.get(..39)?;
    let hash = stem.strip_prefix("camera_")?;
    if hash.len() != 32
        || !hash
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return None;
    }
    let tail = name.get(39..)?;
    if tail == ".mp4" {
        return Some((stem, 0));
    }
    let digits = tail.strip_prefix("_run_")?.strip_suffix(".mp4")?;
    if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let index = digits.parse::<usize>().ok()?;
    (index > 0 && index < MAX_CAMERA_RUNS).then_some((stem, index))
}
