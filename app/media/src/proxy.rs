//! proxy.rs — proxy generation (media-engine contract "proxy → 960×540 h264 + same audio").
//!
//! Role: build the lightweight edit proxy the UI <video> element plays AND the
//! scrub-frame source path serves. A long-GOP proxy is fine for
//! linear <video> playback but is the scrub-latency killer: a fast input-seek
//! (`-ss <pos> -i proxy`) must decode from the nearest keyframe forward, so a
//! 4 s GOP means up to 4 s of frames decoded per scrub. The proxy GOP is capped
//! at ~1 s (short-GOP, `-g 30 -keyint_min 30 -sc_threshold 0`) so a fast seek
//! lands within ≤1 s of decode — the difference between an ~8 s scrub and a
//! sub-100 ms one on supported validation media.
//!
//! Dependencies: ffmpeg.rs. Primary callers: server media.import job chain,
//! render::extract_scrub_frame (the fast scrub path).

use cut_core::{error_codes, CutError};
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
mod cuvid;

/// Proxy geometry — fixed by the current media contract (media-engine contract).
pub const PROXY_WIDTH: u32 = 960;
pub const PROXY_HEIGHT: u32 = 540;

/// Target proxy GOP length in FRAMES. At 30 fps this is
/// a ~1 s keyframe interval, so an input-side `-ss` seek decodes at most ~1 s
/// of frames before reaching the requested time. libx264's default keyint is
/// 250 frames (~4–8 s depending on source fps) — far too long for scrubbing.
///
/// DISK TRADEOFF: more keyframes imply a larger proxy, but proxies are
/// regenerable project-local cache files. The shorter interval favors
/// responsive scrubbing over minimizing this disposable cache.
pub const PROXY_GOP_FRAMES: u32 = 30;

/// Transcode `src` into `<proxies_dir>/<asset_id>.mp4`: 960×540 short-GOP h264
/// (preset fast, ~1 s keyframe interval) + passthrough-rate AAC audio. Returns
/// the proxy path. Reuses only an existing, ffprobe-valid 960×540 video proxy;
/// an interrupted or corrupt cache entry is removed and regenerated. Existing
/// long-GOP proxies are NOT regenerated (a valid existing file wins);
/// they still scrub correctly, just with more decode per seek — graceful, never
/// a crash. Re-importing the asset into a fresh project gets the short-GOP proxy.
/// Build the ffmpeg args (without global flags) that transcode `src` → the
/// 960×540 editing proxy at `out`. Shared by [`make_proxy`] and
/// [`make_proxy_with_progress`] so the encode is byte-identical either way.
fn proxy_ffmpeg_args(src: &Path, out: &Path, tone_map: &str) -> Vec<String> {
    // Scale into a 960×540 box preserving aspect, pad to EXACTLY 960×540
    // (UI <video> relies on fixed proxy geometry); audio → AAC 128k.
    // Determinism flags applied so re-import on the same source is hashable.
    let g = PROXY_GOP_FRAMES.to_string();
    let mut args: Vec<String> = vec![
        "-i".into(),
        src.display().to_string(),
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "0:a:0?".into(),
        "-vf".into(),
        // Set missing SDR metadata or tone-map HDR before resizing. A
        // nonempty chain includes a leading comma.
        format!(
            "{tm}scale={w}:{h}:force_original_aspect_ratio=decrease,\
             pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1",
            tm = tone_map
                .strip_prefix(',')
                .map(|chain| format!("{chain},"))
                .unwrap_or_default(),
            w = PROXY_WIDTH,
            h = PROXY_HEIGHT
        ),
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        "fast".into(),
        "-crf".into(),
        "23".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        // Short GOP for scrub: a fixed 30-frame keyframe interval, no
        // scene-cut keyframes (sc_threshold=0) so the interval is uniform and
        // a fast seek's decode cost is bounded regardless of content.
        "-g".into(),
        g.clone(),
        "-keyint_min".into(),
        g,
        "-sc_threshold".into(),
        "0".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "128k".into(),
    ];
    args.extend(
        crate::ffmpeg::DETERMINISM_FLAGS
            .iter()
            .map(|s| s.to_string()),
    );
    args.push(out.display().to_string());
    args
}

