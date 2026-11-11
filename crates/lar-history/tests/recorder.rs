//! Tests of the pure recorder (Phase 3 plan, card RE).

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lar_config::KeepRaw;
use lar_history::recorder::{Recorder, classify, has_statistics};
use lar_history::rules::EntityRules;
use lar_history::{Op, SeriesKey, SeriesKind};
use lar_plugin_api::{Attributes, EntityId, State};
use serde_json::json;

/// 2026-11-08T00:00:00Z in epoch milliseconds (aligned to a day, so to 5 minutes).
fn base_ms() -> i64 {
    "2026-11-08T00:00:00Z"
        .parse::<Timestamp>()
        .unwrap()
        .as_millisecond()
}

fn at(secs: i64) -> Timestamp {
    Timestamp::from_millisecond(base_ms() + secs * 1000).unwrap()
}

fn attrs(v: serde_json::Value) -> Attributes {
    v.as_object().cloned().unwrap()
}

fn st(id: &str, state: &str, a: serde_json::Value, secs: i64) -> Arc<State> {
    Arc::new(State {
        entity_id: EntityId::new(id).unwrap(),
        state: state.into(),
        attributes: attrs(a),
        last_changed: at(secs),
        last_updated: at(secs),
    })
}

/// A measurement sensor in °C.
fn temp(state: &str, secs: i64) -> Arc<State> {
    st(
        "sensor.t",
        state,
        json!({"state_class": "measurement", "unit_of_measurement": "°C"}),
        secs,
    )
}

fn rules(min_interval_s: u64, min_change: f64) -> Recorder {
    Recorder::new(Box::new(move |_| EntityRules {
        exclude: false,
        keep_raw: KeepRaw::Forever,
        min_interval: Duration::from_secs(min_interval_s),
        min_change,
    }))
}

fn key(id: &str, unit: &str) -> SeriesKey {
    SeriesKey {
        entity_id: id.into(),
        kind: SeriesKind::Numeric,
        unit: unit.into(),
    }
}

fn reading(unit: &str, secs: i64, raw: Option<&str>) -> Op {
    Op::Reading {
        key: key("sensor.t", unit),
        at_ms: base_ms() + secs * 1000,
        raw: raw.map(str::to_owned),
    }
}

fn stat(unit: &str, start_s: i64, mean: f64, min: f64, max: f64, secs: f64) -> Op {
    Op::Stat5m {
        key: key("sensor.t", unit),
        start_s: base_ms() / 1000 + start_s,
        mean,
        min,
        max,
        secs,
    }
}

#[test]
fn t01_classify() {
    let k = classify(&st("sensor.x", "1", json!({"state_class": "total"}), 0));
    assert_eq!((k.kind, k.unit.as_str()), (SeriesKind::Numeric, ""));
    let k = classify(&st(
        "sensor.x",
        "1",
        json!({"unit_of_measurement": "°F"}),
        0,
    ));
    assert_eq!((k.kind, k.unit.as_str()), (SeriesKind::Numeric, "°F"));
    let k = classify(&st("number.x", "1", json!({"unit_of_measurement": "%"}), 0));
    assert_eq!((k.kind, k.unit.as_str()), (SeriesKind::Numeric, "%"));
    let k = classify(&st(
        "climate.x",
        "heat",
        json!({"unit_of_measurement": "°C"}),
        0,
    ));
    assert_eq!((k.kind, k.unit.as_str()), (SeriesKind::Text, ""));
    let k = classify(&st("sensor.x", "on", json!({}), 0));
    assert_eq!((k.kind, k.unit.as_str()), (SeriesKind::Text, ""));
    assert!(has_statistics(&temp("1", 0)));
    assert!(!has_statistics(&st(
        "sensor.x",
        "1",
        json!({"state_class": "total"}),
        0
    )));
}

#[test]
fn t02_text_changes_only() {
    let mut r = rules(0, 0.0);
    let a = st("switch.s", "on", json!({}), 0);
    let b = st("switch.s", "on", json!({"x": 1}), 10);
    let c = st("switch.s", "off", json!({"x": 1}), 20);
    let mut ops = r.on_change(&a);
    ops.extend(r.on_change(&b));
    ops.extend(r.on_change(&c));
    let k = SeriesKey {
        entity_id: "switch.s".into(),
        kind: SeriesKind::Text,
        unit: String::new(),
    };
    assert_eq!(
        ops,
        vec![
            Op::Text {
                key: k.clone(),
                at_ms: base_ms(),
                state: a
            },
            Op::Text {
                key: k,
                at_ms: base_ms() + 20_000,
                state: c
            },
        ]
    );
}

