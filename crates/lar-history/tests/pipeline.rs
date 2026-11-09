//! The whole pipeline in one test: a real `StateMachine`, `Bus`, recorder task, `HistoryHandle`
//! and `SqliteHistory` (Phase 3 plan, card WI). Time is paused; the history thread is real.
#![cfg(feature = "sqlite")]

use std::sync::Arc;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use lar_core::{Bus, Clock, FakeClock, StateMachine, StateReader};
use lar_history::sqlite::SqliteHistory;
use lar_history::{
    ChartData, ChartQuery, HistoryHandle, HistoryStore, Page, Period, ReadingsQuery, Recorded,
    RecorderDeps, Rules, Sink, StatsQuery, Timings, hour_of, spawn,
};
use lar_plugin_api::{Attributes, EntityId};
use rusqlite::Connection;
use serde_json::json;
use tokio_util::sync::CancellationToken;

const START: &str = "2026-11-08T07:00:00Z";
const STEPS: u32 = 260; // 260 * 30 s = 2 h 10 min

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn attrs(v: serde_json::Value) -> Attributes {
    v.as_object().cloned().unwrap()
}

/// The sensor's value at step `i`: a slow ramp with two decimals.
fn ramp(i: u32) -> String {
    format!("{:.2}", 68.0 + f64::from(i) * 0.01)
}

/// Starts a recorder over `path`. Returns what a test needs to feed it and stop it.
fn start(
    path: &std::path::Path,
    clock: &Arc<FakeClock>,
    sm: &Arc<StateMachine>,
    bus: &Bus,
    cancel: &CancellationToken,
) -> tokio::task::JoinHandle<()> {
    let rules = Arc::new(Rules::default());
    let store = SqliteHistory::open(path).unwrap();
    let handle = Arc::new(HistoryHandle::spawn(Box::new(store), Arc::clone(&rules)));
    spawn(RecorderDeps {
        bus: bus.clone(),
        states: Arc::clone(sm) as Arc<dyn StateReader>,
        clock: Arc::clone(clock) as Arc<dyn Clock>,
        sink: handle as Arc<dyn Sink>,
        rules,
        timings: Timings::default(),
        cancel: cancel.clone(),
    })
}

fn all_readings(db: &mut SqliteHistory, id: &str) -> Vec<(Timestamp, Recorded)> {
    let page = db
        .readings(&ReadingsQuery {
            entity_id: id.into(),
            start: ts("2026-11-08T00:00:00Z"),
            end: ts("2026-11-09T00:00:00Z"),
            page: Page::Newest,
            limit: 10_000,
        })
        .unwrap();
    assert!(!page.earlier && !page.later);
    page.rows.into_iter().map(|r| (r.at, r.value)).collect()
}

