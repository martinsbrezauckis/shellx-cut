use std::fs;
use std::io::{Cursor, Read, Seek, SeekFrom};

use tempfile::tempdir;

use crate::sound_cut::{cut_wav_file_impl, WavCutFault};
use crate::{cut_wav_file, cut_wav_stream, PauseSpan, PauseSpans};

fn make_pcm16_wav(channels: u16, sample_rate: u32, frames: &[Vec<i16>]) -> Vec<u8> {
    let block_align = channels * 2;
    let byte_rate = sample_rate * u32::from(block_align);
    let data_size = (frames.len() * usize::from(block_align)) as u32;
    let riff_size = data_size + 36;
    let mut out = Vec::with_capacity(44 + data_size as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_size.to_le_bytes());
    for frame in frames {
        assert_eq!(frame.len(), usize::from(channels));
        for &sample in frame {
            out.extend_from_slice(&sample.to_le_bytes());
        }
    }
    out
}

#[test]
fn wav_signal_detected_checks_pcm_including_a_late_signal_and_rejects_bad_data() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("system.wav");
    let mut wav = make_pcm16_wav(2, 48_000, &[vec![0, -1]]);
    let len = 44 + 5 * 1024 * 1024;
    wav.resize(len, 0);
    wav[4..8].copy_from_slice(&((len - 8) as u32).to_le_bytes());
    wav[40..44].copy_from_slice(&((len - 44) as u32).to_le_bytes());
    fs::write(&path, &wav).unwrap();
    assert!(!crate::wav_signal_detected(&path, 33).unwrap());
    wav[len - 2..].copy_from_slice(&i16::MIN.to_le_bytes());
    fs::write(&path, &wav).unwrap();
    assert!(crate::wav_signal_detected(&path, 33).unwrap());
    fs::write(&path, &wav[..100]).unwrap();
    assert!(crate::wav_signal_detected(&path, 33).is_err());
}

fn read_pcm16_frames(bytes: &[u8]) -> (u16, u32, Vec<Vec<i16>>) {
    assert!(bytes.len() >= 44);
    assert_eq!(&bytes[0..4], b"RIFF");
    let riff_size = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    assert_eq!(riff_size as usize, bytes.len() - 8);
    assert_eq!(&bytes[8..12], b"WAVE");
    assert_eq!(&bytes[12..16], b"fmt ");
    assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 16);
    assert_eq!(u16::from_le_bytes(bytes[20..22].try_into().unwrap()), 1);
    let channels = u16::from_le_bytes(bytes[22..24].try_into().unwrap());
    let sample_rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let block_align = u16::from_le_bytes(bytes[32..34].try_into().unwrap());
    assert_eq!(block_align, channels * 2);
    assert_eq!(u16::from_le_bytes(bytes[34..36].try_into().unwrap()), 16);
    assert_eq!(&bytes[36..40], b"data");
    let data_size = u32::from_le_bytes(bytes[40..44].try_into().unwrap());
    assert_eq!(data_size as usize, bytes.len() - 44);
    let mut frames = Vec::with_capacity(data_size as usize / usize::from(block_align));
    for chunk in bytes[44..].chunks_exact(usize::from(block_align)) {
        let frame = chunk
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| i16::from_le_bytes(pair))
            .collect();
        frames.push(frame);
    }
    (channels, sample_rate, frames)
}