#[test]
fn t03_numeric_attribute_only_change() {
    let mut r = rules(0, 0.0);
    let mut ops = r.on_change(&st(
        "sensor.t",
        "20.5",
        json!({"unit_of_measurement": "°C"}),
        0,
    ));
    ops.extend(r.on_change(&st(
        "sensor.t",
        "20.5",
        json!({"unit_of_measurement": "°C", "n": 2}),
        5,
    )));
    assert_eq!(ops, vec![reading("°C", 0, Some("20.5"))]);
}

#[test]
fn t04_gap_between_readings() {
    let mut r = rules(0, 0.0);
    let mut ops = Vec::new();
    for (s, secs) in [("20.5", 0), ("unavailable", 1), ("21", 2)] {
        ops.extend(r.on_change(&temp(s, secs)));
    }
    let ops: Vec<_> = ops
        .into_iter()
        .filter(|o| matches!(o, Op::Reading { .. }))
        .collect();
    assert_eq!(
        ops,
        vec![
            reading("°C", 0, Some("20.5")),
            reading("°C", 1, None),
            reading("°C", 2, Some("21")),
        ]
    );
}

fn plain(state: &str, secs: i64) -> Arc<State> {
    st(
        "sensor.t",
        state,
        json!({"unit_of_measurement": "°C"}),
        secs,
    )
}

#[test]
fn t05_min_change() {
    let mut r = rules(0, 0.5);
    let mut ops = Vec::new();
    for (i, s) in ["20.0", "20.3", "20.6", "20.2"].into_iter().enumerate() {
        ops.extend(r.on_change(&plain(s, i as i64)));
    }
    assert_eq!(
        ops,
        vec![
            reading("°C", 0, Some("20.0")),
            reading("°C", 2, Some("20.6"))
        ]
    );
}

#[test]
fn t06_min_interval_releases_newest_with_own_time() {
    let mut r = rules(10, 0.0);
    let mut ops = Vec::new();
    for (i, s) in ["20", "21", "22", "23"].into_iter().enumerate() {
        ops.extend(r.on_change(&plain(s, i as i64)));
    }
    assert_eq!(ops, vec![reading("°C", 0, Some("20"))]);
    assert!(r.tick(at(5)).is_empty());
    assert_eq!(r.tick(at(13)), vec![reading("°C", 3, Some("23"))]);
}

#[test]
fn t07_gap_releases_held_first() {
    let mut r = rules(10, 0.0);
    let mut ops = Vec::new();
    for (s, secs) in [("20", 0), ("21", 1), ("unavailable", 2)] {
        ops.extend(r.on_change(&plain(s, secs)));
    }
    assert_eq!(
        ops,
        vec![
            reading("°C", 0, Some("20")),
            reading("°C", 1, Some("21")),
            reading("°C", 2, None),
        ]
    );
}

#[test]
fn t08_interval_and_change_together() {
    let mut r = rules(10, 0.5);
    let mut ops = Vec::new();
    for (s, secs) in [("20.0", 0), ("20.6", 1), ("20.1", 2)] {
        ops.extend(r.on_change(&plain(s, secs)));
    }
    ops.extend(r.tick(at(15)));
    assert_eq!(ops, vec![reading("°C", 0, Some("20.0"))]);
}

fn only_stats(ops: Vec<Op>) -> Vec<Op> {
    ops.into_iter()
        .filter(|o| matches!(o, Op::Stat5m { .. }))
        .collect()
}

#[test]
fn t09_time_weighted_window_with_gap() {
    let mut r = rules(0, 0.0);
    r.start(at(0), &[temp("20", 0)]);
    r.on_change(&temp("22", 60));
    r.on_change(&temp("unavailable", 120));
    r.on_change(&temp("21", 240));
    assert_eq!(
        r.tick(at(300)),
        vec![stat("°C", 0, 21.0, 20.0, 22.0, 180.0)]
    );
}

