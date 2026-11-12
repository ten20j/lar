//! Server-rendered SVG charts (Phase 3 plan section 5.11, D37). Pure: no I/O, no clock.

use std::fmt::Write as _;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lar_history::{Bucket, ChartData, Segment, Stat};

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
    /// Words to show in place of `on` and `off` (for example a door's Open and Closed).
    pub words: super::Words,
}

const PLOT_L: f64 = 56.0;
const PLOT_R: f64 = 792.0;
const PLOT_T: f64 = 12.0;
const PLOT_B: f64 = 200.0;
const MAX_Y_INTERVALS: f64 = 6.0;
const MAX_X_TICKS: usize = 8;
const PALETTE: usize = 8;
const HOUR: SignedDuration = SignedDuration::from_hours(1);
const X_STEPS_SECS: [i64; 16] = [
    60,
    300,
    900,
    1800,
    3600,
    3 * 3600,
    6 * 3600,
    12 * 3600,
    86_400,
    2 * 86_400,
    7 * 86_400,
    14 * 86_400,
    30 * 86_400,
    90 * 86_400,
    180 * 86_400,
    365 * 86_400,
];

const SVG_OPEN: &str = "<svg class=\"chart\" viewBox=\"0 0 800 240\" role=\"img\" \
                        aria-label=\"History chart\" xmlns=\"http://www.w3.org/2000/svg\">";

/// A complete `<svg>` element; every string from the data is XML-escaped.
pub fn render(data: &ChartData, view: &ChartView) -> String {
    let mut out = String::with_capacity(4096);
    out.push_str(SVG_OPEN);
    let span = view.end.as_millisecond() - view.start.as_millisecond();
    let ctx = Ctx { view, span };
    let drawn = span > 0
        && match data {
            ChartData::Empty => false,
            ChartData::Points { unit, points } => ctx.points(&mut out, unit, points),
            ChartData::Buckets { unit, buckets } => ctx.buckets(&mut out, unit, buckets),
            ChartData::Hourly { unit, hours } => ctx.hourly(&mut out, unit, hours),
            ChartData::Timeline { segments } => ctx.timeline(&mut out, segments),
        };
    if !drawn {
        out.clear();
        out.push_str(SVG_OPEN);
        out.push_str(
            "<text class=\"muted\" x=\"400.0\" y=\"120.0\" text-anchor=\"middle\">\
             No history recorded in this range.</text>",
        );
    }
    out.push_str("</svg>");
    out
}

/// "12.3 MB" style sizes for the status page (decimal units, one decimal from kB up).
pub fn human_bytes(n: u64) -> String {
    if n < 1000 {
        return format!("{n} B");
    }
    let units = ["kB", "MB", "GB", "TB", "PB", "EB"];
    let mut v = n as f64 / 1000.0;
    let mut i = 0;
    while (v * 10.0).round() / 10.0 >= 1000.0 && i + 1 < units.len() {
        v /= 1000.0;
        i += 1;
    }
    format!("{v:.1} {}", units[i])
}

struct Ctx<'a> {
    view: &'a ChartView,
    span: i64,
}