#[test]
fn clicks_land_on_exact_sample_before_and_after_cut_for_mono_and_stereo_rates() {
    for (channels, rate) in [(1u16, 48_000u32), (2, 44_100), (1, 16_000), (2, 96_000)] {
        // 300 ms total audio.
        let total_frames = (u64::from(rate) * 300 / 1_000) as usize;
        let pause_start_frame = (u64::from(rate) * 100 / 1_000) as usize;
        let pause_end_frame = (u64::from(rate) * 200 / 1_000) as usize;

        let mut frames = vec![vec![0i16; usize::from(channels)]; total_frames];
        // Click 1: last sample before pause [100 ms..200 ms].
        for ch in 0..usize::from(channels) {
            frames[pause_start_frame - 1][ch] = 12_345 + ch as i16;
            // Poison samples inside the pause so any leak fails the test.
            for frame in &mut frames[pause_start_frame..pause_end_frame] {
                frame[ch] = -22_222;
            }
            // Click 2: first sample right after pause.
            frames[pause_end_frame][ch] = 23_456 - ch as i16;
        }

        let wav = make_pcm16_wav(channels, rate, &frames);
        let pauses = PauseSpans::new(vec![PauseSpan::new(100, 200).unwrap()]).unwrap();
        let mut out = Vec::new();
        let summary = cut_wav_stream(Cursor::new(&wav), &mut out, &pauses).unwrap();

        assert_eq!(summary.sample_rate, rate);
        assert_eq!(summary.channels, channels);
        assert_eq!(summary.input_frames, total_frames as u64);
        assert_eq!(
            summary.removed_frames,
            (pause_end_frame - pause_start_frame) as u64
        );
        assert_eq!(
            summary.output_frames,
            (total_frames - (pause_end_frame - pause_start_frame)) as u64
        );
        assert!(!summary.clamped_past_end);

        let (out_ch, out_rate, out_frames) = read_pcm16_frames(&out);
        assert_eq!((out_ch, out_rate), (channels, rate));
        assert_eq!(out_frames.len(), summary.output_frames as usize);
        // Click 1 is at pause_start_frame - 1; Click 2 lands immediately after at pause_start_frame!
        for (ch, (&before, &after)) in out_frames[pause_start_frame - 1]
            .iter()
            .zip(&out_frames[pause_start_frame])
            .enumerate()
        {
            assert_eq!(before, 12_345 + ch as i16);
            assert_eq!(after, 23_456 - ch as i16);
        }
        assert!(out_frames
            .iter()
            .all(|frame| frame.iter().all(|&s| s != -22_222)));
    }
}

#[test]
fn streaming_multi_chunk_wav_with_multiple_pauses_and_extra_chunks_cuts_cleanly() {
    // > 256 KiB payload (> 4 * 64 KiB stream buffer) at 48 kHz stereo.
    let rate = 48_000u32;
    let channels = 2u16;
    let total_frames = 96_000usize; // 2000 ms (~384 KiB)
    let frames: Vec<Vec<i16>> = (0..total_frames)
        .map(|i| vec![(i % 30_000) as i16, -((i % 30_000) as i16)])
        .collect();
    let base_wav = make_pcm16_wav(channels, rate, &frames);

    // Splice a JUNK chunk before `data` and an odd-sized INFO chunk after `data`.
    let mut with_chunks = Vec::new();
    with_chunks.extend_from_slice(&base_wav[0..36]);
    with_chunks.extend_from_slice(b"JUNK");
    with_chunks.extend_from_slice(&6u32.to_le_bytes());
    with_chunks.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
    with_chunks.extend_from_slice(&base_wav[36..]);
    with_chunks.extend_from_slice(b"LIST");
    with_chunks.extend_from_slice(&3u32.to_le_bytes());
    with_chunks.extend_from_slice(b"abc\0");
    let new_riff = (with_chunks.len() - 8) as u32;
    with_chunks[4..8].copy_from_slice(&new_riff.to_le_bytes());

    let pauses = PauseSpans::new(vec![
        PauseSpan::new(250, 750).unwrap(),
        PauseSpan::new(1_200, 1_500).unwrap(),
    ])
    .unwrap();
    let mut out = Vec::new();
    let summary = cut_wav_stream(Cursor::new(&with_chunks), &mut out, &pauses).unwrap();
    assert_eq!(summary.input_frames, 96_000);
    assert_eq!(summary.removed_frames, 38_400); // 800 ms * 48
    assert_eq!(summary.output_frames, 57_600);

    let (_, _, out_frames) = read_pcm16_frames(&out);
    assert_eq!(out_frames.len(), 57_600);
    // Boundary 1: frame 11_999 (before 250ms) followed immediately by frame 36_000 (at 750ms).
    assert_eq!(out_frames[11_999], frames[11_999]);
    assert_eq!(out_frames[12_000], frames[36_000]);
    // Boundary 2: frame 57_599 (1199ms) at output 33_599, followed by frame 72_000 (1500ms).
    assert_eq!(out_frames[33_599], frames[57_599]);
    assert_eq!(out_frames[33_600], frames[72_000]);
}

