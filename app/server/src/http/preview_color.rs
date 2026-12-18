//! Repeat verified color facts in a preview-only MP4 colr box. GStreamer
//! can lose limited range, and Windows Edge may ignore a BT.601 matrix
//! without primaries and transfer. Leave media samples and files intact.

use axum::http::{header, HeaderMap};
use cut_media::video_color::ColorFacts;
use serde_json::Value;
use std::io::SeekFrom;
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt},
};

pub(super) fn webkit_video(headers: &HeaderMap) -> bool {
    let Some(ua) = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    cfg!(target_os = "linux")
        && headers.get("sec-fetch-dest").is_some_and(|v| v == "video")
        && ua.contains("Linux")
        && ua.contains("AppleWebKit/")
        && ua.contains("Version/")
        && ua.contains("Safari/")
        && !ua.contains("Chrome/")
        && !ua.contains("Chromium/")
        && !ua.contains("Android")
}

pub(super) fn vary(mut response: axum::response::Response) -> axum::response::Response {
    response.headers_mut().append(
        header::VARY,
        header::HeaderValue::from_static("Sec-Fetch-Dest, Sec-Fetch-Site, User-Agent"),
    );
    response
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PreviewColor {
    WebKit(u8),
    Edge601(u8),
}

pub(super) fn select(matrix: u8, headers: &HeaderMap, webkit_video: bool) -> Option<PreviewColor> {
    if webkit_video {
        return Some(PreviewColor::WebKit(matrix));
    }
    // Browser and desktop Edge both request the video from Cut's origin.
    // Fetches, downloads, the media API and audio must keep the original bytes.
    if !matches!(matrix, 5 | 6)
        || headers.get("sec-fetch-dest")? != "video"
        || headers.get("sec-fetch-site")? != "same-origin"
    {
        return None;
    }
    let ua = headers.get(header::USER_AGENT)?.to_str().ok()?;
    (ua.contains("Windows NT ") && ua.contains("Chrome/") && ua.contains("Edg/"))
        .then_some(PreviewColor::Edge601(matrix))
}

impl PreviewColor {
    fn matrix(self) -> u8 {
        match self {
            Self::WebKit(m) | Self::Edge601(m) => m,
        }
    }

    fn fill_defaults(self) -> bool {
        matches!(self, Self::WebKit(1) | Self::Edge601(5 | 6))
    }
}

/// Use ffprobe's resolved stream facts, not an independent SPS parse.
/// Only the matrix-only, limited-range 8-bit case. A second video track,
/// full range, untagged sources, HDR and attached pictures stay as supplied.
pub(super) fn limited_matrix(raw: &Value) -> Option<u8> {
    let mut tracks = raw["streams"]
        .as_array()?
        .iter()
        .filter(|s| s["codec_type"] == "video");
    let video = tracks.next()?;
    let facts = ColorFacts::from_stream(video);
    if tracks.next().is_some()
        || video["codec_name"] != "h264"
        || video["disposition"]["attached_pic"] == 1
        || facts.range.as_deref() != Some("tv")
        || facts.pix_fmt.as_deref() != Some("yuv420p")
        || facts.transfer.is_some()
        || facts.primaries.is_some()
    {
        return None;
    }
    match facts.matrix.as_deref()? {
        "bt709" => Some(1),
        "bt470bg" => Some(5),
        "smpte170m" => Some(6),
        _ => None,
    }
}

// One bounded trailer per active stream. Skip fast-start, fragmented,
// extended-size and unfamiliar layouts. Never search inside sample bytes.
const MAX_MOOV: u64 = 256 * 1024;
const COLR: [u8; 19] = *b"\x00\x00\x00\x13colrnclx\x00\x02\x00\x02\x00\x00\x00";

fn color_box(mode: PreviewColor) -> [u8; 19] {
    let mut color = COLR;
    color[17] = mode.matrix();
    // Match the proxy's SDR defaults while keeping the declared matrix.
    if mode.fill_defaults() {
        color[13] = 1; // BT.709 primaries
        color[15] = 1; // BT.709 transfer
    }
    color
}

pub(super) async fn trailer(
    file: &mut File,
    len: u64,
    mode: PreviewColor,
) -> Option<(u64, Vec<u8>)> {
    let mut offset = 0;
    for kind in [b"ftyp", b"free", b"mdat", b"moov"] {
        let mut header = [0; 8];
        file.seek(SeekFrom::Start(offset)).await.ok()?;
        file.read_exact(&mut header).await.ok()?;
        let size = u64::from(u32::from_be_bytes(header[..4].try_into().ok()?));
        if kind == b"free" && &header[4..] == b"mdat" {
            continue;
        }
        if size < 8 || &header[4..] != kind || size > len.checked_sub(offset)? {
            return None;
        }
        if kind == b"moov" {
            if size > MAX_MOOV || offset + size != len {
                return None;
            }
            let mut trailer = vec![0; size as usize];
            trailer[..8].copy_from_slice(&header);
            file.read_exact(&mut trailer[8..]).await.ok()?;
            add_color(&mut trailer, mode)?;
            return Some((offset + trailer.len() as u64, trailer));
        }
        offset += size;
    }
    None
}

// Only ordinary, complete child boxes. Depth is fixed by the caller.
fn box_at(data: &[u8], at: usize, end: usize) -> Option<(&[u8], usize)> {
    let size = u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize;
    if size < 8 || size > end.checked_sub(at)? {
        return None;
    }
    Some((data.get(at + 4..at + 8)?, at + size))
}

fn child(data: &[u8], mut at: usize, end: usize, name: &[u8; 4]) -> Option<(usize, usize)> {
    let mut found = None;
    while at < end {
        let (kind, next) = box_at(data, at, end)?;
        if kind == b"colr" || kind == b"mvex" {
            return None;
        }
        if kind == name {
            // The one video track can appear before or after audio. Keep
            // all audio track metadata and sample offsets byte-for-byte.
            if name == b"trak" {
                let (mdia, stop) = child(data, at + 8, next, b"mdia")?;
                let (handler, limit) = child(data, mdia + 8, stop, b"hdlr")?;
                match data.get(handler..limit)?.get(16..20)? {
                    b"vide" => {}
                    b"soun" => {
                        at = next;
                        continue;
                    }
                    _ => return None,
                }
            }
            if found.is_some() {
                return None;
            }
            found = Some((at, next));
        }
        at = next;
    }
    found
}

// Return the insertion point, or the one existing nclx field we can complete.
// Look only at direct avc1 children. Never match bytes inside codec data.
fn color_position(data: &[u8], mut at: usize, end: usize, mode: PreviewColor) -> Option<usize> {
    let mut matrix_only = COLR;
    matrix_only[17] = mode.matrix();
    let mut position = end;
    let mut config = false;
    let mut aspect = false;
    let mut bitrate = false;
    let mut ordinary = true;
    while at < end {
        let (kind, next) = box_at(data, at, end)?;
        match kind {
            b"avcC" if !config => {
                config = true;
                ordinary &= next - at >= 15 && data.get(at + 8) == Some(&1);
            }
            b"avcC" | b"mvex" => return None,
            b"colr" => {
                if !mode.fill_defaults() || position != end || data.get(at..next)? != matrix_only {
                    return None;
                }
                position = at;
            }
            b"pasp" if !aspect && next - at == 16 => aspect = true,
            b"btrt" if !bitrate && next - at == 20 => bitrate = true,
            _ => ordinary = false,
        }
        at = next;
    }
    (config && (position == end || ordinary)).then_some(position)
}

fn add_color(data: &mut Vec<u8>, mode: PreviewColor) -> Option<()> {
    let mut start = 0;
    let mut end = data.len();
    let mut sizes = vec![(start, end)];
    for name in [b"trak", b"mdia", b"minf", b"stbl", b"stsd"] {
        (start, end) = child(data, start + 8, end, name)?;
        sizes.push((start, end));
    }
    // stsd v0 with a single AVC visual sample entry (78-byte fixed part).
    if data.get(start + 8..start + 16)? != [0, 0, 0, 0, 0, 0, 0, 1] {
        return None;
    }
    let entries = start + 16;
    let limit = end;
    (start, end) = child(data, entries, limit, b"avc1")?;
    sizes.push((start, end));
    let position = color_position(data, start + 86, end, mode)?;
    if position != end {
        if start != entries || end != limit {
            return None;
        }
        data[position..position + COLR.len()].copy_from_slice(&color_box(mode));
        return Some(());
    }
    for (a, b) in sizes {
        data[a..a + 4].copy_from_slice(&((b - a + COLR.len()) as u32).to_be_bytes());
    }
    data.splice(end..end, color_box(mode));
    Some(())
}

#[cfg(test)]
#[path = "preview_color_tests.rs"]
mod tests;