impl Ctx<'_> {
    fn x(&self, t: Timestamp) -> f64 {
        let off = (t.as_millisecond() - self.view.start.as_millisecond()) as f64;
        let x = PLOT_L + off / self.span as f64 * (PLOT_R - PLOT_L);
        x.clamp(PLOT_L, PLOT_R)
    }

    fn fmt_time(&self, t: Timestamp, pattern: &str) -> String {
        t.to_zoned(self.view.tz.clone())
            .strftime(pattern)
            .to_string()
    }

    /// Y scale from the data's extremes; writes the grid and labels.
    fn y_axis(&self, out: &mut String, min: f64, max: f64) -> YScale {
        let scale = y_scale(min, max);
        let decimals = decimals_for(scale.step);
        let n_lo = (scale.lo / scale.step).round() as i64;
        let n_hi = (scale.hi / scale.step).round() as i64;
        for i in n_lo..=n_hi {
            let v = i as f64 * scale.step;
            let y = scale.y(v);
            let _ = write!(
                out,
                "<line class=\"grid\" x1=\"{PLOT_L:.1}\" y1=\"{y:.1}\" x2=\"{PLOT_R:.1}\" y2=\"{y:.1}\"/>\
                 <text class=\"axis\" x=\"50.0\" y=\"{:.1}\" text-anchor=\"end\">{v:.decimals$}</text>",
                y + 4.0
            );
        }
        scale
    }

    fn x_axis(&self, out: &mut String) {
        let step = pick_x_step(self.view);
        let pattern = if step < 86_400 { "%H:%M" } else { "%b %-d" };
        for t in x_ticks(self.view, step) {
            let x = self.x(t);
            let _ = write!(
                out,
                "<line class=\"grid\" x1=\"{x:.1}\" y1=\"{PLOT_B:.1}\" x2=\"{x:.1}\" y2=\"{:.1}\"/>\
                 <text class=\"axis\" x=\"{x:.1}\" y=\"222.0\" text-anchor=\"middle\">{}</text>",
                PLOT_B + 4.0,
                esc(&self.fmt_time(t, pattern))
            );
        }
    }

    fn points(&self, out: &mut String, unit: &str, points: &[(Timestamp, Option<f64>)]) -> bool {
        let Some((min, max)) = extremes(points.iter().filter_map(|p| p.1)) else {
            return false;
        };
        let y = self.y_axis(out, min, max);
        self.x_axis(out);
        let hold_end = self.x(self.view.end.min(self.view.now));
        let mut d = String::new();
        // The x of the open segment's last vertex.
        let mut open: Option<f64> = None;
        for &(t, v) in points {
            let x = self.x(t);
            match v {
                Some(v) => {
                    let vy = y.y(v);
                    match open {
                        None => {
                            let _ = write!(d, "M{x:.1},{vy:.1}");
                        }
                        Some(px) => {
                            if x > px {
                                let _ = write!(d, " H{x:.1}");
                            }
                            let _ = write!(d, " V{vy:.1}");
                        }
                    }
                    open = Some(x);
                }
                None => {
                    if let Some(px) = open.take() {
                        // The value holds until the gap begins.
                        let gx = x.min(hold_end);
                        if gx > px {
                            let _ = write!(d, " H{gx:.1}");
                        }
                        d.push(' ');
                    }
                }
            }
        }
        if let Some(px) = open
            && hold_end > px
        {
            let _ = write!(d, " H{hold_end:.1}");
        }
        let _ = write!(out, "<path class=\"line\" d=\"{}\"/>", d.trim());
        for &(t, v) in points {
            let Some(v) = v else { continue };
            if t > self.view.end {
                continue;
            }
            let _ = write!(
                out,
                "<circle class=\"pt\" cx=\"{:.1}\" cy=\"{:.1}\" r=\"2\"><title>{}: {}</title></circle>",
                self.x(t),
                y.y(v),
                self.fmt_time(t, "%Y-%m-%d %H:%M:%S"),
                esc(&with_unit(v, unit))
            );
        }
        true
    }

    fn buckets(&self, out: &mut String, unit: &str, buckets: &[Bucket]) -> bool {
        let Some((min, max)) = extremes(buckets.iter().flat_map(|b| [b.min, b.max])) else {
            return false;
        };
        let y = self.y_axis(out, min, max);
        self.x_axis(out);
        for b in buckets {
            let (x0, x1) = (self.x(b.start), self.x(b.end));
            let (top, bottom) = (y.y(b.max), y.y(b.min));
            let _ = write!(
                out,
                "<rect class=\"bk\" x=\"{x0:.1}\" y=\"{top:.1}\" width=\"{:.1}\" height=\"{:.1}\">\
                 <title>{}\u{2013}{}: {}\u{2013}{}{}</title></rect>",
                (x1 - x0).max(0.5),
                (bottom - top).max(1.0),
                self.fmt_time(b.start, "%H:%M"),
                self.fmt_time(b.end, "%H:%M"),
                fmt_num(b.min),
                fmt_num(b.max),
                esc(&unit_suffix(unit))
            );
        }
        let mut d = String::new();
        for pair in buckets.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            if a.gap_after {
                continue;
            }
            let ax = (self.x(a.start) + self.x(a.end)) / 2.0;
            let bx = (self.x(b.start) + self.x(b.end)) / 2.0;
            if !d.is_empty() {
                d.push(' ');
            }
            let _ = write!(
                d,
                "M{ax:.1},{:.1} L{bx:.1},{:.1}",
                y.y(a.last),
                y.y(b.first)
            );
        }
        if !d.is_empty() {
            let _ = write!(out, "<path class=\"line\" d=\"{d}\"/>");
        }
        true
    }

    fn hourly(&self, out: &mut String, unit: &str, hours: &[Stat]) -> bool {
        let Some((min, max)) = extremes(hours.iter().flat_map(|h| [h.min, h.max, h.mean])) else {
            return false;
        };
        let y = self.y_axis(out, min, max);
        self.x_axis(out);
        // Runs of consecutive hours; a missing hour breaks the band and the line.
        let mut runs: Vec<&[Stat]> = Vec::new();
        let mut from = 0;
        for i in 1..=hours.len() {
            if i == hours.len()
                || hours[i].start.as_second() - hours[i - 1].start.as_second() != 3600
            {
                runs.push(&hours[from..i]);
                from = i;
            }
        }
        let centre = |h: &Stat| (self.x(h.start) + self.x(h.start + HOUR)) / 2.0;
        let mut band = String::new();
        let mut line = String::new();
        for run in &runs {
            if !band.is_empty() {
                band.push(' ');
                line.push(' ');
            }
            for (i, h) in run.iter().enumerate() {
                let cmd = if i == 0 { "M" } else { " L" };
                let _ = write!(band, "{cmd}{:.1},{:.1}", centre(h), y.y(h.max));
                let _ = write!(line, "{cmd}{:.1},{:.1}", centre(h), y.y(h.mean));
            }
            for h in run.iter().rev() {
                let _ = write!(band, " L{:.1},{:.1}", centre(h), y.y(h.min));
            }
            band.push_str(" Z");
        }
        let _ = write!(
            out,
            "<path class=\"band\" d=\"{band}\"/><path class=\"line\" d=\"{line}\"/>"
        );
        if hours.len() <= 800 {
            for h in hours {
                let (x0, x1) = (self.x(h.start), self.x(h.start + HOUR));
                let _ = write!(
                    out,
                    "<rect class=\"hit\" x=\"{x0:.1}\" y=\"{PLOT_T:.1}\" width=\"{:.1}\" height=\"{:.1}\">\
                     <title>{} {}\u{2013}{}: mean {}, {}\u{2013}{}{}</title></rect>",
                    (x1 - x0).max(0.5),
                    PLOT_B - PLOT_T,
                    self.fmt_time(h.start, "%b %-d"),
                    self.fmt_time(h.start, "%H:%M"),
                    self.fmt_time(h.start + HOUR, "%H:%M"),
                    fmt_num(h.mean),
                    fmt_num(h.min),
                    fmt_num(h.max),
                    esc(&unit_suffix(unit))
                );
            }
        }
        true
    }

    fn timeline(&self, out: &mut String, segments: &[Segment]) -> bool {
        if segments.is_empty() {
            return false;
        }
        self.x_axis(out);
        let mut states: Vec<&str> = Vec::new();
        for s in segments {
            if !states.contains(&s.state.as_str()) {
                states.push(&s.state);
            }
        }
        let class_of = |state: &str| states.iter().position(|s| *s == state).unwrap_or(0) % PALETTE;
        for s in segments {
            let (x0, x1) = (self.x(s.start), self.x(s.end));
            let _ = write!(
                out,
                "<rect class=\"seg s{}\" x=\"{x0:.1}\" y=\"60.0\" width=\"{:.1}\" height=\"80.0\">\
                 <title>{}: {} \u{2013} {} ({})</title></rect>",
                class_of(&s.state),
                (x1 - x0).max(0.0),
                esc(&super::word_for(self.view.words, &s.state)),
                self.fmt_time(s.start, "%H:%M"),
                self.fmt_time(s.end, "%H:%M"),
                fmt_duration(s.end.as_second() - s.start.as_second())
            );
        }
        let (mut lx, mut ly) = (PLOT_L, 165.0);
        for (i, state) in states.iter().enumerate() {
            let w = 26.0 + 7.0 * state.chars().count() as f64 + 12.0;
            if lx + w > PLOT_R && lx > PLOT_L {
                lx = PLOT_L;
                ly += 16.0;
            }
            let _ = write!(
                out,
                "<rect class=\"sw s{}\" x=\"{lx:.1}\" y=\"{:.1}\" width=\"10.0\" height=\"10.0\"/>\
                 <text class=\"legend\" x=\"{:.1}\" y=\"{ly:.1}\">{}</text>",
                i % PALETTE,
                ly - 9.0,
                lx + 14.0,
                esc(&super::word_for(self.view.words, state))
            );
            lx += w;
        }
        true
    }
}

