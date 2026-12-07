use std::time::{Duration, Instant};

use super::{autoedit, cursor_with_validated_clicks, smooth_cursor, EngineConfig};
use record_core::{
    ClickPositionQuality, ClickSample, CursorCorrelation, CursorSample, EventTrack, MouseButton,
};

fn reference_cursor_with_validated_clicks(events: &EventTrack, window: usize) -> Vec<CursorSample> {
    let mut cursor = smooth_cursor(&events.cursor, window);
    if cursor.is_empty() {
        return cursor;
    }
    for click in events.clicks.iter().filter(|click| {
        click.down
            && matches!(
                click.position_quality,
                ClickPositionQuality::Exact | ClickPositionQuality::Held
            )
    }) {
        let sample = CursorSample {
            t_ms: click.t_ms,
            x: click.x,
            y: click.y,
        };
        let after_equal = cursor.partition_point(|point| point.t_ms <= click.t_ms);
        if after_equal > 0 && cursor[after_equal - 1].t_ms == click.t_ms {
            cursor[after_equal - 1] = sample;
        } else {
            cursor.insert(after_equal, sample);
        }
    }
    cursor
}

fn empty_track(duration_ms: u64) -> EventTrack {
    EventTrack {
        duration_ms,
        screen_w: 1920,
        screen_h: 1080,
        monitors: Vec::new(),
        cursor: Vec::new(),
        clicks: Vec::new(),
        scrolls: Vec::new(),
        keys: Vec::new(),
        cursor_correlation: CursorCorrelation::default(),
    }
}

fn click(t_ms: u64, x: f64, y: f64, down: bool, quality: ClickPositionQuality) -> ClickSample {
    ClickSample {
        t_ms,
        x,
        y,
        button: MouseButton::Left,
        down,
        position_quality: quality,
    }
}

fn sample(t_ms: u64, x: f64, y: f64) -> CursorSample {
    CursorSample { t_ms, x, y }
}

struct Xorshift64(u64);

impl Xorshift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
}

#[test]
fn merge_equivalence_matches_reference_across_edge_cases_and_generated_inputs() {
    // 1. Empty cursor with qualifying and non-qualifying clicks.
    let mut empty = empty_track(1000);
    empty.clicks = vec![
        click(10, 1.0, 2.0, true, ClickPositionQuality::Exact),
        click(20, 3.0, 4.0, true, ClickPositionQuality::Held),
        click(30, 5.0, 6.0, false, ClickPositionQuality::Exact),
    ];
    assert_eq!(
        cursor_with_validated_clicks(&empty, 5),
        reference_cursor_with_validated_clicks(&empty, 5)
    );

    // 2. Targeted edge cases: before/inside/after, duplicate cursor timestamps
    // at start/middle/end, equal-timestamp clicks in unsorted order, mixed qualities.
    let mut targeted = empty_track(200);
    targeted.cursor = vec![
        sample(20, 10.0, 10.0),
        sample(20, 11.0, 11.0),
        sample(50, 20.0, 20.0),
        sample(50, 21.0, 21.0),
        sample(50, 22.0, 22.0),
        sample(100, 30.0, 30.0),
        sample(100, 31.0, 31.0),
    ];
    targeted.clicks = vec![
        click(150, 90.0, 90.0, true, ClickPositionQuality::Exact),
        click(5, 1.0, 1.0, true, ClickPositionQuality::Held),
        click(50, 500.0, 500.0, true, ClickPositionQuality::Exact),
        click(20, 200.0, 200.0, true, ClickPositionQuality::Exact),
        click(75, 750.0, 750.0, true, ClickPositionQuality::Held),
        click(50, 501.0, 501.0, false, ClickPositionQuality::Exact),
        click(50, 502.0, 502.0, true, ClickPositionQuality::Approximate),
        click(75, 751.0, 751.0, true, ClickPositionQuality::Exact),
        click(100, 1000.0, 1000.0, true, ClickPositionQuality::Exact),
        click(5, 2.0, 2.0, true, ClickPositionQuality::Unavailable),
        click(150, 91.0, 91.0, true, ClickPositionQuality::Held),
        click(50, 503.0, 503.0, true, ClickPositionQuality::Held),
    ];
    for window in [1, 3, 5] {
        assert_eq!(
            cursor_with_validated_clicks(&targeted, window),
            reference_cursor_with_validated_clicks(&targeted, window),
            "targeted mismatch for window={window}"
        );
    }

    // 3. Deterministic PRNG cases covering unsorted clicks, duplicate cursor
    // and click timestamps, and boundary offsets.
    let qualities = [
        ClickPositionQuality::Exact,
        ClickPositionQuality::Held,
        ClickPositionQuality::Approximate,
        ClickPositionQuality::Unavailable,
    ];
    let mut rng = Xorshift64(0x9e37_79b9_7f4a_7c15);
    for case in 0..120 {
        let cursor_len = (rng.next_u64() % 60) as usize;
        let click_len = (rng.next_u64() % 80) as usize;
        let mut t = 10u64;
        let mut cursor = Vec::with_capacity(cursor_len);
        for i in 0..cursor_len {
            if i > 0 && !rng.next_u64().is_multiple_of(4) {
                t += rng.next_u64() % 6;
            }
            cursor.push(sample(
                t,
                (rng.next_u64() % 1920) as f64,
                (rng.next_u64() % 1080) as f64,
            ));
        }
        let max_t = t + 20;
        let mut clicks = Vec::with_capacity(click_len);
        for idx in 0..click_len {
            let ct = rng.next_u64() % (max_t + 1);
            let down = !rng.next_u64().is_multiple_of(5);
            let q = qualities[(rng.next_u64() % qualities.len() as u64) as usize];
            clicks.push(click(ct, idx as f64 + 0.5, (idx * 2) as f64, down, q));
        }
        let mut ev = empty_track(max_t);
        ev.cursor = cursor;
        ev.clicks = clicks;
        let window = [1, 3, 5][case % 3];
        let actual = cursor_with_validated_clicks(&ev, window);
        let expected = reference_cursor_with_validated_clicks(&ev, window);
        assert_eq!(actual, expected, "PRNG mismatch on case {case}");
        if window == 5 {
            let plan = autoedit(&ev, &EngineConfig::default());
            assert_eq!(plan.cursor.smoothed, expected, "autoedit case {case}");
        }
    }
}

