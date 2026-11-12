use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lar_history::{Bucket, ChartData, Segment, Stat};

use super::*;

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn view(hours: i64) -> ChartView {
    let start = ts("2026-11-08T08:00:00Z");
    let end = start + SignedDuration::from_hours(hours);
    ChartView {
        start,
        end,
        now: end + SignedDuration::from_hours(1),
        tz: TimeZone::get("America/Los_Angeles").unwrap(),
        words: None,
    }
}

fn mins(m: i64) -> Timestamp {
    ts("2026-11-08T08:00:00Z") + SignedDuration::from_mins(m)
}

fn points(unit: &str, p: Vec<(Timestamp, Option<f64>)>) -> ChartData {
    ChartData::Points {
        unit: unit.into(),
        points: p,
    }
}

fn path_of(svg: &str, class: &str) -> Vec<String> {
    let key = format!("<path class=\"{class}\" d=\"");
    svg.match_indices(&key)
        .map(|(i, _)| {
            let rest = &svg[i + key.len()..];
            rest[..rest.find('"').unwrap()].to_string()
        })
        .collect()
}

fn labels_at(svg: &str, marker: &str) -> Vec<String> {
    let mut v = Vec::new();
    for (i, _) in svg.match_indices(marker) {
        let rest = &svg[i..];
        let a = rest.find('>').unwrap() + 1;
        let b = rest.find("</text>").unwrap();
        v.push(rest[a..b].to_string());
    }
    v
}

fn y_labels(svg: &str) -> Vec<String> {
    labels_at(svg, "x=\"50.0\"")
}

fn x_labels(svg: &str) -> Vec<String> {
    labels_at(svg, "y=\"222.0\"")
}

#[test]
fn points_step_line_and_circles() {
    let data = points("°F", vec![(mins(0), Some(20.0)), (mins(30), Some(22.0))]);
    let svg = render(&data, &view(1));
    assert_eq!(y_labels(&svg), ["20.0", "20.5", "21.0", "21.5", "22.0"]);
    assert_eq!(path_of(&svg, "line"), ["M56.0,200.0 H424.0 V12.0 H792.0"]);
    assert_eq!(svg.matches("<circle").count(), 2);
    assert!(svg.contains("<title>2026-11-08 00:00:00: 20 °F</title>"));
    assert!(svg.contains("<title>2026-11-08 00:30:00: 22 °F</title>"));
    assert!(svg.starts_with("<svg class=\"chart\" viewBox=\"0 0 800 240\" role=\"img\""));
}

#[test]
fn gap_breaks_the_path_and_now_ends_the_line() {
    let data = points(
        "",
        vec![
            (mins(0), Some(1.0)),
            (mins(10), None),
            (mins(20), Some(3.0)),
        ],
    );
    let mut v = view(1);
    v.now = mins(45);
    let svg = render(&data, &v);
    let d = &path_of(&svg, "line")[0];
    assert_eq!(d.matches('M').count(), 2, "{d}");
    assert!(d.ends_with("H608.0"), "{d}");
    // The first segment holds until the gap begins (56 + 736 / 6 = 178.7).
    assert!(d.contains("H178.7"), "{d}");
}

#[test]
fn y_ticks() {
    let labels = |lo: f64, hi: f64| {
        let data = points("", vec![(mins(0), Some(lo)), (mins(30), Some(hi))]);
        y_labels(&render(&data, &view(1)))
    };
    assert_eq!(labels(66.2, 69.8), ["66", "67", "68", "69", "70"]);
    assert_eq!(
        labels(0.125, 0.175),
        ["0.12", "0.13", "0.14", "0.15", "0.16", "0.17", "0.18"]
    );
    assert_eq!(labels(5.0, 5.0), ["4.0", "4.5", "5.0", "5.5", "6.0"]);
}

#[test]
fn x_ticks_by_range() {
    let data = points("", vec![(mins(0), Some(1.0)), (mins(30), Some(2.0))]);
    let day = x_labels(&render(&data, &view(24)));
    assert_eq!(&day[..3], ["00:00", "03:00", "06:00"]);
    assert_eq!(day.len(), 8);

    let week = x_labels(&render(&data, &view(24 * 7)));
    assert_eq!(week[0], "Nov 8");
    assert_eq!(week.len(), 7);

    // Across the DST change of 2026-11-01: every day tick is still at local midnight.
    let mut v = view(0);
    v.start = ts("2026-10-30T12:00:00Z");
    v.end = ts("2026-11-04T12:00:00Z");
    v.now = v.end;
    let ticks = x_ticks(&v, 86_400);
    assert_eq!(ticks.len(), 5);
    for t in ticks {
        let z = t.to_zoned(v.tz.clone());
        assert_eq!(z.strftime("%H:%M").to_string(), "00:00", "{z}");
    }
}

