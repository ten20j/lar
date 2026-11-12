use std::collections::HashMap;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lar_history::{Page, ReadingRow, Recorded, Stat};

use super::*;

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn q(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

fn la() -> TimeZone {
    TimeZone::get("America/Los_Angeles").unwrap()
}

#[test]
fn defaults_are_24h_newest() {
    let p = parse_params(&q(&[])).unwrap();
    assert_eq!(p, Params::default());
    assert_eq!(p.range.label, "24h");
    assert_eq!(p.end, None);
    assert_eq!(p.page, Page::Newest);
}

#[test]
fn every_range_label_parses_and_a_bad_one_means_24h() {
    for r in RANGES {
        assert_eq!(parse_params(&q(&[("range", r.label)])).unwrap().range, r);
    }
    assert_eq!(
        parse_params(&q(&[("range", "bogus")])).unwrap().range.label,
        "24h"
    );
}

#[test]
fn bad_times_are_errors() {
    for k in ["end", "before", "after"] {
        let e = parse_params(&q(&[(k, "yesterday")])).unwrap_err();
        assert!(e.contains(k), "{e}");
    }
}

#[test]
fn times_and_pages_parse() {
    let p = parse_params(&q(&[
        ("range", "7d"),
        ("end", "2026-11-08T00:00:00Z"),
        ("after", "2026-11-07T00:00:00Z"),
    ]))
    .unwrap();
    assert_eq!(p.end, Some(ts("2026-11-08T00:00:00Z")));
    assert_eq!(p.page, Page::After(ts("2026-11-07T00:00:00Z")));
    let p = parse_params(&q(&[
        ("before", "2026-11-07T00:00:00Z"),
        ("after", "2026-11-06T00:00:00Z"),
    ]))
    .unwrap();
    assert_eq!(p.page, Page::Before(ts("2026-11-07T00:00:00Z")));
}

#[test]
fn windows() {
    let now = ts("2026-11-08T12:00:00Z");
    let p = Params::default();
    assert_eq!(window(&p, now, None), (ts("2026-11-07T12:00:00Z"), now));
    let p = parse_params(&q(&[("range", "7d"), ("end", "2026-11-08T00:00:00Z")])).unwrap();
    assert_eq!(
        window(&p, now, None),
        (ts("2026-11-01T00:00:00Z"), ts("2026-11-08T00:00:00Z"))
    );
    let p = parse_params(&q(&[("range", "all")])).unwrap();
    assert_eq!(
        window(&p, now, Some(ts("2026-01-01T00:00:00Z"))),
        (ts("2026-01-01T00:00:00Z"), now)
    );
}

#[test]
fn earlier_and_later_links() {
    let base = "/ui/entities/sensor.t";
    let p = parse_params(&q(&[("range", "7d"), ("end", "2026-11-08T00:00:00Z")])).unwrap();
    let end = ts("2026-11-08T00:00:00Z");
    let (e, l) = earlier_later(base, &p, ts("2026-12-01T00:00:00Z"), end);
    assert_eq!(
        e.as_deref(),
        Some("/ui/entities/sensor.t?range=7d&end=2026-11-01T00:00:00Z")
    );
    assert_eq!(
        l.as_deref(),
        Some("/ui/entities/sensor.t?range=7d&end=2026-11-15T00:00:00Z")
    );
    let (_, l) = earlier_later(base, &p, ts("2026-11-10T00:00:00Z"), end);
    assert_eq!(l, None);
    let all = parse_params(&q(&[("range", "all")])).unwrap();
    assert_eq!(earlier_later(base, &all, end, end), (None, None));
}

fn row(at: &str, value: Recorded, until: Option<&str>, hourly: Option<Stat>) -> ReadingRow {
    ReadingRow {
        at: ts(at),
        value,
        unit: "°F".into(),
        until: until.map(ts),
        hourly,
    }
}

#[test]
fn newer_and_older_keep_range_and_end() {
    let p = parse_params(&q(&[("range", "7d"), ("end", "2026-11-08T00:00:00Z")])).unwrap();
    let rows = vec![
        row("2026-11-07T10:00:00Z", Recorded::Num(1.0), None, None),
        row("2026-11-07T09:00:00Z", Recorded::Num(2.0), None, None),
    ];
    let (n, o) = newer_older("/b", &p, &rows, true, true);
    assert_eq!(
        n.as_deref(),
        Some("/b?range=7d&end=2026-11-08T00:00:00Z&after=2026-11-07T10:00:00Z")
    );
    assert_eq!(
        o.as_deref(),
        Some("/b?range=7d&end=2026-11-08T00:00:00Z&before=2026-11-07T09:00:00Z")
    );
    assert_eq!(newer_older("/b", &p, &rows, false, false), (None, None));
    assert_eq!(newer_older("/b", &p, &[], true, true), (None, None));
}

#[test]
fn durations() {
    let d = |s| format_duration(SignedDuration::from_secs(s));
    assert_eq!(d(45), "45s");
    assert_eq!(d(0), "0s");
    assert_eq!(d(-5), "0s");
    assert_eq!(d(310), "5m 10s");
    assert_eq!(d(2 * 3600 + 3 * 60 + 9), "2h 3m");
    assert_eq!(d(3 * 86_400 + 4 * 3600 + 59), "3d 4h");
}

#[test]
fn numbers() {
    assert_eq!(format_number(67.7), "67.7");
    assert_eq!(format_number(21.0), "21");
    assert_eq!(format_number(0.1 + 0.2), "0.3");
    assert_eq!(format_number(-0.0001), "0");
}

#[test]
fn rows() {
    let tz = la();
    let r = row("2026-11-08T16:45:00Z", Recorded::Num(67.7), None, None);
    let j = row_json(&r, &tz, None);
    assert_eq!(j["time"], "2026-11-08 08:45:00");
    assert_eq!(j["value"], "67.7 °F");
    assert_eq!(j["detail"], "");

    let r = row(
        "2026-11-08T10:00:00Z",
        Recorded::Text("heat".into()),
        Some("2026-11-08T12:03:00Z"),
        None,
    );
    assert_eq!(row_json(&r, &tz, None)["detail"], "Lasted 2h 3m");
    let r = row(
        "2026-11-08T10:00:00Z",
        Recorded::Text("heat".into()),
        None,
        None,
    );
    assert_eq!(row_json(&r, &tz, None)["detail"], "still");

    // A door's `on` and `off` read as Open and Closed; other text is left alone.
    let door = Some(("Open", "Closed"));
    let r = row(
        "2026-11-08T10:00:00Z",
        Recorded::Text("on".into()),
        None,
        None,
    );
    assert_eq!(row_json(&r, &tz, door)["value"], "Open");
    let r = row(
        "2026-11-08T10:00:00Z",
        Recorded::Text("off".into()),
        None,
        None,
    );
    assert_eq!(row_json(&r, &tz, door)["value"], "Closed");
    let r = row(
        "2026-11-08T10:00:00Z",
        Recorded::Text("heat".into()),
        None,
        None,
    );
    assert_eq!(row_json(&r, &tz, door)["value"], "heat");

    let stat = Stat {
        start: ts("2026-11-08T10:00:00Z"),
        mean: 67.789,
        min: 67.5,
        max: 68.1,
        secs: 3600.0,
    };
    let r = row(
        "2026-11-08T10:00:00Z",
        Recorded::Num(67.789),
        None,
        Some(stat),
    );
    assert_eq!(row_json(&r, &tz, None)["value"], "67.79 °F");
    assert_eq!(
        row_json(&r, &tz, None)["detail"],
        "hourly mean, min 67.5 °F, max 68.1 °F"
    );
    let r = row("2026-11-08T10:00:00Z", Recorded::Gap, None, None);
    assert_eq!(row_json(&r, &tz, None)["value"], "unavailable");
}
