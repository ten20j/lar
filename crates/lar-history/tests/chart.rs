//! Tests of the chart rules (Phase 3 plan sections 5.8 and 7, card CH).
use jiff::Timestamp;
use lar_history::chart::{Source, numeric, pick_source, timeline};
use lar_history::{Bucket, ChartData, Segment};

fn t(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn ms(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(ms).unwrap()
}

const H: i64 = 3_600_000;

fn buckets(d: ChartData) -> Vec<Bucket> {
    match d {
        ChartData::Buckets { buckets, .. } => buckets,
        other => panic!("not buckets: {other:?}"),
    }
}

#[test]
fn pick_source_rules() {
    let raw_since = Some(t("2026-11-01T00:00:00Z"));
    let s = t("2026-11-07T00:00:00Z");
    let day = t("2026-11-08T00:00:00Z");
    assert_eq!(pick_source(s, day, raw_since, true), Source::Raw);
    let (early_s, early_e) = (t("2026-10-31T12:00:00Z"), t("2026-11-01T12:00:00Z"));
    assert_eq!(
        pick_source(early_s, early_e, raw_since, true),
        Source::Hourly
    );
    assert_eq!(pick_source(early_s, early_e, raw_since, false), Source::Raw);
    let long_start = t("2026-11-01T00:00:00Z");
    let long_end = t("2026-11-09T00:00:00Z");
    assert_eq!(
        pick_source(long_start, long_end, raw_since, true),
        Source::Hourly
    );
    assert_eq!(
        pick_source(long_start, long_end, raw_since, false),
        Source::Raw
    );
    assert_eq!(pick_source(s, day, None, true), Source::Hourly);
    // Exactly 7 days is still raw.
    assert_eq!(
        pick_source(long_start, t("2026-11-08T00:00:00Z"), raw_since, true),
        Source::Raw
    );
}

#[test]
fn few_samples_are_points_unchanged() {
    let samples: Vec<_> = (0..10).map(|i| (ms(i * 1000), Some(i as f64))).collect();
    let d = numeric("°C", &samples, ms(0), ms(H), ms(H), 800);
    assert_eq!(
        d,
        ChartData::Points {
            unit: "°C".into(),
            points: samples
        }
    );
}

#[test]
fn only_gaps_is_empty() {
    let samples = vec![(ms(0), None), (ms(1000), None)];
    assert_eq!(
        numeric("x", &samples, ms(0), ms(H), ms(H), 800),
        ChartData::Empty
    );
    assert_eq!(numeric("x", &[], ms(0), ms(H), ms(H), 1), ChartData::Empty);
}

#[test]
fn dense_samples_make_exact_buckets() {
    // 2,000 samples over 1 h, value = index; width 100 -> 36 s buckets, 20 samples each.
    let samples: Vec<_> = (0..2000).map(|i| (ms(i * 1800), Some(i as f64))).collect();
    let b = buckets(numeric("u", &samples, ms(0), ms(H), ms(H), 100));
    assert_eq!(b.len(), 100);
    for (i, k) in b.iter().enumerate() {
        let i = i as i64;
        assert_eq!(k.start, ms(i * 36_000));
        assert_eq!(k.end, ms((i + 1) * 36_000));
        let (lo, hi) = (i * 20, i * 20 + 19);
        // Buckets after the first also carry in the previous bucket's last value.
        let carried = if i == 0 { lo } else { lo - 1 };
        assert_eq!(k.first, carried as f64);
        assert_eq!(k.last, hi as f64);
        assert_eq!(k.min, carried as f64);
        assert_eq!(k.max, hi as f64);
        assert!(!k.gap_after);
    }
    assert_eq!(b.last().unwrap().end, ms(H));
}

#[test]
fn spike_shows_as_bucket_max() {
    let mut samples: Vec<_> = (0..2000).map(|i| (ms(i * 1800), Some(10.0))).collect();
    samples[1010].1 = Some(99.0);
    let b = buckets(numeric("u", &samples, ms(0), ms(H), ms(H), 100));
    assert_eq!(b[50].max, 99.0);
    assert_eq!(b[50].min, 10.0);
    assert_eq!(b[49].max, 10.0);
}

#[test]
fn carried_value_fills_up_to_now_only() {
    // One value long before the range, never changed; the range is 10 h, now is 4 h in.
    // Two samples after `now` push the count past the width so buckets are used.
    let samples = vec![
        (ms(-5 * H), Some(21.5)),
        (ms(20 * H), Some(1.0)),
        (ms(21 * H), Some(2.0)),
    ];
    let b = buckets(numeric("u", &samples, ms(0), ms(10 * H), ms(4 * H), 2));
    assert_eq!(b.len(), 2);
    assert!(b.iter().all(|k| k.first == 21.5 && k.last == 21.5));
    assert_eq!((b[0].start, b[0].end), (ms(0), ms(2 * H)));
    assert_eq!((b[1].start, b[1].end), (ms(2 * H), ms(4 * H)));
}

#[test]
fn gap_marks_bucket_before_and_skips_empty_buckets() {
    // 8 buckets of 1 h over [0, 8 h). Value 5 from before; gap at 2.5 h; 7 at 5.5 h.
    let samples = vec![
        (ms(-H), Some(5.0)),
        (ms(5 * H / 2), None),
        (ms(11 * H / 2), Some(7.0)),
        (ms(6 * H + 1), Some(8.0)),
        (ms(7 * H + 1), Some(9.0)),
        (ms(7 * H + 2), Some(9.0)),
        (ms(7 * H + 3), Some(9.0)),
        (ms(7 * H + 4), Some(9.0)),
        (ms(7 * H + 5), Some(9.0)),
    ];
    let b = buckets(numeric("u", &samples, ms(0), ms(8 * H), ms(8 * H), 4));
    // Width 4 is under the sample count, so 2 h buckets: all four hold numbers.
    assert_eq!(b.len(), 4);
    let b = buckets(numeric("u", &samples, ms(0), ms(8 * H), ms(8 * H), 8));
    let starts: Vec<_> = b.iter().map(|k| k.start.as_millisecond() / H).collect();
    // Buckets 0,1,2 have numbers; 3,4 are gap throughout; 5,6,7 have numbers.
    assert_eq!(starts, vec![0, 1, 2, 5, 6, 7]);
    assert!(!b[1].gap_after);
    assert!(b[2].gap_after);
    assert_eq!((b[2].first, b[2].last), (5.0, 5.0));
    assert_eq!((b[3].first, b[3].last), (7.0, 7.0));
    assert!(!b[3].gap_after);
}

#[test]
fn timeline_skips_gaps_and_ignores_row_at_end() {
    let rows = vec![
        (t("2026-11-08T06:00:00Z"), "heat".to_string()),
        (t("2026-11-08T06:45:00Z"), "off".to_string()),
        (t("2026-11-08T10:00:00Z"), "unavailable".to_string()),
        (t("2026-11-08T10:05:00Z"), "off".to_string()),
        (t("2026-11-09T00:00:00Z"), "heat".to_string()),
    ];
    let d = timeline(
        &rows,
        t("2026-11-08T00:00:00Z"),
        t("2026-11-09T00:00:00Z"),
        t("2026-11-08T12:00:00Z"),
    );
    let seg = |a: &str, b: &str, s: &str| Segment {
        start: t(a),
        end: t(b),
        state: s.into(),
    };
    assert_eq!(
        d,
        ChartData::Timeline {
            segments: vec![
                seg("2026-11-08T06:00:00Z", "2026-11-08T06:45:00Z", "heat"),
                seg("2026-11-08T06:45:00Z", "2026-11-08T10:00:00Z", "off"),
                seg("2026-11-08T10:05:00Z", "2026-11-08T12:00:00Z", "off"),
            ]
        }
    );
}

#[test]
fn timeline_merges_equal_neighbours_and_clips_to_start() {
    let rows = vec![
        (t("2026-11-07T20:00:00Z"), "on".to_string()),
        (t("2026-11-08T03:00:00Z"), "on".to_string()),
        (t("2026-11-08T04:00:00Z"), "off".to_string()),
    ];
    let d = timeline(
        &rows,
        t("2026-11-08T00:00:00Z"),
        t("2026-11-08T05:00:00Z"),
        t("2026-11-09T00:00:00Z"),
    );
    let ChartData::Timeline { segments } = d else {
        panic!("not a timeline")
    };
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0].start, t("2026-11-08T00:00:00Z"));
    assert_eq!(segments[0].end, t("2026-11-08T04:00:00Z"));
    assert_eq!(segments[1].end, t("2026-11-08T05:00:00Z"));
}

#[test]
fn timeline_empty_cases() {
    let rows = vec![(t("2026-11-08T05:00:00Z"), "on".to_string())];
    let (s, e) = (t("2026-11-08T00:00:00Z"), t("2026-11-08T05:00:00Z"));
    assert_eq!(timeline(&rows, s, e, e), ChartData::Empty);
    assert_eq!(timeline(&[], s, e, e), ChartData::Empty);
}