#[test]
fn span_past_end_clamps_and_truncated_or_invalid_wav_returns_clear_error() {
    let wav = make_pcm16_wav(1, 16_000, &vec![vec![42]; 1_600]); // 100 ms

    // Span partially past end + span completely past end.
    let past_end = PauseSpans::new(vec![
        PauseSpan::new(80, 150).unwrap(),
        PauseSpan::new(200, 300).unwrap(),
    ])
    .unwrap();
    let mut out = Vec::new();
    let summary = cut_wav_stream(Cursor::new(&wav), &mut out, &past_end).unwrap();
    assert!(summary.clamped_past_end);
    assert_eq!(summary.output_frames, 1_280); // 80 ms kept
    let (_, _, out_frames) = read_pcm16_frames(&out);
    assert_eq!(out_frames.len(), 1_280);

    // Open pause past end clamps cleanly too.
    let open_pause = PauseSpans::with_open(vec![], Some(50)).unwrap();
    let mut out_open = Vec::new();
    let summary_open = cut_wav_stream(Cursor::new(&wav), &mut out_open, &open_pause).unwrap();
    assert_eq!(summary_open.output_frames, 800);

    // Empty 0-frame WAV works cleanly.
    let empty_wav = make_pcm16_wav(2, 48_000, &[]);
    let mut out_empty = Vec::new();
    let empty_summary = cut_wav_stream(Cursor::new(&empty_wav), &mut out_empty, &past_end).unwrap();
    assert_eq!(empty_summary.input_frames, 0);
    assert_eq!(empty_summary.output_frames, 0);

    // Truncated files never panic and always return clear errors.
    for truncated_len in [0usize, 8, 20, 40, wav.len() - 1] {
        let mut sink = Vec::new();
        let err = cut_wav_stream(
            Cursor::new(&wav[..truncated_len]),
            &mut sink,
            &PauseSpans::empty(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("truncated"), "{err}");
    }
    // Unaligned stereo data chunk size (5 bytes for 4-byte frame).
    let mut unaligned = make_pcm16_wav(2, 48_000, &[vec![1, 2], vec![3, 4]]);
    unaligned[40..44].copy_from_slice(&5u32.to_le_bytes());
    let err = cut_wav_stream(
        Cursor::new(&unaligned),
        &mut Vec::new(),
        &PauseSpans::empty(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("frame-aligned"), "{err}");
}

#[test]
fn cut_wav_file_writes_atomically_and_refuses_links() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("mic.wav");
    let output = dir.path().join("mic.cut.wav");
    let wav = make_pcm16_wav(1, 16_000, &vec![vec![7]; 3_200]); // 200 ms
    fs::write(&input, &wav).unwrap();

    let pauses = PauseSpans::new(vec![PauseSpan::new(50, 150).unwrap()]).unwrap();
    let summary = cut_wav_file(&input, &output, &pauses).unwrap();
    assert_eq!(summary.output_frames, 1_600);
    assert_eq!(fs::read(&input).unwrap(), wav);

    let (_, _, out_frames) = read_pcm16_frames(&fs::read(&output).unwrap());
    assert_eq!(out_frames.len(), 1_600);

    let hard_link = dir.path().join("hardlink.wav");
    fs::hard_link(&input, &hard_link).unwrap();
    let hard_err = cut_wav_file(&hard_link, &dir.path().join("hard-out.wav"), &pauses)
        .unwrap_err()
        .to_string();
    assert!(hard_err.contains("link"), "{hard_err}");
    // Checking the opened handle directly also refuses the hard link.
    assert!(crate::sound_cut::open_input_nofollow(&hard_link).is_err());

    #[cfg(unix)]
    {
        let link = dir.path().join("link.wav");
        std::os::unix::fs::symlink(&input, &link).unwrap();
        assert!(cut_wav_file(&link, &dir.path().join("other.wav"), &pauses).is_err());
        assert!(cut_wav_file(&input, &link, &pauses).is_err());
        assert!(crate::sound_cut::open_input_nofollow(&link).is_err());
    }

    #[cfg(windows)]
    {
        // Junction on input directory is refused even without symlink privilege.
        let junc_dir = dir.path().join("junc");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junc_dir)
            .arg(dir.path())
            .output();
        if let Ok(out) = made {
            if out.status.success() {
                assert!(cut_wav_file(&input, &junc_dir.join("out-via-junc.wav"), &pauses).is_err());
            }
        }
        // Symlink file (when Developer Mode / privilege is enabled) is refused by open_input_nofollow.
        let link = dir.path().join("link.wav");
        match std::os::windows::fs::symlink_file(&input, &link) {
            Ok(()) => {
                assert!(cut_wav_file(&link, &dir.path().join("other.wav"), &pauses).is_err());
                assert!(cut_wav_file(&input, &link, &pauses).is_err());
                assert!(crate::sound_cut::open_input_nofollow(&link).is_err());
            }
            Err(err) if err.raw_os_error() == Some(1314) => {}
            Err(err) => panic!("unexpected symlink_file failure: {err}"),
        }
    }
}

