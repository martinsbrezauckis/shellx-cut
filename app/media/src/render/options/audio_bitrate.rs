/// Parse a human bitrate string into kbps. Accepts `"12M"` (12 Mbps → 12000
/// kbps), `"12000k"` (12000 kbps), `"0.5M"` (500 kbps), or a bare number
/// (kbps). Returns None for unparseable / out-of-sane-range (<50 kbps or
/// >500 Mbps) values — the verb turns that into an actionable error before any
/// > encode. Rate-targeted publishing (render.final `bitrate`) needs kbps; this
/// > is the single place the unit grammar lives so the UI and agents agree.
pub fn parse_bitrate_kbps(s: &str) -> Option<u32> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let (num, mult) = if let Some(p) = t.strip_suffix(['M', 'm']) {
        (p, 1000.0) // Mbps → kbps
    } else if let Some(p) = t.strip_suffix(['k', 'K']) {
        (p, 1.0)
    } else {
        (t, 1.0)
    };
    let v: f64 = num.trim().parse().ok()?;
    if !v.is_finite() || v <= 0.0 {
        return None;
    }
    let kbps = (v * mult).round() as i64;
    if !(50..=500_000).contains(&kbps) {
        return None;
    }
    u32::try_from(kbps).ok()
}

/// Read the bitrate FFmpeg will encode from the resolved audio arguments.
/// Use the last `-b:a` when an argument list contains more than one.
pub fn encoded_audio_bitrate_kbps(audio_args: &[String]) -> Option<u32> {
    audio_args
        .windows(2)
        .rev()
        .find(|pair| pair[0] == "-b:a")
        .and_then(|pair| parse_bitrate_kbps(&pair[1]))
}

/// Override the audio bitrate (`-b:a`) in a codec's audio args — platform specs
/// want a specific AAC rate (YouTube 384k, social 192k). Rewrites an existing
/// `-b:a` value in place; leaves lossless codecs (PCM/wav/prores, which carry
/// no `-b:a`) untouched. `kbps` is the target audio bitrate.
pub fn set_audio_bitrate(audio_args: Vec<String>, kbps: u32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < audio_args.len() {
        if audio_args[i] == "-b:a" && i + 1 < audio_args.len() {
            out.push("-b:a".into());
            out.push(format!("{kbps}k"));
            i += 2;
            continue;
        }
        out.push(audio_args[i].clone());
        i += 1;
    }
    out
}