#[test]
fn scale_one_million_cursor_and_one_million_interleaved_clicks_finishes_within_bound() {
    const N: usize = 1_000_000;
    let mut events = empty_track((N as u64) * 2 + 10);
    events.cursor = (0..N)
        .map(|i| sample((i as u64) * 2, (i % 1920) as f64, (i % 1080) as f64))
        .collect();
    // 7919 is coprime to 1_000_000, producing an unsorted permutation of all odd timestamps.
    events.clicks = (0..N)
        .map(|i| {
            let slot = (i * 7919) % N;
            click(
                (slot as u64) * 2 + 1,
                (slot % 1920) as f64 + 0.25,
                (slot % 1080) as f64 + 0.25,
                true,
                ClickPositionQuality::Exact,
            )
        })
        .collect();

    let started = Instant::now();
    let plan = autoedit(&events, &EngineConfig::default());
    let elapsed = started.elapsed();
    eprintln!(
        "scale_1m_cursor_1m_clicks elapsed: {:.3}s (samples={})",
        elapsed.as_secs_f64(),
        plan.cursor.smoothed.len()
    );
    assert_eq!(plan.cursor.smoothed.len(), N * 2);
    assert!(plan
        .cursor
        .smoothed
        .windows(2)
        .all(|w| w[0].t_ms < w[1].t_ms));
    assert!(
        elapsed < Duration::from_secs(10),
        "autoedit with 1M cursor + 1M clicks took {:?} (expected < 10s)",
        elapsed
    );
}

#[test]
fn unsorted_cursor_with_validated_clicks_remains_sorted_and_bounded() {
    const N: usize = 100_000;
    let mut events = empty_track((N as u64) * 2 + 10);
    events.cursor = (0..N)
        .rev()
        .map(|i| sample((i as u64) * 2, (i % 1920) as f64, (i % 1080) as f64))
        .collect();
    events.clicks = (0..N)
        .map(|i| {
            click(
                (i as u64) * 2 + 1,
                100.0,
                200.0,
                true,
                ClickPositionQuality::Exact,
            )
        })
        .collect();

    let started = Instant::now();
    let merged = cursor_with_validated_clicks(&events, 5);
    let elapsed = started.elapsed();
    assert_eq!(merged.len(), N * 2);
    assert!(merged.windows(2).all(|w| w[0].t_ms <= w[1].t_ms));
    assert!(
        elapsed < Duration::from_secs(5),
        "unsorted cursor merge took {:?} (expected < 5s)",
        elapsed
    );
}