fn steady(r: &mut Recorder) {
    r.start(at(0), &[temp("20", 0)]);
}

#[test]
fn t10_four_rows_in_twenty_minutes() {
    let mut r = rules(0, 0.0);
    steady(&mut r);
    let mut ops = Vec::new();
    for i in 1..=4 {
        ops.extend(r.tick(at(i * 300)));
    }
    let want: Vec<_> = (0..4)
        .map(|i| stat("°C", i * 300, 20.0, 20.0, 20.0, 300.0))
        .collect();
    assert_eq!(ops, want);
}

#[test]
fn t11_eight_hours_gives_96_rows() {
    let mut r = rules(0, 0.0);
    steady(&mut r);
    assert!(r.tick(at(0)).is_empty());
    let ops = only_stats(r.tick(at(8 * 3600)));
    assert_eq!(ops.len(), 96);
    assert_eq!(ops[95], stat("°C", 95 * 300, 20.0, 20.0, 20.0, 300.0));
}

#[test]
fn t12_thirty_hours_skips_to_now() {
    let mut r = rules(0, 0.0);
    steady(&mut r);
    assert_eq!(r.tick(at(300)).len(), 1);
    let far = 300 + 30 * 3600;
    assert_eq!(
        r.tick(at(far)),
        vec![stat("°C", 300, 20.0, 20.0, 20.0, 300.0)]
    );
    assert_eq!(
        r.tick(at(far + 300)),
        vec![stat("°C", far, 20.0, 20.0, 20.0, 300.0)]
    );
}

#[test]
fn t13_finish_saves_partial_window() {
    let mut r = rules(0, 0.0);
    steady(&mut r);
    assert_eq!(
        r.finish(at(90)),
        vec![stat("°C", 0, 20.0, 20.0, 20.0, 90.0)]
    );
}

#[test]
fn t13b_finish_saves_held_reading() {
    let mut r = rules(10, 0.0);
    let mut ops = r.on_change(&plain("20", 0));
    ops.extend(r.on_change(&plain("21", 1)));
    ops.extend(r.finish(at(2)));
    assert_eq!(
        ops,
        vec![reading("°C", 0, Some("20")), reading("°C", 1, Some("21"))]
    );
}

#[test]
fn t14_unit_change_starts_a_new_series() {
    let mut r = rules(0, 0.0);
    let mut ops = r.on_change(&temp("20", 0));
    let f = st(
        "sensor.t",
        "68",
        json!({"state_class": "measurement", "unit_of_measurement": "°F"}),
        120,
    );
    ops.extend(r.on_change(&f));
    assert_eq!(
        ops,
        vec![
            reading("°C", 0, Some("20")),
            stat("°C", 0, 20.0, 20.0, 20.0, 120.0),
            reading("°F", 120, Some("68")),
        ]
    );
    // The °F window is fresh.
    assert_eq!(
        r.tick(at(300)),
        vec![stat("°F", 0, 68.0, 68.0, 68.0, 180.0)]
    );
}

#[test]
fn t15_excluded_entity() {
    let mut r = Recorder::new(Box::new(|_| EntityRules {
        exclude: true,
        keep_raw: KeepRaw::Forever,
        min_interval: Duration::ZERO,
        min_change: 0.0,
    }));
    assert!(r.start(at(0), &[temp("20", 0)]).is_empty());
    assert!(r.on_change(&temp("21", 10)).is_empty());
    assert!(r.tick(at(600)).is_empty());
    assert!(r.finish(at(700)).is_empty());
    assert_eq!(r.tracked(), 0);
}

#[test]
fn t16_start_offers_restored_states() {
    let mut r = rules(10, 0.0);
    let text = st("switch.s", "on", json!({}), -3600);
    let ops = r.start(at(60), &[text.clone(), temp("20", -600)]);
    let tk = SeriesKey {
        entity_id: "switch.s".into(),
        kind: SeriesKind::Text,
        unit: String::new(),
    };
    assert_eq!(
        ops,
        vec![
            Op::Text {
                key: tk,
                at_ms: base_ms() - 3_600_000,
                state: text
            },
            reading("°C", -600, Some("20")),
        ]
    );
    assert_eq!(r.tracked(), 2);
    // The window opened at `now`, so it covers 60 s to 300 s.
    assert_eq!(
        r.tick(at(300)),
        vec![stat("°C", 0, 20.0, 20.0, 20.0, 240.0)]
    );
}

