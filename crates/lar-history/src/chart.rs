//! What to draw: source choice, buckets and timelines (Phase 3 plan section 5.8, D37).
//! Card CH fills this in.
// CARD CH: delete this line once the bodies are in.
#![allow(unused_variables)]

use jiff::Timestamp;

use crate::ChartData;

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
    todo!("card CH")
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
    todo!("card CH")
}

/// Segments from each row to the next (the last to min(end, now)); gap states left out; equal neighbours merged.
pub fn timeline(
    rows: &[(Timestamp, String)],
    start: Timestamp,
    end: Timestamp,
    now: Timestamp,
) -> ChartData {
    todo!("card CH")
}