struct YScale {
    lo: f64,
    hi: f64,
    step: f64,
}

impl YScale {
    fn y(&self, v: f64) -> f64 {
        PLOT_B - (v - self.lo) / (self.hi - self.lo) * (PLOT_B - PLOT_T)
    }
}

fn extremes(values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    values
        .filter(|v| v.is_finite())
        .fold(None, |acc, v| match acc {
            None => Some((v, v)),
            Some((lo, hi)) => Some((lo.min(v), hi.max(v))),
        })
}

/// The smallest of 1, 2 or 5 x 10^k that fits `[min, max]` in at most six intervals.
fn y_scale(min: f64, max: f64) -> YScale {
    let (min, max) = if min == max {
        (min - 1.0, max + 1.0)
    } else {
        (min, max)
    };
    let mut exp = ((max - min).log10().floor() as i32) - 2;
    loop {
        for mult in [1.0, 2.0, 5.0] {
            let step = mult * 10f64.powi(exp);
            // Divide, then round with a tolerance, so float error never adds a tick.
            let lo = ((min / step) + 1e-9).floor() * step;
            let hi = ((max / step) - 1e-9).ceil() * step;
            if (hi - lo) / step <= MAX_Y_INTERVALS + 1e-9 {
                return YScale { lo, hi, step };
            }
        }
        exp += 1;
    }
}

