use super::PreviewColor::{Edge601, WebKit};
use super::*;
use crate::{
    dispatch::dispatch,
    http::{serve_source, serve_source_stream},
    state::AppState,
};
use axum::{
    body::to_bytes,
    extract::{Path, State},
    http::StatusCode,
};
use cut_core::{Actor, Asset};
use serde_json::json;

fn headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::USER_AGENT,"Mozilla/5.0 (X11; Ubuntu; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/60.5 Safari/605.1.15".parse().unwrap());
    headers.insert("sec-fetch-dest", "video".parse().unwrap());
    headers
}

#[test]
fn only_linux_webkit_video_elements_opt_in() {
    assert_eq!(webkit_video(&headers()), cfg!(target_os = "linux"));
    for dest in ["audio", "document", "empty", "image"] {
        let mut h = headers();
        h.insert("sec-fetch-dest", dest.parse().unwrap());
        assert!(!webkit_video(&h));
    }
    for ua in [
        "Linux AppleWebKit/605 Chrome/125 Safari/605",
        "Macintosh AppleWebKit/605 Version/18 Safari/605",
        "Linux Firefox/148",
    ] {
        let mut h = headers();
        h.insert(header::USER_AGENT, ua.parse().unwrap());
        assert!(!webkit_video(&h));
    }
    assert!(!webkit_video(&HeaderMap::new()));
}

fn edge() -> HeaderMap {
    let mut h = headers();
    h.insert(header::USER_AGENT, "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/159.0.0.0 Safari/537.36 Edg/159.0.0.0".parse().unwrap());
    h.insert("sec-fetch-site", "same-origin".parse().unwrap());
    h
}

#[test]
fn edge_fills_only_missing_sdr_fields_for_same_origin_bt601_video() {
    assert_eq!(select(1, &edge(), false), None);
    assert_eq!(select(5, &headers(), false), None);
    for code in [5, 6] {
        let mode = select(code, &edge(), false).unwrap();
        assert_eq!(mode, Edge601(code));
        let full = color_box(mode);
        assert_eq!(&full[12..], &[0, 1, 0, 1, 0, code, 0]);
        let config = b"\x00\x00\x00\x0favcC\x01\x64\x00\x28\xff\xe0\x00";
        let existing = color_box(WebKit(code));
        let entry = [&config[..], &existing].concat();
        assert_eq!(
            color_position(&entry, 0, entry.len(), mode),
            Some(config.len())
        );
        for skip in [full, color_box(WebKit(11 - code)), color_box(WebKit(1))] {
            let other = [&config[..], &skip].concat();
            assert_eq!(color_position(&other, 0, other.len(), mode), None);
        }
    }
    for (name, value) in [
        ("sec-fetch-dest", "audio"),
        ("sec-fetch-dest", "empty"),
        ("sec-fetch-dest", "document"),
        ("sec-fetch-site", "cross-site"),
        ("user-agent", "Windows NT Chrome/159"),
        ("user-agent", "Linux Chrome/159 Edg/159"),
    ] {
        let mut h = edge();
        h.insert(name, value.parse().unwrap());
        assert_eq!(select(5, &h, false), None);
        h.remove(name);
        assert_eq!(select(5, &h, false), None);
    }
}

#[test]
fn only_explicit_matrix_and_limited_range() {
    let mut raw = json!({"streams":[{"codec_type":"video","codec_name":"h264","pix_fmt":"yuv420p","color_range":"tv"}]});
    assert_eq!(limited_matrix(&raw), None);
    for (name, code) in [("bt470bg", 5), ("smpte170m", 6), ("bt709", 1)] {
        raw["streams"][0]["color_space"] = name.into();
        assert_eq!(limited_matrix(&raw), Some(code));
    }
    for (key, value) in [
        ("color_range", "pc"),
        ("color_range", "unknown"),
        ("codec_name", "hevc"),
        ("color_transfer", "smpte2084"),
        ("color_transfer", "iec61966-2-1"),
        ("color_primaries", "bt2020"),
        ("color_primaries", "bt709"),
        ("pix_fmt", "yuv420p10le"),
        ("color_space", "bt2020nc"),
    ] {
        let mut skip = raw.clone();
        skip["streams"][0][key] = value.into();
        assert_eq!(limited_matrix(&skip), None);
    }
    raw["streams"]
        .as_array_mut()
        .unwrap()
        .push(json!({"codec_type":"video"}));
    assert_eq!(limited_matrix(&raw), None);
}

