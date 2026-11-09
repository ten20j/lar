//! Tests of the recorder task under paused time with a recording sink (Phase 3 plan, card WR).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use lar_config::{EntityRule, HistoryConfig};
use lar_core::{Bus, Clock, FakeClock, StateMachine, StateReader};
use lar_history::{BoxFuture, Op, RecorderDeps, Rules, Sink, Timings, hour_of, spawn};
use lar_plugin_api::{Attributes, EntityId};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug, PartialEq)]
enum Ev {
    Append(Vec<Op>),
    Pack(i64),
    Purge,
    Close,
}

/// Records every call with the fake clock's time; no thread.
struct RecSink {
    clock: Arc<FakeClock>,
    events: Mutex<Vec<(Timestamp, Ev)>>,
}

impl RecSink {
    fn push(&self, ev: Ev) {
        let at = self.clock.now();
        self.events.lock().unwrap().push((at, ev));
    }
    fn events(&self) -> Vec<(Timestamp, Ev)> {
        self.events.lock().unwrap().clone()
    }
    /// All ops appended so far.
    fn ops(&self) -> Vec<Op> {
        self.events()
            .into_iter()
            .flat_map(|(_, e)| match e {
                Ev::Append(ops) => ops,
                _ => Vec::new(),
            })
            .collect()
    }
    fn packs(&self) -> Vec<(Timestamp, i64)> {
        self.events()
            .into_iter()
            .filter_map(|(t, e)| match e {
                Ev::Pack(h) => Some((t, h)),
                _ => None,
            })
            .collect()
    }
    fn purges(&self) -> Vec<Timestamp> {
        self.events()
            .into_iter()
            .filter_map(|(t, e)| matches!(e, Ev::Purge).then_some(t))
            .collect()
    }
}

impl Sink for RecSink {
    fn append(&self, ops: Vec<Op>, _now: Timestamp) {
        self.push(Ev::Append(ops));
    }
    fn pack(&self, before_hour: i64) {
        self.push(Ev::Pack(before_hour));
    }
    fn purge(&self, _now: Timestamp) {
        self.push(Ev::Purge);
    }
    fn close(&self) -> BoxFuture<'_, ()> {
        self.push(Ev::Close);
        Box::pin(async {})
    }
}

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

struct Rig {
    clock: Arc<FakeClock>,
    sm: Arc<StateMachine>,
    sink: Arc<RecSink>,
    cancel: CancellationToken,
    handle: tokio::task::JoinHandle<()>,
}

/// Starts the task at 2026-11-08T07:58:00Z. Must be called inside a runtime.
fn rig(timings: Timings, rules: Rules) -> Rig {
    let clock = FakeClock::new(ts("2026-11-08T07:58:00Z"));
    let bus = Bus::new();
    let sm = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
    let sink = Arc::new(RecSink {
        clock: Arc::clone(&clock),
        events: Mutex::new(Vec::new()),
    });
    let cancel = CancellationToken::new();
    let handle = spawn(RecorderDeps {
        bus: bus.clone(),
        states: sm.clone(),
        clock: clock.clone(),
        sink: sink.clone(),
        rules: Arc::new(rules),
        timings,
        cancel: cancel.clone(),
    });
    Rig {
        clock,
        sm,
        sink,
        cancel,
        handle,
    }
}

/// Timings where only the named things happen soon; the rest are far away.
fn quiet() -> Timings {
    Timings {
        flush_every: Duration::from_secs(30 * 24 * 3600),
        pack_grace: Duration::from_secs(60),
        first_maintenance: Duration::from_secs(30 * 24 * 3600),
        purge_every: Duration::from_secs(24 * 3600),
    }
}

fn set(r: &Rig, id: &str, state: &str) {
    let attrs: Attributes = json!({"state_class": "measurement", "unit_of_measurement": "°C"})
        .as_object()
        .cloned()
        .unwrap();
    r.sm.set(&EntityId::new(id).unwrap(), state, attrs).unwrap();
}

async fn pause(secs: u64) {
    tokio::time::sleep(Duration::from_secs(secs)).await;
}

fn readings(ops: &[Op]) -> Vec<String> {
    ops.iter()
        .filter_map(|o| match o {
            Op::Reading { raw, .. } => raw.clone(),
            _ => None,
        })
        .collect()
}