#[test]
fn t17_resync_gap_then_changes_only() {
    let mut r = rules(0, 0.0);
    let sw = st("switch.s", "on", json!({}), 0);
    r.on_change(&sw);
    r.on_change(&plain("20", 100));
    let sw2 = st("switch.s", "off", json!({}), 200);
    let ops = r.resync(at(300), &[sw.clone(), sw2.clone(), plain("20", 100)]);
    let tk = SeriesKey {
        entity_id: "switch.s".into(),
        kind: SeriesKind::Text,
        unit: String::new(),
    };
    // `sw` repeats an old state string and is dropped only if it matches the last
    // one offered; the list here ends on "off", so the final "on" is a change back.
    assert_eq!(
        ops[0],
        Op::Gap {
            from_ms: base_ms() + 100_000,
            to_ms: base_ms() + 300_000
        }
    );
    assert_eq!(
        ops[1..],
        [Op::Text {
            key: tk.clone(),
            at_ms: base_ms() + 200_000,
            state: sw2
        },]
    );
    // A second resync with nothing new adds only the gap, counted from the first one.
    let ops = r.resync(at(400), &[]);
    assert_eq!(
        ops,
        vec![Op::Gap {
            from_ms: base_ms() + 300_000,
            to_ms: base_ms() + 400_000
        }]
    );
}

#[test]
fn t18_no_state_class_means_no_statistics() {
    let mut r = rules(0, 0.0);
    let p = |s: &str, secs| {
        st(
            "sensor.progress",
            s,
            json!({"unit_of_measurement": "%"}),
            secs,
        )
    };
    let mut ops = r.on_change(&p("10", 0));
    ops.extend(r.on_change(&p("20", 400)));
    ops.extend(r.tick(at(900)));
    ops.extend(r.finish(at(1000)));
    assert_eq!(ops.len(), 2);
    assert!(ops.iter().all(|o| matches!(o, Op::Reading { .. })));
}

/// A device that drops off sends `unavailable` without its unit or `state_class`: it stays a gap
/// in the numeric series, and the statistics window counts it as a gap.
#[test]
fn t19_unavailable_without_attributes_stays_in_the_numeric_series() {
    let mut r = rules(0, 0.0);
    let mut ops = r.start(at(0), &[temp("20", 0)]);
    ops.extend(r.on_change(&st("sensor.t", "unavailable", json!({}), 60)));
    ops.extend(r.on_change(&temp("22", 240)));
    ops.extend(r.tick(at(300)));
    assert_eq!(
        ops,
        vec![
            reading("°C", 0, Some("20")),
            reading("°C", 60, None),
            reading("°C", 240, Some("22")),
            stat("°C", 0, 21.0, 20.0, 22.0, 120.0),
        ]
    );
    assert_eq!(r.tracked(), 1);
}

/// Before an entity has had a real state, an availability gap records nothing.
#[test]
fn t20_unavailable_before_any_state_records_nothing() {
    let mut r = rules(0, 0.0);
    let ops = r.start(at(0), &[st("sensor.t", "unavailable", json!({}), 0)]);
    assert_eq!(ops, vec![]);
    assert_eq!(r.tracked(), 0);
    let ops = r.on_change(&temp("20", 30));
    assert_eq!(ops, vec![reading("°C", 30, Some("20"))]);
}

/// `unknown` then `unavailable` is one gap, not two rows.
#[test]
fn t21_a_gap_after_a_gap_adds_nothing() {
    let mut r = rules(0, 0.0);
    let mut ops = r.on_change(&temp("20", 0));
    ops.extend(r.on_change(&temp("unknown", 10)));
    ops.extend(r.on_change(&temp("unavailable", 20)));
    ops.extend(r.on_change(&temp("21", 30)));
    assert_eq!(
        ops,
        vec![
            reading("°C", 0, Some("20")),
            reading("°C", 10, None),
            reading("°C", 30, Some("21")),
        ]
    );
}
