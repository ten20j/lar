//! Server-rendered SVG charts (Phase 3 plan section 5.11, D37). Pure: no I/O, no clock.
//! Card SV fills this in.
// CARD SV: delete this line once the bodies are in and the entity page uses them.
#![allow(unused_variables, dead_code)]

use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_history::ChartData;

/// What the chart is drawn over.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartView {
    /// Left edge of the plot.
    pub start: Timestamp,
    /// Right edge of the plot.
    pub end: Timestamp,
    /// The current time; a held value is drawn up to the earlier of `end` and `now`.
    pub now: Timestamp,
    /// The zone for axis labels and tooltips.
    pub tz: TimeZone,
}

/// A complete `<svg>` element; every string from the data is XML-escaped.
pub fn render(data: &ChartData, view: &ChartView) -> String {
    todo!("card SV")
}

/// "12.3 MB" style sizes for the status page (decimal units, one decimal from kB up).
pub fn human_bytes(n: u64) -> String {
    todo!("card SV")
}

#[cfg(test)]
#[path = "svg_tests.rs"]
mod tests;
