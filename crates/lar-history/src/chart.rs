//! What to draw: source choice, buckets and timelines (Phase 3 plan section 5.8, D37).

use jiff::Timestamp;

use crate::{Bucket, ChartData, Segment};

/// The longest range a raw chart covers (D37).
const RAW_MAX_SECONDS: i64 = 7 * 24 * 3600;

/// Where a chart's data comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Raw readings.
    Raw,
    /// Hourly statistics.
    Hourly,
}

/// D37: Hourly when the range is longer than 7 days or starts before `raw_since`, and the series has statistics.
pub fn pick_source(
    start: Timestamp,
    end: Timestamp,
    raw_since: Option<Timestamp>,
    has_stats: bool,
) -> Source {
    if !has_stats {
        return Source::Raw;
    }
    let too_long = end.as_second() - start.as_second() > RAW_MAX_SECONDS;
    // No `raw_since` means no raw readings exist at all.
    let before_raw = raw_since.is_none_or(|since| start < since);
    if too_long || before_raw {
        Source::Hourly
    } else {
        Source::Raw
    }
}

/// `samples` sorted, the one in effect at `start` first. Empty if there is no number; Points if
/// `samples.len() <= width`; otherwise `width` equal buckets over [start, min(end, now)).
pub fn numeric(
    unit: &str,
    samples: &[(Timestamp, Option<f64>)],
    start: Timestamp,
    end: Timestamp,
    now: Timestamp,
    width: u32,
) -> ChartData {
    let stop = end.min(now);
    if stop <= start || !samples.iter().any(|(_, v)| v.is_some()) {
        return ChartData::Empty;
    }
    if samples.len() <= width as usize {
        return ChartData::Points {
            unit: unit.to_owned(),
            points: samples.to_vec(),
        };
    }
    let width = i128::from(width.max(1));
    let start_ms = i128::from(start.as_millisecond());
    let span_ms = i128::from(stop.as_millisecond()) - start_ms;
    // Integer edges: the last one is exactly `stop`, whatever the width.
    let edge = |i: i128| {
        let ms = start_ms + span_ms * i / width;
        i64::try_from(ms)
            .ok()
            .and_then(|ms| Timestamp::from_millisecond(ms).ok())
            .unwrap_or(stop)
    };

    // `state`: None = nothing recorded yet, Some(None) = a gap, Some(Some(v)) = a number.
    let mut state: Option<Option<f64>> = None;
    let mut next = 0;
    while next < samples.len() && samples[next].0 <= start {
        state = Some(samples[next].1);
        next += 1;
    }
    let mut buckets = Vec::new();
    for i in 0..width {
        let (b_start, b_end) = (edge(i), edge(i + 1));
        let mut values: Vec<f64> = state.flatten().into_iter().collect();
        while next < samples.len() && samples[next].0 < b_end {
            state = Some(samples[next].1);
            values.extend(samples[next].1);
            next += 1;
        }
        let (Some(&first), Some(&last)) = (values.first(), values.last()) else {
            continue;
        };
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        buckets.push(Bucket {
            start: b_start,
            end: b_end,
            first,
            last,
            min,
            max,
            gap_after: state == Some(None),
        });
    }
    ChartData::Buckets {
        unit: unit.to_owned(),
        buckets,
    }
}

/// Segments from each row to the next (the last to min(end, now)); gap states left out; equal neighbours merged.
pub fn timeline(
    rows: &[(Timestamp, String)],
    start: Timestamp,
    end: Timestamp,
    now: Timestamp,
) -> ChartData {
    let stop = end.min(now);
    let mut segments: Vec<Segment> = Vec::new();
    for (i, (at, state)) in rows.iter().enumerate() {
        if *at >= stop || state == "unavailable" || state == "unknown" {
            continue;
        }
        // The row in effect at `start` began earlier; the chart only shows from `start`.
        let seg_start = (*at).max(start);
        let seg_end = rows.get(i + 1).map_or(stop, |(t, _)| (*t).min(stop));
        if seg_end <= seg_start {
            continue;
        }
        match segments.last_mut() {
            Some(prev) if prev.end == seg_start && prev.state == *state => prev.end = seg_end,
            _ => segments.push(Segment {
                start: seg_start,
                end: seg_end,
                state: state.clone(),
            }),
        }
    }
    if segments.is_empty() {
        ChartData::Empty
    } else {
        ChartData::Timeline { segments }
    }
}
