//! Bounded inspection of the closed H.264 MP4 written by the Linux camera.

use std::fs::File;
use std::os::unix::fs::FileExt;

use record_core::{error_codes, RecordError, Result};

const MAX_MOOV: u64 = 32 * 1024 * 1024;
const MAX_TOP_BOXES: usize = 128;
const MAX_CHILD_BOXES: usize = 1024;
const MAX_SPS: usize = 4096;

pub(super) struct Header {
    pub(super) duration_ms: u64,
    pub(super) fps_num: u32,
    pub(super) fps_den: u32,
}

fn bad(cause: impl Into<String>) -> RecordError {
    RecordError::new(
        error_codes::CAPTURE,
        "inspect Linux camera MP4 header",
        cause,
    )
    .with_action("Keep the failed capture for diagnosis and record again.")
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes.try_into().expect("checked slice"))
}

fn be64(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(bytes.try_into().expect("checked slice"))
}

fn exact_at(file: &File, offset: u64, buf: &mut [u8]) -> Result<()> {
    let mut done = 0;
    while done < buf.len() {
        let at = offset
            .checked_add(done as u64)
            .ok_or_else(|| bad("file offset overflow"))?;
        let n = file
            .read_at(&mut buf[done..], at)
            .map_err(|e| bad(format!("MP4 read failed: {e}")))?;
        if n == 0 {
            return Err(bad("MP4 ended inside a box"));
        }
        done += n;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct BoxRef<'a> {
    kind: [u8; 4],
    payload: &'a [u8],
}

fn children<'a>(mut bytes: &'a [u8], count: &mut usize) -> Result<Vec<BoxRef<'a>>> {
    let mut result = Vec::new();
    while !bytes.is_empty() {
        if *count >= MAX_CHILD_BOXES {
            return Err(bad("too many MP4 child boxes"));
        }
        *count += 1;
        if bytes.len() < 8 {
            return Err(bad("truncated MP4 child box"));
        }
        let size32 = be32(&bytes[..4]);
        let header = if size32 == 1 { 16 } else { 8 };
        if bytes.len() < header {
            return Err(bad("truncated extended MP4 box"));
        }
        let size = if size32 == 1 {
            be64(&bytes[8..16])
        } else {
            u64::from(size32)
        };
        if size < header as u64 || size > bytes.len() as u64 {
            return Err(bad("invalid MP4 child box size"));
        }
        let end = usize::try_from(size).map_err(|_| bad("MP4 box size overflow"))?;
        result.push(BoxRef {
            kind: bytes[4..8].try_into().expect("checked slice"),
            payload: &bytes[header..end],
        });
        bytes = &bytes[end..];
    }
    Ok(result)
}

fn one<'a>(boxes: &[BoxRef<'a>], kind: &[u8; 4]) -> Result<&'a [u8]> {
    let mut found = None;
    for item in boxes.iter().filter(|item| &item.kind == kind) {
        if found.replace(item.payload).is_some() {
            return Err(bad(format!(
                "duplicate {} MP4 box",
                String::from_utf8_lossy(kind)
            )));
        }
    }
    found.ok_or_else(|| bad(format!("missing {} MP4 box", String::from_utf8_lossy(kind))))
}

fn movie_duration(mvhd: &[u8]) -> Result<u64> {
    if mvhd.len() < 4 {
        return Err(bad("truncated mvhd version"));
    }
    let (time_at, duration_at, duration_bytes) = match mvhd[0] {
        0 => (12, 16, 4),
        1 => (20, 24, 8),
        _ => return Err(bad("unsupported mvhd version")),
    };
    if mvhd.len() < duration_at + duration_bytes {
        return Err(bad("truncated mvhd clock"));
    }
    let timescale = u64::from(be32(&mvhd[time_at..time_at + 4]));
    let duration = if duration_bytes == 4 {
        u64::from(be32(&mvhd[duration_at..duration_at + 4]))
    } else {
        be64(&mvhd[duration_at..duration_at + 8])
    };
    let unknown = if duration_bytes == 4 {
        u64::from(u32::MAX)
    } else {
        u64::MAX
    };
    if timescale == 0 || duration == 0 || duration == unknown {
        return Err(bad("invalid mvhd duration or timescale"));
    }
    let rounded = (u128::from(duration) * 1000 + u128::from(timescale / 2)) / u128::from(timescale);
    let ms = u64::try_from(rounded).map_err(|_| bad("MP4 duration overflow"))?;
    if ms == 0 {
        return Err(bad("MP4 duration rounds to zero"));
    }
    Ok(ms)
}

fn video_track<'a>(moov: &'a [u8], count: &mut usize) -> Result<&'a [u8]> {
    let boxes = children(moov, count)?;
    let mut video = None;
    for trak in boxes.iter().filter(|item| item.kind == *b"trak") {
        let trak_boxes = children(trak.payload, count)?;
        let mdia = one(&trak_boxes, b"mdia")?;
        let mdia_boxes = children(mdia, count)?;
        let hdlr = one(&mdia_boxes, b"hdlr")?;
        if hdlr.len() < 12 {
            return Err(bad("truncated track handler"));
        }
        if &hdlr[8..12] == b"vide" && video.replace(mdia).is_some() {
            return Err(bad("multiple video tracks"));
        }
    }
    video.ok_or_else(|| bad("video track is missing"))
}