pub fn make_proxy(src: &Path, proxies_dir: &Path, asset_id: &str) -> Result<PathBuf, CutError> {
    make_proxy_with(src, proxies_dir, asset_id, "", |args, out| {
        crate::ffmpeg::run_ffmpeg_validated_atomic_output(args, out, validate_proxy_output)
    })
}

/// Progress-reporting [`make_proxy`]: maps the encode against `total_ms` (the
/// source duration) into `on_progress(0.0..=1.0)`. Used by the BACKGROUND proxy
/// job so the proxy transcode of a long file shows live progress instead
/// of a frozen number so encoding progress stays visible. With
/// `total_ms == 0` it runs without progress (equivalent to [`make_proxy`]).
pub fn make_proxy_with_progress(
    src: &Path,
    proxies_dir: &Path,
    asset_id: &str,
    total_ms: u64,
    on_progress: &dyn Fn(f32),
) -> Result<PathBuf, CutError> {
    make_proxy_with_progress_and_tone_map(src, proxies_dir, asset_id, total_ms, on_progress, "")
}

/// [`make_proxy_with_progress`] for a source that needs an HDR -> SDR tone map
/// (`render::source_color::hdr_to_sdr_filter`), so the preview matches the
/// export. `tone_map` empty = the ordinary proxy.
pub fn make_proxy_with_progress_and_tone_map(
    src: &Path,
    proxies_dir: &Path,
    asset_id: &str,
    total_ms: u64,
    on_progress: &dyn Fn(f32),
    tone_map: &str,
) -> Result<PathBuf, CutError> {
    make_proxy_with_progress_for(
        src,
        proxies_dir,
        asset_id,
        total_ms,
        on_progress,
        tone_map,
        None,
    )
}

/// Reuse a proxy only when the engine recorded it for this source identity.
#[allow(clippy::too_many_arguments)]
pub fn make_proxy_with_progress_and_tone_map_bound(
    src: &Path,
    proxies_dir: &Path,
    asset_id: &str,
    total_ms: u64,
    on_progress: &dyn Fn(f32),
    tone_map: &str,
    binding: &str,
) -> Result<PathBuf, CutError> {
    make_proxy_with_progress_for(
        src,
        proxies_dir,
        asset_id,
        total_ms,
        on_progress,
        tone_map,
        Some(binding),
    )
}

#[allow(clippy::too_many_arguments)]
fn make_proxy_with_progress_for(
    src: &Path,
    proxies_dir: &Path,
    asset_id: &str,
    total_ms: u64,
    on_progress: &dyn Fn(f32),
    tone_map: &str,
    binding: Option<&str>,
) -> Result<PathBuf, CutError> {
    let out = proxies_dir.join(format!("{asset_id}.mp4"));
    require_live_output_dir(proxies_dir)?;
    if crate::render::plain_internal_file_exists(&out)? && reusable_proxy_for(&out, binding) {
        on_progress(1.0);
        return Ok(out);
    }
    make_proxy_with_binding(
        src,
        proxies_dir,
        asset_id,
        tone_map,
        binding,
        |args, out| {
            if total_ms > 0 {
                let software = |progress: &dyn Fn(f32)| {
                    crate::ffmpeg::run_ffmpeg_with_progress_validated_atomic_output(
                        args,
                        out,
                        total_ms,
                        progress,
                        validate_proxy_output,
                    )
                };
                #[cfg(target_os = "linux")]
                if binding.is_some() && tone_map.is_empty() {
                    return cuvid::encode(src, args, out, total_ms, on_progress, software);
                }
                software(on_progress)
            } else {
                crate::ffmpeg::run_ffmpeg_validated_atomic_output(args, out, validate_proxy_output)
            }
        },
    )
}

/// The proxy cache is only reusable when it is a complete, regular 960×540
/// video. `ffprobe` rejects interrupted MP4s (including nonempty files missing
/// their `moov` atom), so they cannot silently become permanent cache hits.
fn validate_proxy_output(path: &Path) -> Result<(), CutError> {
    probe_proxy_output(path).map(drop)
}