#[test]
fn preview_fills_only_the_missing_bt709_render_defaults() {
    use cut_media::video_color::Matrix;
    for (name, code) in [("bt709", 1), ("bt470bg", 5), ("smpte170m", 6)] {
        let raw = json!({"streams":[{
            "codec_type":"video", "codec_name":"h264", "pix_fmt":"yuv420p",
            "color_range":"tv", "color_space":name
        }]});
        let facts = ColorFacts::from_stream(&raw["streams"][0]);
        let render = facts.declaration(Matrix::Bt601);
        let preview = color_box(WebKit(limited_matrix(&raw).unwrap()));
        if name == "bt709" {
            assert_eq!(
                render.as_deref(),
                Some("setparams=color_primaries=bt709:color_trc=bt709")
            );
            assert_eq!(&preview[12..], &[0, 1, 0, 1, 0, code, 0]);
        } else {
            assert_eq!(render, None);
            assert_eq!(&preview[12..], &[0, 2, 0, 2, 0, code, 0]);
        }
    }
}

#[test]
fn only_one_complete_matrix_only_nclx_in_ordinary_avc1_is_replaceable() {
    let config = b"\x00\x00\x00\x0favcC\x01\x64\x00\x28\xff\xe0\x00";
    let mut existing = COLR;
    existing[17] = 1;
    let entry = [&config[..], &existing].concat();
    assert_eq!(
        color_position(&entry, 0, entry.len(), WebKit(1)),
        Some(config.len())
    );
    assert_eq!(color_position(&entry, 0, entry.len(), WebKit(5)), None);
    for extra in [
        &existing[..],
        &config[..],
        b"\0\0\0\x08uuid",
        b"\0\0\0\x10pasp",
    ] {
        let invalid = [&entry[..], extra].concat();
        assert_eq!(color_position(&invalid, 0, invalid.len(), WebKit(1)), None);
    }
    for len in 1..existing.len() {
        assert_eq!(
            color_position(&entry, 0, config.len() + len, WebKit(1)),
            None
        );
    }
    for (offset, value) in [(11, b'c'), (13, 1), (15, 1), (17, 6), (18, 128), (18, 1)] {
        let mut other = entry.clone();
        other[config.len() + offset] = value;
        assert_eq!(color_position(&other, 0, other.len(), WebKit(1)), None);
    }
}

#[tokio::test]
async fn preview_ranges_include_the_color_box_but_originals_stay_exact() {
    verify_ranges(false).await;
}

#[tokio::test]
async fn edge_video_ranges_keep_bt601_and_raw_reads_keep_the_file() {
    verify_ranges(true).await;
}

