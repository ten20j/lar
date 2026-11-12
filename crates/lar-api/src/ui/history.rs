//! The History section of the entity page and of the status page (Phase 3 plan section 5.11).
//!
//! Everything that parses, links or formats is a pure function (tested in `history_tests.rs`);
//! only [`section`] and [`status_json`] talk to the reader.

use std::collections::HashMap;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lar_history::{
    Chart, ChartQuery, HistoryReader, Page, ReadingRow, ReadingsQuery, Recorded, SeriesInfo,
};
use serde_json::{Value, json};

use super::svg::{self, ChartView};

/// Rows per page of the readings table.
const PAGE_ROWS: usize = 100;
/// The chart's width in units (D37).
const CHART_WIDTH: u32 = 800;

/// One range link: its `?range=` label and length (`None` = from the first reading to now).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Range {
    /// The label, as written in the URL.
    pub label: &'static str,
    /// The length; None for `all`.
    pub len: Option<SignedDuration>,
}

const fn hours(h: i64) -> Option<SignedDuration> {
    Some(SignedDuration::from_hours(h))
}

/// The range links, in display order.
pub(super) const RANGES: [Range; 7] = [
    Range {
        label: "1h",
        len: hours(1),
    },
    Range {
        label: "6h",
        len: hours(6),
    },
    Range {
        label: "24h",
        len: hours(24),
    },
    Range {
        label: "7d",
        len: hours(7 * 24),
    },
    Range {
        label: "30d",
        len: hours(30 * 24),
    },
    Range {
        label: "1y",
        len: hours(365 * 24),
    },
    Range {
        label: "all",
        len: None,
    },
];

/// What the query string asks of the history section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Params {
    /// The chosen range.
    pub range: Range,
    /// Where the range ends; None = now.
    pub end: Option<Timestamp>,
    /// Which page of the readings table.
    pub page: Page,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            range: RANGES[2],
            end: None,
            page: Page::Newest,
        }
    }
}

fn parse_time(name: &str, text: &str) -> Result<Timestamp, String> {
    text.parse::<Timestamp>()
        .map_err(|_| format!("\"{name}\" must be an RFC 3339 time such as 2026-11-08T00:00:00Z."))
}

/// Reads `range`, `end`, `before` and `after`. A bad `range` means 24h; a bad time is an error
/// message for a 400 page. `before` wins over `after` if both are given.
pub(super) fn parse_params(query: &HashMap<String, String>) -> Result<Params, String> {
    let range = query
        .get("range")
        .and_then(|r| RANGES.iter().find(|x| x.label == r.as_str()))
        .copied()
        .unwrap_or(RANGES[2]);
    let end = query.get("end").map(|t| parse_time("end", t)).transpose()?;
    let before = query
        .get("before")
        .map(|t| parse_time("before", t))
        .transpose()?;
    let after = query
        .get("after")
        .map(|t| parse_time("after", t))
        .transpose()?;
    let page = match (before, after) {
        (Some(b), _) => Page::Before(b),
        (None, Some(a)) => Page::After(a),
        (None, None) => Page::Newest,
    };
    Ok(Params { range, end, page })
}

/// The chart's and the table's window. `earliest` is the first reading, for `all`.
pub(super) fn window(
    p: &Params,
    now: Timestamp,
    earliest: Option<Timestamp>,
) -> (Timestamp, Timestamp) {
    match p.range.len {
        Some(len) => {
            let end = p.end.unwrap_or(now);
            (end - len, end)
        }
        None => (
            earliest
                .unwrap_or(now - SignedDuration::from_hours(24))
                .min(now),
            now,
        ),
    }
}

fn href(
    base: &str,
    range: &str,
    end: Option<Timestamp>,
    page: Option<(&str, Timestamp)>,
) -> String {
    let mut out = format!("{base}?range={range}");
    if let Some(e) = end {
        out.push_str(&format!("&end={e}"));
    }
    if let Some((k, t)) = page {
        out.push_str(&format!("&{k}={t}"));
    }
    out
}

/// "Earlier" and "Later" links. Later is absent when the next window would end after `now`;
/// `all` has neither.
pub(super) fn earlier_later(
    base: &str,
    p: &Params,
    now: Timestamp,
    end: Timestamp,
) -> (Option<String>, Option<String>) {
    let Some(len) = p.range.len else {
        return (None, None);
    };
    let earlier = href(base, p.range.label, Some(end - len), None);
    let next = end + len;
    let later = (next <= now).then(|| href(base, p.range.label, Some(next), None));
    (Some(earlier), later)
}

/// "Newer" and "Older" links from the page's rows (newest first), keeping `range` and `end`.
pub(super) fn newer_older(
    base: &str,
    p: &Params,
    rows: &[ReadingRow],
    earlier: bool,
    later: bool,
) -> (Option<String>, Option<String>) {
    let newer = rows
        .first()
        .filter(|_| later)
        .map(|r| href(base, p.range.label, p.end, Some(("after", r.at))));
    let older = rows
        .last()
        .filter(|_| earlier)
        .map(|r| href(base, p.range.label, p.end, Some(("before", r.at))));
    (newer, older)
}

/// `3d 4h`, `2h 3m`, `5m 10s`, `45s`; negative lengths count as zero.
pub(super) fn format_duration(d: SignedDuration) -> String {
    let s = d.as_secs().max(0);
    let (days, hrs, mins, secs) = (s / 86_400, s % 86_400 / 3600, s % 3600 / 60, s % 60);
    if days > 0 {
        format!("{days}d {hrs}h")
    } else if hrs > 0 {
        format!("{hrs}h {mins}m")
    } else if mins > 0 {
        format!("{mins}m {secs}s")
    } else {
        format!("{secs}s")
    }
}