/// How many decimals a label needs to show multiples of `step` exactly.
fn decimals_for(step: f64) -> usize {
    (0..=9usize)
        .find(|d| {
            let s = step * 10f64.powi(*d as i32);
            (s - s.round()).abs() < 1e-7
        })
        .unwrap_or(9)
}

fn pick_x_step(view: &ChartView) -> i64 {
    for step in X_STEPS_SECS {
        if x_ticks(view, step).len() <= MAX_X_TICKS {
            return step;
        }
    }
    let mut step = 365 * 86_400;
    while x_ticks(view, step).len() > MAX_X_TICKS {
        step *= 2;
    }
    step
}

/// Ticks at multiples of `step` seconds of local time (local midnights for day-sized steps),
/// in [start, end).
fn x_ticks(view: &ChartView, step: i64) -> Vec<Timestamp> {
    let mut ticks = Vec::new();
    let start = view.start.as_second();
    let end = view.end.as_second();
    let off = i64::from(view.tz.to_offset(view.start).seconds());
    let mut n = (start + off).div_euclid(step) * step;
    // Walk local wall-clock seconds, read as if UTC, back into real instants.
    while ticks.len() <= 4096 {
        let Ok(naive) = Timestamp::from_second(n) else {
            break;
        };
        let Ok(t) = view
            .tz
            .to_timestamp(naive.to_zoned(TimeZone::UTC).datetime())
        else {
            break;
        };
        if t.as_second() >= end {
            break;
        }
        if t.as_second() >= start {
            ticks.push(t);
        }
        n += step;
    }
    ticks
}

fn fmt_num(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

fn unit_suffix(unit: &str) -> String {
    if unit.is_empty() {
        String::new()
    } else {
        format!(" {unit}")
    }
}

fn with_unit(v: f64, unit: &str) -> String {
    format!("{}{}", fmt_num(v), unit_suffix(unit))
}

fn fmt_duration(secs: i64) -> String {
    let secs = secs.max(0);
    let (d, h, m, s) = (
        secs / 86_400,
        secs % 86_400 / 3600,
        secs % 3600 / 60,
        secs % 60,
    );
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{s}s")
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c => o.push(c),
        }
    }
    o
}

#[cfg(test)]
#[path = "svg_tests.rs"]
mod tests;