fn sps_from_avcc(avcc: &[u8]) -> Result<&[u8]> {
    if avcc.len() < 8 || avcc[0] != 1 {
        return Err(bad("invalid avcC configuration"));
    }
    if avcc[5] & 31 != 1 {
        return Err(bad("avcC must contain exactly one SPS"));
    }
    let size = usize::from(u16::from_be_bytes([avcc[6], avcc[7]]));
    if size == 0 || size > MAX_SPS || avcc.len() < 8 + size + 1 {
        return Err(bad("truncated or oversized avcC SPS"));
    }
    let sps = &avcc[8..8 + size];
    if sps[0] & 0x1f != 7 {
        return Err(bad("avcC SPS has the wrong NAL type"));
    }
    let mut at = 8 + size;
    let pps_count = usize::from(avcc[at]);
    if pps_count == 0 || pps_count > 32 {
        return Err(bad("invalid avcC PPS count"));
    }
    at += 1;
    for _ in 0..pps_count {
        if avcc.len() < at + 2 {
            return Err(bad("truncated avcC PPS length"));
        }
        let n = usize::from(u16::from_be_bytes([avcc[at], avcc[at + 1]]));
        at += 2;
        if n == 0 || n > MAX_SPS || avcc.len() < at + n {
            return Err(bad("truncated or oversized avcC PPS"));
        }
        if avcc[at] & 0x1f != 8 {
            return Err(bad("avcC PPS has the wrong NAL type"));
        }
        at += n;
    }
    Ok(sps)
}

fn coded_rate(mdia: &[u8], count: &mut usize) -> Result<(u32, u32)> {
    let mdia_boxes = children(mdia, count)?;
    let minf = one(&mdia_boxes, b"minf")?;
    let minf_boxes = children(minf, count)?;
    let stbl = one(&minf_boxes, b"stbl")?;
    let stbl_boxes = children(stbl, count)?;
    let stsd = one(&stbl_boxes, b"stsd")?;
    if stsd.len() < 8 || be32(&stsd[4..8]) != 1 {
        return Err(bad("video sample description must have one entry"));
    }
    let entries = children(&stsd[8..], count)?;
    if entries.len() != 1 || !matches!(&entries[0].kind, b"avc1" | b"avc3") {
        return Err(bad("video sample entry must be avc1 or avc3"));
    }
    let entry = entries[0].payload;
    if entry.len() < 78 {
        return Err(bad("truncated visual sample entry"));
    }
    let config_boxes = children(&entry[78..], count)?;
    let avcc = one(&config_boxes, b"avcC")?;
    super::sps::frame_rate(sps_from_avcc(avcc)?).map_err(|error| {
        bad(format!(
            "coded H.264 timing is unavailable: {}",
            error.cause
        ))
    })
}

pub(super) fn read(file: &File) -> Result<Header> {
    let len = file
        .metadata()
        .map_err(|e| bad(format!("MP4 metadata failed: {e}")))?
        .len();
    let mut at = 0_u64;
    let mut moov = None;
    let mut box_count = 0;
    while at < len {
        if box_count >= MAX_TOP_BOXES {
            return Err(bad("too many top-level MP4 boxes"));
        }
        box_count += 1;
        if len - at < 8 {
            return Err(bad("truncated top-level MP4 box"));
        }
        let mut header = [0_u8; 16];
        exact_at(file, at, &mut header[..8])?;
        let size32 = be32(&header[..4]);
        let head_len = if size32 == 1 { 16_u64 } else { 8_u64 };
        if size32 == 1 {
            if len - at < 16 {
                return Err(bad("truncated extended top-level MP4 box"));
            }
            exact_at(file, at + 8, &mut header[8..16])?;
        }
        let size = if size32 == 1 {
            be64(&header[8..16])
        } else {
            u64::from(size32)
        };
        if size < head_len || size > len - at {
            return Err(bad("invalid top-level MP4 box size"));
        }
        if &header[4..8] == b"moov" {
            if moov.is_some() {
                return Err(bad("duplicate moov MP4 box"));
            }
            let payload_len = size - head_len;
            if payload_len > MAX_MOOV {
                return Err(bad("moov MP4 box exceeds 32 MiB"));
            }
            let mut payload = vec![0_u8; payload_len as usize];
            exact_at(file, at + head_len, &mut payload)?;
            moov = Some(payload);
        }
        at = at
            .checked_add(size)
            .ok_or_else(|| bad("MP4 file offset overflow"))?;
    }
    let moov = moov.ok_or_else(|| bad("moov MP4 box is missing"))?;
    let mut child_count = 0;
    let boxes = children(&moov, &mut child_count)?;
    let duration_ms = movie_duration(one(&boxes, b"mvhd")?)?;
    let mdia = video_track(&moov, &mut child_count)?;
    let (fps_num, fps_den) = coded_rate(mdia, &mut child_count)?;
    if fps_num == 0 || fps_den == 0 {
        return Err(bad("invalid coded frame rate"));
    }
    Ok(Header {
        duration_ms,
        fps_num,
        fps_den,
    })
}