async fn verify_ranges(is_edge: bool) {
    let request = || if is_edge { edge() } else { headers() };
    let code = if is_edge { 5 } else { 1 };
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("clip.mp4");
    let made = std::process::Command::new(cut_media::ffmpeg::ffmpeg_bin())
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=gray:s=64x64:d=1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=d=1",
            "-map",
            "1:a",
            "-map",
            "0:v",
            "-c:a",
            "aac",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-x264-params",
            if is_edge {
                "colormatrix=bt470bg:range=tv"
            } else {
                "colormatrix=bt709:range=tv"
            },
        ])
        .arg(&path)
        .status()
        .unwrap();
    assert!(made.success());
    let original = std::fs::read(&path).unwrap();
    let state = AppState::new();
    assert!(
        dispatch(
            &state,
            "project.create",
            json!({"name":"colors","dir":root.path().join("colors.cutproj")}),
            Actor::system()
        )
        .await
        .ok
    );
    state
        .project
        .write()
        .await
        .as_mut()
        .unwrap()
        .project
        .assets
        .insert(
            "a1".into(),
            Asset {
                path: path.display().to_string(),
                hash: cut_core::hash_file(&path).unwrap(),
                full_file_digest: None,
                probe: None,
                transcript: None,
                perception: None,
                proxy: None,
                filmstrip: None,
            },
        );
    let get = |range: Option<String>| {
        let mut h = request();
        if let Some(range) = range {
            h.insert(header::RANGE, range.parse().unwrap());
        }
        serve_source_stream(state.clone(), "a1".into(), h, !is_edge)
    };
    let len = original.len() + COLR.len();
    let full = get(None).await;
    assert_eq!(full.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(full.headers()[header::CONTENT_LENGTH], len.to_string());
    let preview = to_bytes(full.into_body(), len).await.unwrap();
    let moov = original.windows(4).position(|w| w == b"moov").unwrap() - 4;
    assert_eq!(&preview[..moov], &original[..moov]);
    let audio = original.windows(4).position(|w| w == b"trak").unwrap() - 4;
    let size = u32::from_be_bytes(original[audio..audio + 4].try_into().unwrap()) as usize;
    assert!(original[audio..audio + size]
        .windows(4)
        .any(|w| w == b"soun"));
    assert_eq!(
        &preview[audio..audio + size],
        &original[audio..audio + size]
    );
    let at = preview.windows(8).position(|w| w == b"colrnclx").unwrap() - 4;
    assert_eq!(&preview[at + 12..at + 19], &[0, 1, 0, 1, 0, code, 0]);
    for (spec, a, b) in [
        ("0-7".to_owned(), 0, 7),
        (format!("{}-{}", moov - 3, moov + 9), moov - 3, moov + 9),
        (format!("{}-{}", at + 3, at + 17), at + 3, at + 17),
        ("-12".to_owned(), len - 12, len - 1),
        (format!("{}-", at + 11), at + 11, len - 1),
    ] {
        let reply = get(Some(format!("bytes={spec}"))).await;
        assert_eq!(reply.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            reply.headers()[header::CONTENT_RANGE],
            format!("bytes {a}-{b}/{len}")
        );
        assert_eq!(
            to_bytes(reply.into_body(), len).await.unwrap(),
            &preview[a..=b]
        );
    }
    let invalid = get(Some(format!("bytes={len}-"))).await;
    assert_eq!(invalid.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(
        invalid.headers()[header::CONTENT_RANGE],
        format!("bytes */{len}")
    );
    if is_edge {
        let response = serve_source(State(state.clone()), Path("a1".into()), edge()).await;
        assert!(response.headers().contains_key(header::VARY));
        assert_eq!(to_bytes(response.into_body(), len).await.unwrap(), preview);
    }
    let mut raw = request();
    raw.insert("sec-fetch-dest", "empty".parse().unwrap());
    let direct = serve_source(State(state.clone()), Path("a1".into()), raw).await;
    assert_eq!(to_bytes(direct.into_body(), len).await.unwrap(), original);
    assert_eq!(std::fs::read(&path).unwrap(), original);

    // Same-length replacement must reproduce the entire first response,
    // including the audio track, offsets, enclosing sizes and video samples.
    let mut matrix_only = preview.to_vec();
    matrix_only[at + 13] = 2;
    matrix_only[at + 15] = 2;
    let matrix_file = root.path().join("matrix.mp4");
    std::fs::write(&matrix_file, &matrix_only).unwrap();
    {
        let mut project = state.project.write().await;
        let assets = &mut project.as_mut().unwrap().project.assets;
        let mut asset = assets["a1"].clone();
        asset.path = matrix_file.display().to_string();
        asset.hash = cut_core::hash_file(&matrix_file).unwrap();
        assets.insert("a2".into(), asset);
    }
    for (spec, a, b) in [
        ("0-".to_owned(), 0, len - 1),
        (format!("{}-{}", moov - 3, at + 14), moov - 3, at + 14),
        (format!("-{}", len - at - 15), at + 15, len - 1),
    ] {
        let mut h = request();
        h.insert(header::RANGE, format!("bytes={spec}").parse().unwrap());
        let reply = serve_source_stream(state.clone(), "a2".into(), h, !is_edge).await;
        assert_eq!(reply.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            reply.headers()[header::CONTENT_RANGE],
            format!("bytes {a}-{b}/{len}")
        );
        assert_eq!(
            to_bytes(reply.into_body(), len).await.unwrap(),
            &preview[a..=b]
        );
    }
    let direct = serve_source(State(state), Path("a2".into()), headers()).await;
    assert_eq!(
        to_bytes(direct.into_body(), len).await.unwrap(),
        matrix_only
    );
    assert_eq!(std::fs::read(matrix_file).unwrap(), matrix_only);

    // Re-entering with complete tags, fast start or truncation must opt out.
    let mdat = original.windows(4).position(|w| w == b"mdat").unwrap() - 4;
    let fast_start = [&original[..mdat], &original[moov..], &original[mdat..moov]].concat();
    for skip in [
        &preview[..],
        &fast_start[..],
        &original[..original.len() - 1],
    ] {
        let file = root.path().join("control.mp4");
        std::fs::write(&file, skip).unwrap();
        assert!(trailer(
            &mut File::open(file).await.unwrap(),
            skip.len() as u64,
            if is_edge { Edge601(code) } else { WebKit(code) }
        )
        .await
        .is_none());
    }
}