#[test]
fn unfinished_wav_files_are_refused_while_valid_extra_chunks_pass() {
    // 1. Unfinalized hound WAV: riff_size = 0, data_size = 0, with PCM frames after byte 44.
    let mut hound_unfinalized = make_pcm16_wav(1, 16_000, &vec![vec![1_234]; 1_600]);
    hound_unfinalized[4..8].copy_from_slice(&0u32.to_le_bytes());
    hound_unfinalized[40..44].copy_from_slice(&0u32.to_le_bytes());
    let err = cut_wav_stream(
        Cursor::new(&hound_unfinalized),
        &mut Vec::new(),
        &PauseSpans::empty(),
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("unfinished"), "{err}");

    // 2. Spooled/forged header with data_size = 0 and riff_size = file_len - 8, but raw PCM after data.
    let mut zero_data_pcm_tail = make_pcm16_wav(1, 16_000, &vec![vec![1_234]; 1_600]);
    zero_data_pcm_tail[40..44].copy_from_slice(&0u32.to_le_bytes());
    let err_pcm = cut_wav_stream(
        Cursor::new(&zero_data_pcm_tail),
        &mut Vec::new(),
        &PauseSpans::empty(),
    )
    .unwrap_err()
    .to_string();
    assert!(err_pcm.contains("unfinished"), "{err_pcm}");

    // 3. macos_system_audio_spool-like WAV: RIFF and data sizes cover first 100 ms, while
    // another 50 ms of flushed PCM samples sit after data without updating header sizes.
    let mut spool_wav = make_pcm16_wav(2, 48_000, &vec![vec![77, -77]; 4_800]);
    for _ in 0..2_400 {
        spool_wav.extend_from_slice(&88i16.to_le_bytes());
        spool_wav.extend_from_slice(&(-88i16).to_le_bytes());
    }
    let err_spool = cut_wav_stream(
        Cursor::new(&spool_wav),
        &mut Vec::new(),
        &PauseSpans::empty(),
    )
    .unwrap_err()
    .to_string();
    assert!(err_spool.contains("unfinished"), "{err_spool}");

    // 4. Valid finalized WAV with multiple extra chunks after `data` still passes and cuts cleanly.
    let base = make_pcm16_wav(1, 16_000, &vec![vec![555]; 3_200]); // 200 ms
    let mut with_trailing_chunks = base.clone();
    with_trailing_chunks.extend_from_slice(b"LIST");
    with_trailing_chunks.extend_from_slice(&3u32.to_le_bytes());
    with_trailing_chunks.extend_from_slice(b"abc\0");
    with_trailing_chunks.extend_from_slice(b"JUNK");
    with_trailing_chunks.extend_from_slice(&4u32.to_le_bytes());
    with_trailing_chunks.extend_from_slice(&[9, 8, 7, 6]);
    let riff = (with_trailing_chunks.len() - 8) as u32;
    with_trailing_chunks[4..8].copy_from_slice(&riff.to_le_bytes());

    let pauses = PauseSpans::new(vec![PauseSpan::new(50, 150).unwrap()]).unwrap();
    let mut out = Vec::new();
    let summary = cut_wav_stream(Cursor::new(&with_trailing_chunks), &mut out, &pauses).unwrap();
    assert_eq!(summary.input_frames, 3_200);
    assert_eq!(summary.output_frames, 1_600);
}

#[test]
fn fractional_sample_boundaries_do_not_accumulate_rounding_drift_over_many_pauses() {
    // At 44_100 Hz, 5 ms = 220.5 samples (frame_at_ms rounds .5 half-up to 221).
    // 200 pauses of [20*i, 20*i + 5] pause 1000 ms out of 4100 ms -> recorded 3100 ms (136_710 frames).
    let rate = 44_100u32;
    let total_ms = 4_100u64;
    let total_frames = (u64::from(rate) * total_ms / 1_000) as usize;
    let mut frames: Vec<Vec<i16>> = (0..total_frames)
        .map(|i| vec![((i % 20_000) + 1) as i16])
        .collect();

    let mut spans = Vec::new();
    for i in 0..200u64 {
        let start_ms = i * 20;
        let end_ms = start_ms + 5;
        let f_start = ((u128::from(start_ms) * u128::from(rate) + 500) / 1_000) as usize;
        let f_end = ((u128::from(end_ms) * u128::from(rate) + 500) / 1_000) as usize;
        for frame in &mut frames[f_start..f_end] {
            frame[0] = -22_222;
        }
        spans.push(PauseSpan::new(start_ms, end_ms).unwrap());
    }
    let wav = make_pcm16_wav(1, rate, &frames);
    let pauses = PauseSpans::new(spans).unwrap();
    let mut out = Vec::new();
    let summary = cut_wav_stream(Cursor::new(&wav), &mut out, &pauses).unwrap();

    // Without compact-grid tracking, 200 pauses would drift by 100 frames; here drift is 0.
    let expected_frames = u64::from(rate) * pauses.compact(total_ms) / 1_000;
    assert_eq!(summary.output_frames, expected_frames);
    let (_, _, out_frames) = read_pcm16_frames(&out);
    assert_eq!(out_frames.len() as u64, expected_frames);
    assert!(
        out_frames.iter().all(|frame| frame[0] != -22_222),
        "no paused sample may ever appear in output"
    );
}