fn bucket(m0: i64, m1: i64, first: f64, last: f64, gap: bool) -> Bucket {
    Bucket {
        start: mins(m0),
        end: mins(m1),
        first,
        last,
        min: first.min(last),
        max: first.max(last),
        gap_after: gap,
    }
}

#[test]
fn buckets_have_rects_and_joins() {
    let data = ChartData::Buckets {
        unit: "°F".into(),
        buckets: vec![
            bucket(0, 20, 67.5, 68.1, false),
            bucket(20, 40, 68.0, 67.6, true),
            bucket(40, 60, 67.0, 67.2, false),
        ],
    };
    let svg = render(&data, &view(1));
    assert_eq!(svg.matches("<rect class=\"bk\"").count(), 3);
    assert!(svg.contains("<title>00:00\u{2013}00:20: 67.5\u{2013}68.1 °F</title>"));
    let d = &path_of(&svg, "line")[0];
    assert_eq!(d.matches('M').count(), 1, "only the first join: {d}");
}

#[test]
fn hourly_band_line_and_hits() {
    let hours: Vec<Stat> = (0..24)
        .map(|h| Stat {
            start: ts("2026-11-08T08:00:00Z") + SignedDuration::from_hours(h),
            mean: 67.8,
            min: 67.5,
            max: 68.1,
            secs: 3600.0,
        })
        .collect();
    let data = ChartData::Hourly {
        unit: "°F".into(),
        hours,
    };
    let svg = render(&data, &view(24));
    assert_eq!(path_of(&svg, "band").len(), 1);
    assert_eq!(path_of(&svg, "line").len(), 1);
    assert_eq!(svg.matches("<rect class=\"hit\"").count(), 24);
    assert!(svg.contains("Nov 8 00:00\u{2013}01:00: mean 67.8, 67.5\u{2013}68.1 °F"));
}

fn seg(m0: i64, m1: i64, state: &str) -> Segment {
    Segment {
        start: mins(m0),
        end: mins(m1),
        state: state.into(),
    }
}

fn seg_classes(svg: &str) -> Vec<&str> {
    svg.match_indices("<rect class=\"seg ")
        .map(|(i, m)| &svg[i + m.len()..i + m.len() + 2])
        .collect()
}

#[test]
fn timeline_classes_and_escaping() {
    let data = ChartData::Timeline {
        segments: vec![seg(0, 20, "heat"), seg(20, 40, "off"), seg(40, 60, "heat")],
    };
    let svg = render(&data, &view(1));
    assert_eq!(seg_classes(&svg), ["s0", "s1", "s0"]);
    assert!(svg.contains("heat: 00:00 \u{2013} 00:20 (20m)"));

    let data = ChartData::Timeline {
        segments: vec![seg(0, 60, "<b>&")],
    };
    let svg = render(&data, &view(1));
    assert!(svg.contains("&lt;b&gt;&amp;"));
    assert!(!svg.contains("<b>"));

    let nine: Vec<Segment> = (0..9)
        .map(|i| seg(i * 5, i * 5 + 5, &format!("st{i}")))
        .collect();
    let svg = render(&ChartData::Timeline { segments: nine }, &view(1));
    let classes = seg_classes(&svg);
    assert_eq!(classes[7], "s7");
    assert_eq!(classes[8], "s0");
}

#[test]
fn empty_message_and_no_script() {
    let svg = render(&ChartData::Empty, &view(1));
    assert!(svg.contains("No history recorded in this range."));
    assert!(svg.ends_with("</svg>"));
    let evil = points("<script>", vec![(mins(0), Some(1.0))]);
    let svg = render(&evil, &view(1));
    assert!(!svg.contains("<script"));
    assert!(svg.contains("&lt;script&gt;"));
    let svg = render(&points("", vec![(mins(0), None)]), &view(1));
    assert!(svg.contains("No history"));
}

#[test]
fn human_bytes_units() {
    assert_eq!(human_bytes(0), "0 B");
    assert_eq!(human_bytes(999), "999 B");
    assert_eq!(human_bytes(1_234), "1.2 kB");
    assert_eq!(human_bytes(12_345_678), "12.3 MB");
    assert_eq!(human_bytes(1_500_000_000), "1.5 GB");
    assert_eq!(human_bytes(999_999), "1.0 MB");
}

#[test]
fn timeline_shows_door_words() {
    let data = ChartData::Timeline {
        segments: vec![seg(0, 20, "on"), seg(20, 40, "off")],
    };
    let mut v = view(1);
    v.words = Some(("Open", "Closed"));
    let svg = render(&data, &v);
    assert!(svg.contains("Open") && svg.contains("Closed"), "{svg}");
    assert!(!svg.contains(">on<") && !svg.contains(">off<"), "{svg}");
}