fn probe_proxy_output(path: &Path) -> Result<crate::MediaProbe, CutError> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() {
        return Err(CutError::new(
            error_codes::FFMPEG,
            format!("The preview copy is not a regular file: {}", path.display()),
            "the preview copy is not a completed regular file",
        ).with_path_in_text(path)
        .with_suggested_action("Call project.cache_preview for this file and follow its repair step, then rebuild the preview copy.") );
    }
    let probe = crate::probe(path)?;
    if probe.kind != crate::probe::kinds::VIDEO
        || probe.width != Some(PROXY_WIDTH)
        || probe.height != Some(PROXY_HEIGHT)
    {
        return Err(CutError::new(
            error_codes::FFMPEG,
            format!("proxy output has unexpected media shape: {}", path.display()),
            format!(
                "expected a {PROXY_WIDTH}x{PROXY_HEIGHT} video proxy; ffprobe reported kind={}, width={:?}, height={:?}",
                probe.kind, probe.width, probe.height
            ),
        ).with_path_in_text(path).with_suggested_action("call project.cache_preview for this asset and follow its repair step; rebuild an owned proxy with project.cache_rebuild"));
    }
    Ok(probe)
}

/// An existing proxy is reused only when it is complete AND this engine made
/// it (its `cache_trust` record matches). A file planted under a proxy's name
/// in a received project, even a valid 960x540 video, is made again instead:
/// reusing it would record it as this engine's own and the preview would show
/// it (item 171).
fn reusable_proxy_for(out: &Path, binding: Option<&str>) -> bool {
    validate_proxy_output(out).is_ok()
        && match binding {
            Some(binding) => crate::cache_trust::trusted_bound(out, binding),
            None => crate::cache_trust::trusted(out),
        }
}

fn make_proxy_with(
    src: &Path,
    proxies_dir: &Path,
    asset_id: &str,
    tone_map: &str,
    encode: impl FnOnce(&[String], &Path) -> Result<(), CutError>,
) -> Result<PathBuf, CutError> {
    make_proxy_with_binding(src, proxies_dir, asset_id, tone_map, None, encode)
}

fn make_proxy_with_binding(
    src: &Path,
    proxies_dir: &Path,
    asset_id: &str,
    tone_map: &str,
    binding: Option<&str>,
    encode: impl FnOnce(&[String], &Path) -> Result<(), CutError>,
) -> Result<PathBuf, CutError> {
    let out = proxies_dir.join(format!("{asset_id}.mp4"));
    require_live_output_dir(proxies_dir)?;
    let existing = crate::render::plain_internal_file_exists(&out)?;
    if existing && reusable_proxy_for(&out, binding) {
        return Ok(out);
    }
    if existing {
        // This is a project-local regenerable cache file that is invalid or
        // not this engine's own. Do not let a failed encode leave it at the
        // final path for later cache lookups.
        std::fs::remove_file(&out)?;
    }
    encode(&proxy_ffmpeg_args(src, &out, tone_map), &out)?;
    // This engine made it: a later call (and a later open) may reuse it.
    match binding {
        Some(binding) => crate::cache_trust::remember_bound(&out, binding),
        None => crate::cache_trust::remember(&out),
    }
    Ok(out)
}

