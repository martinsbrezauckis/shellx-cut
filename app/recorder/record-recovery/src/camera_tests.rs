//! Bounds on the process-free camera scan: work per file and directory entries.

use std::fs;
use std::path::Path;

use crate::camera::{
    inspect_mp4_file, list_unsealed_camera_files, UnsealedCameraKind, MAX_TOP_LEVEL_BOXES,
};

fn mp4_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(&u32::try_from(8 + body.len()).unwrap().to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

/// Smallest `moov` the scanner accepts: one video `trak` with `hdlr`, `mdhd`
/// and an `stts` that counts `samples` samples.
fn video_moov(samples: u32) -> Vec<u8> {
    let mut hdlr = vec![0u8; 8];
    hdlr.extend_from_slice(b"vide");
    hdlr.extend_from_slice(&[0u8; 12]);
    let mut stts = vec![0u8; 4];
    stts.extend_from_slice(&1u32.to_be_bytes());
    stts.extend_from_slice(&samples.to_be_bytes());
    stts.extend_from_slice(&1u32.to_be_bytes());
    let stbl = mp4_box(b"stbl", &mp4_box(b"stts", &stts));
    let minf = mp4_box(b"minf", &stbl);
    let mut mdia_body = mp4_box(b"hdlr", &hdlr);
    mdia_body.extend_from_slice(&mp4_box(b"mdhd", &[0u8; 24]));
    mdia_body.extend_from_slice(&minf);
    let trak = mp4_box(b"trak", &mp4_box(b"mdia", &mdia_body));
    mp4_box(b"moov", &trak)
}

/// `ftyp`, `moov`, `free_boxes` eight-byte `free` boxes, then one whole
/// `(moof, mdat)` fragment. The file is recoverable only if the scan reaches it.
fn fragmented_after_free_boxes(free_boxes: usize) -> Vec<u8> {
    let mut bytes = mp4_box(b"ftyp", b"isom\0\0\0\0isom");
    bytes.extend_from_slice(&video_moov(0));
    for _ in 0..free_boxes {
        bytes.extend_from_slice(&mp4_box(b"free", &[]));
    }
    bytes.extend_from_slice(&mp4_box(b"moof", &[0u8; 8]));
    bytes.extend_from_slice(&mp4_box(b"mdat", &[0u8; 8]));
    bytes
}

fn scan(path: &Path) -> Option<u64> {
    let file = fs::File::open(path).unwrap();
    let len = file.metadata().unwrap().len();
    inspect_mp4_file(file, len)
}

#[test]
fn small_fragmented_fixture_is_readable_to_its_last_fragment() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.mp4");
    let bytes = fragmented_after_free_boxes(10);
    fs::write(&path, &bytes).unwrap();
    assert_eq!(scan(&path), Some(bytes.len() as u64));
}

#[test]
fn file_of_endless_tiny_boxes_is_not_scanned_to_its_end() {
    // The only whole fragment sits behind 70,000 boxes: a bounded scan stops
    // before it, so the file is not reported readable.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("many.mp4");
    fs::write(&path, fragmented_after_free_boxes(70_000)).unwrap();
    assert_eq!(scan(&path), None);
}

#[test]
fn box_bound_is_exact_at_the_last_readable_box() {
    // ftyp, moov, moof and mdat are four boxes; the rest are `free`.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edge.mp4");
    let fits = fragmented_after_free_boxes(MAX_TOP_LEVEL_BOXES - 4);
    fs::write(&path, &fits).unwrap();
    assert_eq!(scan(&path), Some(fits.len() as u64));
    fs::write(&path, fragmented_after_free_boxes(MAX_TOP_LEVEL_BOXES - 3)).unwrap();
    assert_eq!(scan(&path), None);
}

#[test]
fn unsealed_camera_file_is_listed_among_many_other_entries() {
    let capture = tempfile::tempdir().unwrap();
    let camera = capture.path().join("camera");
    fs::create_dir(&camera).unwrap();
    for index in 0..40 {
        fs::write(camera.join(format!("note-{index:02}.txt")), b"x").unwrap();
    }
    fs::write(camera.join("take.mp4"), fragmented_after_free_boxes(2)).unwrap();
    let listed = list_unsealed_camera_files(capture.path());
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "take.mp4");
    assert_eq!(listed[0].kind, UnsealedCameraKind::NotFinalized);
    assert!(listed[0].readable);
}