#[test]
fn wav_over_4gib_is_refused_and_header_after_cut_is_canonical() {
    // 1. Sparse input > 4 GiB RIFF limit (u32::MAX + 64 bytes) is refused cleanly.
    let dir = tempdir().unwrap();
    let big_path = dir.path().join("over-4gib.wav");
    {
        let mut f = fs::File::create(&big_path).unwrap();
        use std::io::Write;
        f.write_all(&make_pcm16_wav(2, 48_000, &[vec![1, 2]]))
            .unwrap();
        f.set_len(u64::from(u32::MAX) + 64).unwrap();
    }
    let err = cut_wav_file(&big_path, &dir.path().join("out.wav"), &PauseSpans::empty())
        .unwrap_err()
        .to_string();
    assert!(err.contains("4 GiB RIFF limit"), "{err}");

    // 2. Virtual stream whose output data_size + 36 > u32::MAX is refused cleanly.
    struct LargeDataWav {
        header: Vec<u8>,
        total_len: u64,
        pos: u64,
    }
    impl Read for LargeDataWav {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let mut n = 0;
            while n < buf.len() && self.pos < self.total_len {
                let b = if (self.pos as usize) < self.header.len() {
                    self.header[self.pos as usize]
                } else {
                    0
                };
                buf[n] = b;
                n += 1;
                self.pos += 1;
            }
            Ok(n)
        }
    }
    impl Seek for LargeDataWav {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            let next = match pos {
                SeekFrom::Start(p) => p as i128,
                SeekFrom::End(d) => self.total_len as i128 + d as i128,
                SeekFrom::Current(d) => self.pos as i128 + d as i128,
            };
            self.pos = u64::try_from(next).map_err(|_| std::io::Error::other("neg"))?;
            Ok(self.pos)
        }
    }
    let data_bytes = u32::MAX - 20; // fits in u32, aligned to 2-byte mono frame? 4_294_967_275 -> make even:
    let data_bytes = data_bytes - (data_bytes % 2);
    let mut header = make_pcm16_wav(1, 48_000, &[]);
    header[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    header[40..44].copy_from_slice(&data_bytes.to_le_bytes());
    let mut reader = LargeDataWav {
        header,
        total_len: 44 + u64::from(data_bytes),
        pos: 0,
    };
    let out_err = cut_wav_stream(&mut reader, &mut Vec::new(), &PauseSpans::empty())
        .unwrap_err()
        .to_string();
    assert!(out_err.contains("4 GiB RIFF limit"), "{out_err}");

    // 3. Extended 18-byte fmt chunk + extra chunks normalize to canonical 44-byte PCM16 header.
    let base = make_pcm16_wav(2, 48_000, &vec![vec![100, -100]; 4_800]); // 100 ms
    let mut ext_fmt = Vec::new();
    ext_fmt.extend_from_slice(&base[0..16]);
    ext_fmt.extend_from_slice(&18u32.to_le_bytes());
    ext_fmt.extend_from_slice(&base[20..36]);
    ext_fmt.extend_from_slice(&0u16.to_le_bytes());
    ext_fmt.extend_from_slice(&base[36..]);
    let riff = (ext_fmt.len() - 8) as u32;
    ext_fmt[4..8].copy_from_slice(&riff.to_le_bytes());
    let mut out = Vec::new();
    let pauses = PauseSpans::new(vec![PauseSpan::new(25, 75).unwrap()]).unwrap();
    cut_wav_stream(Cursor::new(&ext_fmt), &mut out, &pauses).unwrap();
    assert_eq!(out.len(), 44 + 2_400 * 4);
    assert_eq!(
        u32::from_le_bytes(out[4..8].try_into().unwrap()),
        36 + 2_400 * 4
    );
    assert_eq!(
        u32::from_le_bytes(out[28..32].try_into().unwrap()),
        48_000 * 4
    );
    assert_eq!(
        u32::from_le_bytes(out[40..44].try_into().unwrap()),
        2_400 * 4
    );
}