fn require_live_output_dir(dir: &Path) -> Result<(), CutError> {
    crate::render::require_plain_internal_dir(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cut_core::error_codes;

    fn private_proxy_dir(path: &Path) {
        std::fs::create_dir(path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }

    #[test]
    fn proxy_declares_missing_sdr_tags_before_scaling_without_converting() {
        let mut probe = serde_json::json!({"kind": "video", "raw": {"streams": [{
            "codec_type": "video", "pix_fmt": "yuv420p", "width": 1920, "height": 1080,
        }]}});
        let tags = crate::video_color::proxy_sdr_tags(&probe);
        let args = proxy_ffmpeg_args(Path::new("source"), Path::new("proxy"), &tags);
        let vf = &args[args.iter().position(|a| a == "-vf").unwrap() + 1];
        assert!(vf.starts_with(
            "setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv,scale=960:540:"
        ));
        let stream = &mut probe["raw"]["streams"][0];
        stream["width"] = 720.into();
        stream["height"] = 480.into();
        assert!(crate::video_color::proxy_sdr_tags(&probe)
            .starts_with(",setparams=colorspace=smpte170m:"));

        let stream = &mut probe["raw"]["streams"][0];
        stream["color_space"] = "bt470bg".into();
        stream["color_range"] = "tv".into();
        assert_eq!(
            crate::video_color::proxy_sdr_tags(&probe),
            ",setparams=color_primaries=bt709:color_trc=bt709"
        );
        let stream = &mut probe["raw"]["streams"][0];
        stream["color_primaries"] = "bt470bg".into();
        stream["color_transfer"] = "smpte170m".into();
        assert!(crate::video_color::proxy_sdr_tags(&probe).is_empty());
    }

    #[test]
    fn proxy_does_not_guess_color_for_other_formats() {
        for (field, value) in [
            ("color_transfer", "smpte2084"),
            ("color_transfer", "arib-std-b67"),
            ("color_space", "bt2020nc"),
            ("color_space", "unrecognized"),
            ("color_range", "pc"),
            ("pix_fmt", "yuvj420p"),
            ("pix_fmt", "rgb24"),
        ] {
            let mut probe = serde_json::json!({"kind": "video", "raw": {"streams": [{
                "codec_type": "video", "pix_fmt": "yuv420p", "width": 1920, "height": 1080,
            }]}});
            probe["raw"]["streams"][0][field] = value.into();
            assert!(
                crate::video_color::proxy_sdr_tags(&probe).is_empty(),
                "{value}"
            );
        }
    }

    #[test]
    fn late_proxy_never_recreates_a_deleted_project() {
        let root = crate::atomic_output::private_test_tempdir();
        let project = root.path().join("deleted.cutproj");
        let proxies = project.join("proxies");

        let error = make_proxy(Path::new("source.mp4"), &proxies, "a1")
            .expect_err("a late proxy must be rejected after project deletion");

        assert_eq!(error.code, cut_core::error::codes::IO);
        assert!(!project.exists(), "the deleted project must stay deleted");
    }

    #[cfg(unix)]
    #[test]
    fn linked_proxy_leaf_is_rejected_before_probe_or_encode() {
        use std::os::unix::fs::symlink;
        let root = crate::atomic_output::private_test_tempdir();
        let proxies = root.path().join("proxies");
        private_proxy_dir(&proxies);
        let unrelated = root.path().join("unrelated.mp4");
        std::fs::write(&unrelated, b"keep").unwrap();
        symlink(&unrelated, proxies.join("a1.mp4")).unwrap();
        let error = make_proxy_with(Path::new("missing.mp4"), &proxies, "a1", "", |_, _| {
            panic!("linked cache must be refused before encode")
        })
        .unwrap_err();
        assert_eq!(error.code, error_codes::IO);
        assert_eq!(std::fs::read(unrelated).unwrap(), b"keep");
    }

    #[test]
    fn invalid_cached_proxy_is_not_reused() {
        let root = crate::atomic_output::private_test_tempdir();
        let proxies = root.path().join("proxies");
        private_proxy_dir(&proxies);
        let out = proxies.join("a1.mp4");
        std::fs::write(&out, b"nonempty partial MP4 with no moov atom").unwrap();

        let returned = make_proxy_with(Path::new("source.mp4"), &proxies, "a1", "", |args, out| {
            crate::atomic_output::run_with_atomic_output(args, out, |tmp_args| {
                let tmp = Path::new(tmp_args.last().unwrap());
                assert_ne!(tmp, out, "ffmpeg must write a sibling temp file");
                assert!(
                    !out.exists(),
                    "the invalid cache entry must be removed before regeneration"
                );
                std::fs::write(tmp, b"replacement bytes").unwrap();
                Ok(())
            })
        })
        .expect("a corrupt cache must be regenerated, not reused");

        assert_eq!(returned, out);
        assert_eq!(std::fs::read(&out).unwrap(), b"replacement bytes");
        assert_eq!(std::fs::read_dir(&proxies).unwrap().count(), 1);
    }

    #[test]
    fn a_valid_proxy_this_engine_did_not_make_is_made_again() {
        let has_ffmpeg = std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_ok();
        if !has_ffmpeg {
            eprintln!("skipped: ffmpeg not found");
            return;
        }
        let root = crate::atomic_output::private_test_tempdir();
        let proxies = root.path().join("proxies");
        private_proxy_dir(&proxies);
        let out = proxies.join("a1.mp4");
        // A complete 960x540 video planted under the proxy's name.
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=960x540:rate=30:duration=1",
            ])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(&out)
            .status()
            .unwrap();
        assert!(made.success());
        assert!(
            validate_proxy_output(&out).is_ok(),
            "the planted file is a valid proxy shape"
        );
        let planted = std::fs::read(&out).unwrap();

        let encode = |args: &[String], out: &Path| {
            crate::atomic_output::run_with_atomic_output(args, out, |tmp_args| {
                std::fs::write(tmp_args.last().unwrap(), b"made by this engine").unwrap();
                Ok(())
            })
        };
        make_proxy_with(Path::new("source.mp4"), &proxies, "a1", "", encode).unwrap();
        assert_ne!(
            std::fs::read(&out).unwrap(),
            planted,
            "a planted proxy is never reused"
        );

        // A proxy this engine recorded is reused as before.
        std::fs::write(&out, &planted).unwrap();
        crate::cache_trust::remember(&out);
        make_proxy_with(Path::new("source.mp4"), &proxies, "a1", "", |_, _| {
            panic!("this engine's own valid proxy must be reused")
        })
        .unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), planted);
    }

    #[test]
    fn bound_proxy_reuses_only_the_recorded_source_and_never_relabels_failed_output() {
        let root = crate::atomic_output::private_test_tempdir();
        let proxies = root.path().join("proxies");
        private_proxy_dir(&proxies);
        let out = proxies.join("a1.mp4");
        let made = std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=960x540:r=12",
                "-t",
                "1",
                "-c:v",
                "libx264",
                "-threads",
                "1",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&out)
            .status()
            .unwrap();
        assert!(made.success());
        assert!(validate_proxy_output(&out).is_ok());
        let bytes = std::fs::read(&out).unwrap();
        let first = "proxy\na1\nsource-v1";
        let second = "proxy\na1\nsource-v2";
        crate::cache_trust::remember_bound(&out, first);
        let reused = make_proxy_with_progress_and_tone_map_bound(
            Path::new("missing.mp4"),
            &proxies,
            "a1",
            1_000,
            &|_| {},
            "",
            first,
        )
        .unwrap();
        assert_eq!(reused, out);
        assert_eq!(std::fs::read(&out).unwrap(), bytes);

        let error = make_proxy_with_progress_and_tone_map_bound(
            Path::new("missing.mp4"),
            &proxies,
            "a1",
            1_000,
            &|_| {},
            "",
            second,
        )
        .expect_err("a different source must force generation, which fails for a missing source");
        assert!(!error.message.is_empty());
        assert!(
            !out.exists(),
            "failed regeneration cannot leave a stale final proxy"
        );
        assert!(!crate::cache_trust::trusted_bound(&out, second));
    }

    #[test]
    fn simulated_sigsegv_never_leaves_a_final_proxy() {
        let root = crate::atomic_output::private_test_tempdir();
        let proxies = root.path().join("proxies");
        private_proxy_dir(&proxies);
        let out = proxies.join("a1.mp4");

        let error = make_proxy_with(Path::new("source.mp4"), &proxies, "a1", "", |args, out| {
            crate::atomic_output::run_with_atomic_output(args, out, |tmp_args| {
                std::fs::write(tmp_args.last().unwrap(), b"partial bytes").unwrap();
                Err(CutError::new(
                    error_codes::FFMPEG,
                    "ffmpeg exited with signal: 11 (SIGSEGV)",
                    "simulated child crash after writing a partial proxy",
                ))
            })
        })
        .expect_err("a crashed ffmpeg child must fail the proxy job");

        assert_eq!(error.code, error_codes::FFMPEG);
        assert!(
            !out.exists(),
            "a crashed proxy encode must leave source fallback with no final cache file"
        );
        assert_eq!(std::fs::read_dir(&proxies).unwrap().count(), 0);
    }
}