#[tokio::test(start_paused = true)]
async fn two_hours_of_readings_survive_the_whole_pipeline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let clock = FakeClock::new(ts(START));
    let bus = Bus::new();
    let sm = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
    let cancel = CancellationToken::new();
    let task = start(&path, &clock, &sm, &bus, &cancel);

    let t = EntityId::new("sensor.t").unwrap();
    let s = EntityId::new("switch.s").unwrap();
    let t_attrs = attrs(json!({"state_class": "measurement", "unit_of_measurement": "°F"}));
    for i in 0..=STEPS {
        sm.set(&t, ramp(i), t_attrs.clone()).unwrap();
        if i % 40 == 0 {
            let state = if (i / 40) % 2 == 0 { "on" } else { "off" };
            sm.set(&s, state, Attributes::default()).unwrap();
        }
        if i < STEPS {
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    }
    let end = clock.now();
    assert_eq!(end, ts("2026-11-08T09:10:00Z"));
    let finals: Vec<_> = sm.all().iter().map(|a| (**a).clone()).collect();
    cancel.cancel();
    task.await.unwrap();

    // Reopened with no thread and no paused clock: what is on disk is what the user would see.
    let mut db = SqliteHistory::open(&path).unwrap();

    // Every published value is there, once, with its own time.
    let rows = all_readings(&mut db, "sensor.t");
    assert_eq!(rows.len(), STEPS as usize + 1);
    for (n, (at, value)) in rows.iter().rev().enumerate() {
        let n = u32::try_from(n).unwrap();
        assert_eq!(
            *at,
            ts(START) + SignedDuration::from_secs(i64::from(n) * 30)
        );
        let Recorded::Num(v) = value else {
            panic!("row {n} is not a number: {value:?}")
        };
        assert!(
            (v - ramp(n).parse::<f64>().unwrap()).abs() < 1e-9,
            "row {n}"
        );
    }

    // Hour 07:00 was packed at 08:01 and has an hourly row: the mean of its twelve 5-minute rows.
    let hour07 = ts("2026-11-08T07:00:00Z");
    let blocks: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM num_blocks WHERE hour = ?1",
            [hour_of(hour07.as_millisecond())],
            |r| r.get(0),
        )
        .unwrap();
    assert!(blocks >= 1, "hour 07:00 has a block");
    let stats = |db: &mut SqliteHistory, period, start: &str, end: &str| {
        db.statistics(&StatsQuery {
            entity_ids: vec!["sensor.t".into()],
            period,
            start: ts(start),
            end: ts(end),
        })
        .unwrap()
    };
    let hourly = stats(
        &mut db,
        Period::Hour,
        "2026-11-08T07:00:00Z",
        "2026-11-08T08:00:00Z",
    );
    let fives = stats(
        &mut db,
        Period::FiveMinutes,
        "2026-11-08T07:00:00Z",
        "2026-11-08T08:00:00Z",
    );
    assert_eq!(hourly[0].1.len(), 1);
    assert_eq!(fives[0].1.len(), 12);
    let mean_of_fives = fives[0].1.iter().map(|s| s.mean).sum::<f64>() / 12.0;
    assert!((hourly[0].1[0].mean - mean_of_fives).abs() < 1e-9);
    assert_eq!(hourly[0].1[0].start, hour07);

    // Nothing has been purged, so the raw window reaches back to any start: both a chart from the
    // first reading on and the default 24-hour chart show every reading as a point (D37).
    let chart_for = |db: &mut SqliteHistory, id: &str, start: Timestamp| {
        db.chart(&ChartQuery {
            entity_id: id.into(),
            start,
            end,
            now: end,
            width: 800,
        })
        .unwrap()
    };
    match chart_for(&mut db, "sensor.t", hour07).data {
        ChartData::Points { unit, points } => {
            assert_eq!(unit, "°F");
            // The range ends before the reading made at `end`.
            assert_eq!(points.len(), STEPS as usize);
        }
        other => panic!("expected Points, got {other:?}"),
    }
    match chart_for(&mut db, "sensor.t", end - SignedDuration::from_hours(24)).data {
        ChartData::Points { points, .. } => assert_eq!(points.len(), STEPS as usize),
        other => panic!("expected Points, got {other:?}"),
    }

    // The switch toggled every 20 minutes: seven segments, the last one open until `end`.
    let chart = chart_for(&mut db, "switch.s", end - SignedDuration::from_hours(24));
    let ChartData::Timeline { segments } = chart.data else {
        panic!("expected a Timeline")
    };
    assert_eq!(segments.len(), 7);
    for (n, seg) in segments.iter().enumerate() {
        assert_eq!(seg.state, if n % 2 == 0 { "on" } else { "off" });
        assert_eq!(
            seg.start,
            hour07 + SignedDuration::from_mins(20 * i64::try_from(n).unwrap())
        );
    }
    assert_eq!(segments[6].end, end);
    drop(db);

    // A second run on the same file, with the final states restored (a clean restart).
    let clock2 = FakeClock::new(end);
    let bus2 = Bus::new();
    let sm2 = Arc::new(StateMachine::new(bus2.clone(), clock2.clone()));
    sm2.restore(finals);
    let cancel2 = CancellationToken::new();
    let task2 = start(&path, &clock2, &sm2, &bus2, &cancel2);
    tokio::time::sleep(Duration::from_secs(120)).await;
    cancel2.cancel();
    task2.await.unwrap();

    let mut db = SqliteHistory::open(&path).unwrap();
    for id in ["sensor.t", "switch.s"] {
        let rows = all_readings(&mut db, id);
        let mut times: Vec<_> = rows.iter().map(|(at, _)| *at).collect();
        times.sort();
        let n = times.len();
        times.dedup();
        assert_eq!(times.len(), n, "{id}: a reading appears twice");
    }
    assert_eq!(all_readings(&mut db, "sensor.t").len(), STEPS as usize + 1);

    // After packing the open hour, no block holds a duplicate either.
    db.pack(hour_of(end.as_millisecond()) + 1).unwrap();
    let conn = Connection::open(&path).unwrap();
    let mut stmt = conn.prepare("SELECT hour, data FROM num_blocks").unwrap();
    let blocks: Vec<(i64, Vec<u8>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(blocks.len() >= 3, "hours 07, 08 and 09 are packed");
    for (hour, data) in blocks {
        let points = lar_history::codec::decode(hour, &data).unwrap();
        let mut times: Vec<_> = points.iter().map(|(t, _)| *t).collect();
        let n = times.len();
        times.sort_unstable();
        times.dedup();
        assert_eq!(times.len(), n, "hour {hour}: duplicate in a block");
    }
}
