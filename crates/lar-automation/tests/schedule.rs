//! Tests for DST-safe schedule math (card B1).

use jiff::{Timestamp, civil::Weekday, tz::TimeZone};
use lar_automation::{DailyAt, ScheduleError, next_fire};

fn tz(name: &str) -> TimeZone {
    TimeZone::get(name).unwrap()
}

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn spec(at: &str, wd: &[&str]) -> DailyAt {
    let wd: Vec<String> = wd.iter().map(|s| s.to_string()).collect();
    DailyAt::parse(at, &wd).unwrap()
}

#[test]
fn table() {
    let la = "America/Los_Angeles";
    #[rustfmt::skip]
    type Case = (u8, &'static str, &'static [&'static str], &'static str, &'static str, &'static str);
    let cases: [Case; 14] = [
        (
            1,
            "00:00",
            &[],
            la,
            "2026-11-07T20:00:00Z",
            "2026-11-08T08:00:00Z",
        ),
        (
            2,
            "00:00",
            &[],
            la,
            "2026-11-08T08:00:00Z",
            "2026-11-09T08:00:00Z",
        ),
        (
            3,
            "00:00",
            &[],
            la,
            "2027-03-13T20:00:00Z",
            "2027-03-14T08:00:00Z",
        ),
        (
            4,
            "00:00",
            &[],
            la,
            "2027-03-14T08:00:00Z",
            "2027-03-15T07:00:00Z",
        ),
        (
            5,
            "00:00",
            &[],
            la,
            "2026-10-31T19:00:00Z",
            "2026-11-01T07:00:00Z",
        ),
        (
            6,
            "00:00",
            &[],
            la,
            "2026-11-01T07:00:00Z",
            "2026-11-02T08:00:00Z",
        ),
        (
            7,
            "02:30",
            &[],
            la,
            "2027-03-14T08:00:00Z",
            "2027-03-14T10:30:00Z",
        ),
        (
            8,
            "02:30",
            &[],
            la,
            "2027-03-14T10:30:00Z",
            "2027-03-15T09:30:00Z",
        ),
        (
            9,
            "01:30",
            &[],
            la,
            "2026-11-01T07:00:00Z",
            "2026-11-01T08:30:00Z",
        ),
        (
            10,
            "01:30",
            &[],
            la,
            "2026-11-01T08:30:00Z",
            "2026-11-02T09:30:00Z",
        ),
        (
            11,
            "00:00",
            &["mon"],
            la,
            "2026-11-07T20:00:00Z",
            "2026-11-09T08:00:00Z",
        ),
        (
            12,
            "00:00",
            &[],
            la,
            "2026-12-31T20:00:00Z",
            "2027-01-01T08:00:00Z",
        ),
        (
            13,
            "12:00",
            &[],
            la,
            "2028-02-28T20:00:00Z",
            "2028-02-29T20:00:00Z",
        ),
        (
            14,
            "00:00",
            &[],
            "UTC",
            "2026-11-07T23:59:59Z",
            "2026-11-08T00:00:00Z",
        ),
    ];
    for (n, at, wd, zone, after, want) in cases {
        let got = next_fire(&spec(at, wd), &tz(zone), ts(after));
        assert_eq!(got, ts(want), "case {n}");
    }
}

#[test]
fn santiago_midnight_gap_fires_once_at_01() {
    let zone = tz("America/Santiago");
    let date = jiff::civil::date(2026, 9, 6);
    // Fail loudly if the tz database no longer has a gap at 00:00 on this date.
    let amb = zone.to_ambiguous_timestamp(date.at(0, 0, 0, 0));
    assert!(
        matches!(amb.offset(), jiff::tz::AmbiguousOffset::Gap { .. }),
        "00:00 on 2026-09-06 is no longer in a gap"
    );

    let s = spec("00:00", &[]);
    let after = zone
        .to_zoned(date.yesterday().unwrap().at(12, 0, 0, 0))
        .unwrap();
    let fire = next_fire(&s, &zone, after.timestamp());
    let local = fire.to_zoned(zone.clone());
    assert_eq!(local.date(), date);
    assert_eq!((local.hour(), local.minute()), (1, 0));
    // Exactly once that day: the next fire is the following local midnight.
    let next = next_fire(&s, &zone, fire).to_zoned(zone.clone());
    assert_eq!(next.date(), date.tomorrow().unwrap());
    assert_eq!((next.hour(), next.minute()), (0, 0));
}

#[test]
fn sweep_one_fire_per_day() {
    for name in [
        "America/Los_Angeles",
        "America/Santiago",
        "Australia/Lord_Howe",
    ] {
        let zone = tz(name);
        for at in ["00:00", "01:30", "02:30"] {
            let s = spec(at, &[]);
            let mut after = zone
                .to_zoned(jiff::civil::date(2025, 12, 31).at(12, 0, 0, 0))
                .unwrap()
                .timestamp();
            let mut prev: Option<Timestamp> = None;
            let mut date = jiff::civil::date(2026, 1, 1);
            let end = jiff::civil::date(2029, 1, 1);
            while date < end {
                let fire = next_fire(&s, &zone, after);
                assert!(fire > after, "{name} {at} {date}");
                let local = fire.to_zoned(zone.clone()).date();
                assert_eq!(local, date, "{name} {at}: one fire per local date");
                if let Some(p) = prev {
                    let hours = (fire.as_second() - p.as_second()) as f64 / 3600.0;
                    assert!(
                        (22.0..=26.0).contains(&hours),
                        "{name} {at} {date}: {hours} h apart"
                    );
                }
                prev = Some(fire);
                after = fire;
                date = date.tomorrow().unwrap();
            }
        }
    }
}

#[test]
fn parse_valid_times() {
    for (s, h, m, sec) in [
        ("7:05", 7, 5, 0),
        ("07:05", 7, 5, 0),
        ("07:05:09", 7, 5, 9),
        ("0:00", 0, 0, 0),
        ("23:59:59", 23, 59, 59),
    ] {
        let d = DailyAt::parse(s, &[]).unwrap();
        assert_eq!(d.time, jiff::civil::time(h, m, sec, 0), "{s}");
        assert!(d.weekdays.is_empty());
    }
}

#[test]
fn parse_invalid_times() {
    for s in [
        "7:5",
        "24:00",
        "07:60",
        "07:05:9",
        "07:05:60",
        "",
        "7",
        "07",
        "007:05",
        "07:05:09:01",
        "ab:cd",
        "-1:00",
        "+7:05",
        " 7:05",
        "7:05 ",
        "07-05",
        "7:005",
    ] {
        match DailyAt::parse(s, &[]) {
            Err(ScheduleError::BadTime(bad)) => assert_eq!(bad, s),
            other => panic!("{s:?} should be BadTime, got {other:?}"),
        }
    }
    let msg = DailyAt::parse("24:00", &[]).unwrap_err().to_string();
    assert!(msg.contains("24:00"));
}

#[test]
fn parse_weekdays() {
    let all: Vec<String> = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let d = DailyAt::parse("07:00", &all).unwrap();
    assert_eq!(
        d.weekdays,
        vec![
            Weekday::Monday,
            Weekday::Tuesday,
            Weekday::Wednesday,
            Weekday::Thursday,
            Weekday::Friday,
            Weekday::Saturday,
            Weekday::Sunday
        ]
    );
    let dup = DailyAt::parse("07:00", &["mon".into(), "mon".into(), "fri".into()]).unwrap();
    assert_eq!(dup.weekdays, vec![Weekday::Monday, Weekday::Friday]);

    for bad in ["Mon", "MON", "monday", "", "mo", " mon"] {
        match DailyAt::parse("07:00", &["tue".into(), bad.into()]) {
            Err(ScheduleError::BadWeekday(b)) => assert_eq!(b, bad),
            other => panic!("{bad:?} should be BadWeekday, got {other:?}"),
        }
    }
}

#[test]
fn weekday_filter_skips_to_allowed_day() {
    let s = spec("08:00", &["wed", "fri"]);
    let utc = tz("UTC");
    // 2026-11-07 is a Saturday; next Wednesday is the 11th.
    assert_eq!(
        next_fire(&s, &utc, ts("2026-11-07T09:00:00Z")),
        ts("2026-11-11T08:00:00Z")
    );
    // Same weekday, already past: a full week for a single-day spec.
    let w = spec("08:00", &["wed"]);
    assert_eq!(
        next_fire(&w, &utc, ts("2026-11-11T08:00:00Z")),
        ts("2026-11-18T08:00:00Z")
    );
}