#[test]
fn cut_wav_file_failures_leave_no_temp_files_and_preserve_existing_files() {
    let dir = tempdir().unwrap();
    let input = dir.path().join("in.wav");
    let output = dir.path().join("out.wav");
    let valid = make_pcm16_wav(1, 16_000, &vec![vec![9]; 1_600]);
    fs::write(&input, &valid).unwrap();
    let pauses = PauseSpans::new(vec![PauseSpan::new(20, 40).unwrap()]).unwrap();

    let entries = || -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };

    // SyncStage failure cleans up staging file.
    assert!(cut_wav_file_impl(&input, &output, &pauses, Some(WavCutFault::SyncStage)).is_err());
    assert_eq!(entries(), vec!["in.wav"]);
    assert_eq!(fs::read(&input).unwrap(), valid);

    // Publish failure cleans up staging file when output does not exist.
    assert!(cut_wav_file_impl(&input, &output, &pauses, Some(WavCutFault::Publish)).is_err());
    assert_eq!(entries(), vec!["in.wav"]);

    // Publish failure cleans up staging file and keeps pre-existing output intact.
    fs::write(&output, b"old-output").unwrap();
    assert!(cut_wav_file_impl(&input, &output, &pauses, Some(WavCutFault::Publish)).is_err());
    assert_eq!(entries(), vec!["in.wav", "out.wav"]);
    assert_eq!(fs::read(&output).unwrap(), b"old-output");

    // Truncated input failure cleans up staging file.
    let bad = dir.path().join("bad.wav");
    fs::write(&bad, b"RIFF1234WAVE").unwrap();
    assert!(cut_wav_file(&bad, &output, &pauses).is_err());
    assert_eq!(entries(), vec!["bad.wav", "in.wav", "out.wav"]);
    assert_eq!(fs::read(&output).unwrap(), b"old-output");
}

fn with_indexed_silence(frames: u64) -> Vec<u8> {
    let mut wav = make_pcm16_wav(2, 48_000, &[vec![11, -11]]);
    let index_size = crate::WAV_GAP_INDEX_BYTES;
    let mut chunk = Vec::new();
    chunk.extend_from_slice(&crate::WAV_GAP_CHUNK);
    chunk.extend_from_slice(&index_size.to_le_bytes());
    chunk.extend_from_slice(&0_u64.to_le_bytes());
    chunk.extend_from_slice(&frames.to_le_bytes());
    chunk.resize(8 + index_size as usize, 0);
    wav.splice(36..36, chunk);
    let riff_size = wav.len() as u32 - 8;
    wav[4..8].copy_from_slice(&riff_size.to_le_bytes());
    wav
}

#[test]
fn unrelated_pause_refuses_excessive_indexed_silence_before_output() {
    struct CountBytes(usize);

    impl std::io::Write for CountBytes {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            self.0 += data.len();
            Ok(data.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let wav = with_indexed_silence(2 * 1024 * 1024);
    let unrelated = PauseSpan::new(50_000, 50_010).unwrap();
    let mut out = CountBytes(0);
    let result = cut_wav_stream(
        Cursor::new(wav),
        &mut out,
        &PauseSpans::new(vec![unrelated]).unwrap(),
    );
    assert!(
        result.is_err() && out.0 == 0,
        "An unrelated indexed gap must be refused before output, wrote {} bytes.",
        out.0
    );
}

#[test]
fn indexed_silence_retains_active_leading_frames_before_the_removed_pause() {
    let rate = 48_000;
    let pause_end = 3 * 60 * 60 * 1000 + 10;
    let wav = with_indexed_silence(pause_end * rate / 1_000);
    let mut out = Vec::new();
    let summary = cut_wav_stream(
        Cursor::new(wav),
        &mut out,
        &PauseSpans::new(vec![PauseSpan::new(10, pause_end).unwrap()]).unwrap(),
    )
    .unwrap();
    let (_, _, frames) = read_pcm16_frames(&out);
    assert_eq!(summary.output_frames, 481);
    assert!(frames[..480].iter().all(|frame| frame == &[0, 0]));
    assert_eq!(frames[480], [11, -11]);
}