/// A number without float noise or trailing zeros: `67.7`, `21`.
pub(super) fn format_number(v: f64) -> String {
    let r = (v * 1000.0).round() / 1000.0;
    if r == 0.0 { "0".into() } else { r.to_string() }
}

fn with_unit(v: f64, unit: &str) -> String {
    if unit.is_empty() {
        format_number(v)
    } else {
        format!("{} {unit}", format_number(v))
    }
}

fn local_time(ts: Timestamp, tz: &TimeZone) -> String {
    ts.to_zoned(tz.clone())
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// One table row as template data.
pub(super) fn row_json(row: &ReadingRow, tz: &TimeZone, words: super::Words) -> Value {
    let value = match &row.value {
        // An hourly mean is a computed value: two decimals are plenty (69.79, not 69.789).
        Recorded::Num(v) if row.hourly.is_some() => {
            with_unit((v * 100.0).round() / 100.0, &row.unit)
        }
        Recorded::Num(v) => with_unit(*v, &row.unit),
        Recorded::Text(t) => super::word_for(words, t),
        Recorded::Gap => "unavailable".to_string(),
    };
    let detail = if let Some(h) = &row.hourly {
        format!(
            "hourly mean, min {}, max {}",
            with_unit(h.min, &row.unit),
            with_unit(h.max, &row.unit)
        )
    } else if matches!(row.value, Recorded::Text(_)) {
        match row.until {
            Some(u) => format!("Lasted {}", format_duration(u.duration_since(row.at))),
            None => "still".to_string(),
        }
    } else {
        String::new()
    };
    json!({
        "time": local_time(row.at, tz),
        "time_utc": row.at.to_string(),
        "value": value,
        "detail": detail,
    })
}

/// The earliest `first` among the series.
fn earliest(series: &[SeriesInfo]) -> Option<Timestamp> {
    series.iter().filter_map(|s| s.first).min()
}

fn unavailable(e: &dyn std::fmt::Display) -> String {
    format!("History unavailable: {e}")
}

/// The "History" section's template data: everything the entity page draws below the state table.
pub(super) async fn section(
    history: &dyn HistoryReader,
    entity_id: &str,
    p: &Params,
    now: Timestamp,
    tz: &TimeZone,
    base: &str,
    words: super::Words,
) -> Value {
    let ranges: Vec<Value> = RANGES
        .iter()
        .map(|r| {
            json!({
                "label": r.label,
                "href": href(base, r.label, None, None),
                "current": r.label == p.range.label,
            })
        })
        .collect();
    let mut out = json!({ "ranges": ranges });
    let first = if p.range.len.is_none() {
        match history.series(entity_id).await {
            Ok(s) => earliest(&s),
            Err(e) => {
                out["error"] = json!(unavailable(&e));
                return out;
            }
        }
    } else {
        None
    };
    let (start, end) = window(p, now, first);
    let (earlier, later) = earlier_later(base, p, now, end);
    out["earlier"] = json!(earlier);
    out["later"] = json!(later);
    let chart = history
        .chart(ChartQuery {
            entity_id: entity_id.to_string(),
            start,
            end,
            now,
            width: CHART_WIDTH,
        })
        .await;
    let Chart { data, note } = match chart {
        Ok(c) => c,
        Err(e) => {
            out["error"] = json!(unavailable(&e));
            return out;
        }
    };
    let view = ChartView {
        start,
        end,
        now,
        tz: tz.clone(),
        words,
    };
    out["svg"] = json!(svg::render(&data, &view));
    out["note"] = json!(note);
    let page = history
        .readings(ReadingsQuery {
            entity_id: entity_id.to_string(),
            start,
            end,
            page: p.page,
            limit: PAGE_ROWS,
        })
        .await;
    match page {
        Ok(page) => {
            let (newer, older) = newer_older(base, p, &page.rows, page.earlier, page.later);
            out["rows"] = json!(
                page.rows
                    .iter()
                    .map(|r| row_json(r, tz, words))
                    .collect::<Vec<_>>()
            );
            out["newer"] = json!(newer);
            out["older"] = json!(older);
        }
        Err(e) => out["error"] = json!(unavailable(&e)),
    }
    out
}

/// The status page's "History" table as template data (or an error line).
pub(super) async fn status_json(history: &dyn HistoryReader, tz: &TimeZone) -> Value {
    let s = match history.status().await {
        Ok(s) => s,
        Err(e) => return json!({ "error": unavailable(&e) }),
    };
    let growth = match s.growth_per_day {
        None => "not known yet".to_string(),
        Some(g) => {
            let sign = if g < 0 { "-" } else { "+" };
            format!("{sign}{}/day", svg::human_bytes(g.unsigned_abs()))
        }
    };
    let gaps: Vec<String> = s
        .gaps
        .iter()
        .map(|(a, b)| format!("{} to {}", local_time(*a, tz), local_time(*b, tz)))
        .collect();
    json!({
        "path": s.path.display().to_string(),
        "size": svg::human_bytes(s.bytes.saturating_add(s.wal_bytes)),
        "growth": growth,
        "series": s.series,
        "write_errors": s.write_errors,
        "gaps": gaps,
    })
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