fn stat_starts(ops: &[Op]) -> Vec<i64> {
    ops.iter()
        .filter_map(|o| match o {
            Op::Stat5m { start_s, .. } => Some(*start_s),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn subscribing_happens_inside_spawn() {
    let r = rig(Timings::default(), Rules::default());
    // The task has not run yet; the event is already on the bus.
    set(&r, "sensor.t", "20.5");
    pause(31).await;
    assert_eq!(readings(&r.sink.ops()), ["20.5"]);
    r.cancel.cancel();
    r.handle.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_reading_reaches_the_sink_at_the_first_flush() {
    let r = rig(Timings::default(), Rules::default());
    pause(10).await;
    set(&r, "sensor.t", "20.5");
    pause(19).await; // 07:58:29
    assert!(r.sink.events().is_empty(), "nothing before the flush");
    pause(2).await; // 07:58:31
    let events = r.sink.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, ts("2026-11-08T07:58:30Z"));
    assert_eq!(readings(&r.sink.ops()), ["20.5"]);
    r.cancel.cancel();
    r.handle.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_boundary_produces_a_stat_in_the_following_flush() {
    let r = rig(Timings::default(), Rules::default());
    pause(10).await;
    set(&r, "sensor.t", "20.5");
    pause(110).await; // 08:00:00 sharp is a tick; flush follows by 08:00:30
    pause(31).await;
    let want = ts("2026-11-08T07:55:00Z").as_second();
    assert_eq!(stat_starts(&r.sink.ops()), [want]);
    r.cancel.cancel();
    r.handle.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn maintenance_flushes_then_packs_then_purges_and_repeats_daily() {
    let timings = Timings {
        first_maintenance: Duration::from_secs(60),
        ..quiet()
    };
    let r = rig(timings, Rules::default());
    pause(10).await;
    set(&r, "sensor.t", "20.5");
    pause(51).await; // 07:59:01
    let events = r.sink.events();
    let t0 = ts("2026-11-08T07:59:00Z");
    assert_eq!(events.len(), 3, "{events:?}");
    assert!(matches!(events[0], (t, Ev::Append(_)) if t == t0));
    assert_eq!(events[1], (t0, Ev::Pack(hour_of(t0.as_millisecond()))));
    assert_eq!(events[2], (t0, Ev::Purge));
    // A day later: purge again at the same minute.
    pause(24 * 3600).await;
    let purges = r.sink.purges();
    assert_eq!(purges.len(), 2);
    assert_eq!(purges[1], ts("2026-11-09T07:59:00Z"));
    r.cancel.cancel();
    r.handle.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn pack_runs_at_the_hour_plus_grace_right_after_a_flush() {
    let r = rig(quiet(), Rules::default());
    pause(10).await;
    set(&r, "sensor.t", "20.5");
    pause(160).await; // 08:00:50, just before the pack
    set(&r, "sensor.t", "21.5");
    pause(20).await; // 08:01:10
    let packs = r.sink.packs();
    let t1 = ts("2026-11-08T08:01:00Z");
    assert_eq!(
        packs,
        [(t1, hour_of(ts("2026-11-08T08:00:00Z").as_millisecond()))]
    );
    // The flush comes first, at the same time.
    let events = r.sink.events();
    let i = events
        .iter()
        .position(|(_, e)| matches!(e, Ev::Pack(_)))
        .unwrap();
    assert!(matches!(&events[i - 1], (t, Ev::Append(ops)) if *t == t1 && !ops.is_empty()));
    // And again at 09:01:00.
    pause(3600).await;
    let packs = r.sink.packs();
    assert_eq!(packs.len(), 2);
    assert_eq!(packs[1].0, ts("2026-11-08T09:01:00Z"));
    assert_eq!(
        packs[1].1,
        hour_of(ts("2026-11-08T09:00:00Z").as_millisecond())
    );
    r.cancel.cancel();
    r.handle.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_clock_jump_closes_the_missed_windows_and_packs() {
    let r = rig(quiet(), Rules::default());
    pause(5).await;
    set(&r, "sensor.t", "20.5");
    r.clock.jump(SignedDuration::from_hours(3));
    pause(70).await;
    let starts = stat_starts(&r.sink.ops());
    let first = ts("2026-11-08T07:55:00Z").as_second();
    assert_eq!(starts[0], first);
    assert!(starts.len() >= 30, "{} windows", starts.len());
    assert!(
        starts.windows(2).all(|w| w[1] - w[0] == 300),
        "one row per missed window, in order"
    );
    let packs = r.sink.packs();
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].1, hour_of(r.clock.now().as_millisecond()));
    r.cancel.cancel();
    r.handle.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_lagged_bus_writes_a_gap_and_the_current_states() {
    let r = rig(Timings::default(), Rules::default());
    pause(1).await; // the task has started and seen no states
    for i in 0..2000 {
        set(&r, "sensor.t", &format!("{}.5", i % 50 + 100 * (i % 2)));
    }
    let last = r.sm.get("sensor.t").unwrap().state.clone();
    pause(31).await;
    let ops = r.sink.ops();
    assert!(
        ops.iter().any(|o| matches!(o, Op::Gap { .. })),
        "a gap row: {ops:?}"
    );
    assert!(matches!(ops[0], Op::Gap { .. }), "the gap comes first");
    assert!(
        matches!(&ops[1], Op::Reading { raw: Some(raw), .. } if *raw == last),
        "then the current state"
    );
    r.cancel.cancel();
    r.handle.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn cancel_appends_the_partial_window_and_held_readings_then_closes() {
    let mut c = HistoryConfig::default();
    c.entities.insert(
        "sensor.t".into(),
        EntityRule {
            exclude: None,
            keep_raw: None,
            min_interval: Some(Duration::from_secs(600)),
            min_change: None,
        },
    );
    let r = rig(quiet(), Rules::from_config(&c).unwrap());
    pause(1).await;
    set(&r, "sensor.t", "20");
    pause(20).await;
    set(&r, "sensor.t", "21"); // held: the last save was under 600 s ago
    pause(4).await;
    assert!(r.sink.events().is_empty());
    let cancelled_at = r.clock.now();
    r.cancel.cancel();
    r.handle.await.unwrap();
    let events = r.sink.events();
    assert_eq!(events.len(), 2, "{events:?}");
    let Ev::Append(ops) = &events[0].1 else {
        panic!("first event is the append: {events:?}");
    };
    assert_eq!(readings(ops), ["20", "21"]);
    assert_eq!(stat_starts(ops), [ts("2026-11-08T07:55:00Z").as_second()]);
    assert_eq!(events[1].1, Ev::Close);
    assert!(events[1].0.duration_since(cancelled_at) < SignedDuration::from_secs(1));
}
