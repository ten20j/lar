//! Time trigger tests (card S2): paused tokio time, `FakeClock`, `MemoryKv`.

use std::sync::Arc;
use std::time::Duration;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lar_automation::Templates;
use lar_automation::trigger::timer::MAX_SLEEP;
use lar_automation::trigger::{self, ArmCtx, NextSlot, TriggerEvent};
use lar_config::{Common, Trigger};
use lar_core::{Bus, FakeClock, Kv, MemoryKv, StateMachine};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const HOUR: Duration = Duration::from_secs(3600);

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

/// 12:00 in Los Angeles (PST) on Saturday 2026-11-07.
fn noon() -> Timestamp {
    ts("2026-11-07T20:00:00Z")
}

fn time_trigger(at: &[&str], weekday: &[&str]) -> Trigger {
    Trigger::Time {
        at: at.iter().map(|s| s.to_string()).collect(),
        weekday: weekday.iter().map(|s| s.to_string()).collect(),
        common: Common {
            id: None,
            enabled: true,
        },
    }
}

struct Rig {
    clock: Arc<FakeClock>,
    rx: mpsc::Receiver<TriggerEvent>,
    next: NextSlot,
    cancel: CancellationToken,
}

async fn rig_at(start: Timestamp, t: &Trigger, last_fire: Option<&str>) -> Rig {
    let clock = FakeClock::new(start);
    let tz = TimeZone::get("America/Los_Angeles").unwrap();
    let states = Arc::new(StateMachine::new(Bus::new(), clock.clone()));
    let kv = Arc::new(MemoryKv::default());
    if let Some(lf) = last_fire {
        kv.put("lar/last_fire/porch", lf.as_bytes().to_vec());
    }
    let cancel = CancellationToken::new();
    let ctx = ArmCtx {
        automation: "porch".into(),
        clock: clock.clone(),
        tz: tz.clone(),
        states: states.clone(),
        bus: Bus::new(),
        templates: Arc::new(Templates::new(clock.clone(), tz, states)),
        kv,
        location: None,
        cancel: cancel.clone(),
    };
    let (tx, rx) = mpsc::channel(16);
    let next = NextSlot::default();
    trigger::arm(t, 0, &ctx, tx, next.clone()).await.unwrap();
    let mut rig = Rig {
        clock,
        rx,
        next,
        cancel,
    };
    settle().await;
    // Keep the receiver usable for the first assertions.
    let _ = &mut rig;
    rig
}

async fn rig(t: &Trigger) -> Rig {
    rig_at(noon(), t, None).await
}

async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

async fn advance(d: Duration) {
    settle().await;
    tokio::time::advance(d).await;
    settle().await;
}

fn drain(rx: &mut mpsc::Receiver<TriggerEvent>) -> Vec<TriggerEvent> {
    let mut out = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        out.push(ev);
    }
    out
}

#[tokio::test(start_paused = true)]
async fn fires_at_deadline_and_again_24h_later() {
    let mut r = rig(&time_trigger(&["13:00"], &[])).await;
    assert_eq!(r.next.get(), Some(ts("2026-11-07T21:00:00Z")));
    advance(HOUR - Duration::from_secs(1)).await;
    assert!(drain(&mut r.rx).is_empty());
    advance(Duration::from_secs(1)).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1, "{evs:?}");
    let ev = &evs[0];
    assert_eq!(ev.scheduled, Some(ts("2026-11-07T21:00:00Z")));
    assert_eq!(ev.fired_at, ts("2026-11-07T21:00:00Z"));
    assert_eq!(ev.platform, "time");
    assert_eq!(ev.idx, 0);
    assert_eq!(ev.id, "0");
    assert_eq!(ev.summary, "time 13:00:00");
    assert_eq!(
        ev.vars,
        serde_json::json!({
            "platform": "time",
            "now": "2026-11-07T13:00:00-08:00",
            "id": "0",
            "idx": "0",
            "description": "time",
        })
    );
    assert_eq!(r.next.get(), Some(ts("2026-11-08T21:00:00Z")));
    advance(24 * HOUR).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].scheduled, Some(ts("2026-11-08T21:00:00Z")));
}

#[tokio::test(start_paused = true)]
async fn custom_id_is_carried() {
    let t = Trigger::Time {
        at: vec!["13:00".into()],
        weekday: vec![],
        common: Common {
            id: Some("lunch".into()),
            enabled: true,
        },
    };
    let mut r = rig(&t).await;
    advance(HOUR).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs[0].id, "lunch");
    assert_eq!(evs[0].vars["id"], "lunch");
}

#[tokio::test(start_paused = true)]
async fn jump_10min_past_gives_one_event_showing_lateness() {
    let mut r = rig(&time_trigger(&["13:00"], &[])).await;
    r.clock.jump(SignedDuration::from_secs(60 * 70));
    advance(MAX_SLEEP + Duration::from_secs(1)).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1, "{evs:?}");
    let late = evs[0].fired_at.duration_since(evs[0].scheduled.unwrap());
    assert!(late >= SignedDuration::from_secs(600), "{late:?}");
    advance(2 * HOUR).await;
    assert!(drain(&mut r.rx).is_empty());
}

#[tokio::test(start_paused = true)]
async fn jump_3h_past_gives_one_event_then_next_day() {
    let mut r = rig(&time_trigger(&["13:00"], &[])).await;
    r.clock.jump(SignedDuration::from_hours(3 + 1));
    advance(MAX_SLEEP + Duration::from_secs(1)).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1, "{evs:?}");
    let late = evs[0].fired_at.duration_since(evs[0].scheduled.unwrap());
    assert!(late >= SignedDuration::from_hours(3), "{late:?}");
    // Wall clock is now ~17:05; the next 13:00 is about 20 h away.
    advance(19 * HOUR).await;
    assert!(drain(&mut r.rx).is_empty());
    advance(2 * HOUR).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].scheduled, Some(ts("2026-11-08T21:00:00Z")));
}

#[tokio::test(start_paused = true)]
async fn backward_jump_does_not_fire_early_or_twice() {
    let mut r = rig(&time_trigger(&["13:00"], &[])).await;
    r.clock.jump(SignedDuration::from_hours(-1));
    advance(MAX_SLEEP + Duration::from_secs(1)).await;
    advance(HOUR).await;
    assert!(drain(&mut r.rx).is_empty());
    advance(HOUR + Duration::from_secs(10 * 60)).await;
    assert_eq!(drain(&mut r.rx).len(), 1);
    advance(3 * HOUR).await;
    assert!(drain(&mut r.rx).is_empty());
}

#[tokio::test(start_paused = true)]
async fn cancellation_stops_the_timer() {
    let mut r = rig(&time_trigger(&["13:00"], &[])).await;
    r.cancel.cancel();
    advance(48 * HOUR).await;
    assert!(drain(&mut r.rx).is_empty());
}

#[tokio::test(start_paused = true)]
async fn two_at_values_in_one_trigger() {
    let mut r = rig(&time_trigger(&["18:00", "13:00"], &[])).await;
    assert_eq!(r.next.get(), Some(ts("2026-11-07T21:00:00Z")));
    advance(HOUR).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].summary, "time 13:00:00");
    assert_eq!(r.next.get(), Some(ts("2026-11-08T02:00:00Z")));
    advance(5 * HOUR).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].scheduled, Some(ts("2026-11-08T02:00:00Z")));
    assert_eq!(evs[0].summary, "time 18:00:00");
    // Next is 13:00 tomorrow.
    assert_eq!(r.next.get(), Some(ts("2026-11-08T21:00:00Z")));
    advance(19 * HOUR).await;
    assert_eq!(drain(&mut r.rx).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn weekdays_skip_other_days() {
    // Saturday noon; only Monday counts.
    let mut r = rig(&time_trigger(&["13:00"], &["mon"])).await;
    assert_eq!(r.next.get(), Some(ts("2026-11-09T21:00:00Z")));
    advance(48 * HOUR).await;
    assert!(drain(&mut r.rx).is_empty());
    advance(HOUR).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].scheduled, Some(ts("2026-11-09T21:00:00Z")));
    // Next Monday, not Tuesday.
    assert_eq!(r.next.get(), Some(ts("2026-11-16T21:00:00Z")));
}

/// Lar starts at today 00:20 (PST), 2026-11-07.
fn just_after_midnight() -> Timestamp {
    ts("2026-11-07T08:20:00Z")
}

#[tokio::test(start_paused = true)]
async fn catch_up_after_missing_todays_midnight() {
    let t = time_trigger(&["00:00"], &[]);
    let mut r = rig_at(just_after_midnight(), &t, Some("2026-11-06T08:00:00Z")).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1, "{evs:?}");
    assert_eq!(evs[0].scheduled, Some(ts("2026-11-07T08:00:00Z")));
    assert_eq!(evs[0].fired_at, just_after_midnight());
    assert_eq!(r.next.get(), Some(ts("2026-11-08T08:00:00Z")));
    // The regular schedule continues with no duplicate.
    advance(24 * HOUR).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1, "{evs:?}");
    assert_eq!(evs[0].scheduled, Some(ts("2026-11-08T08:00:00Z")));
}

#[tokio::test(start_paused = true)]
async fn no_catch_up_when_last_fire_is_current() {
    let t = time_trigger(&["00:00"], &[]);
    let mut r = rig_at(just_after_midnight(), &t, Some("2026-11-07T08:00:00Z")).await;
    assert!(drain(&mut r.rx).is_empty());
    assert_eq!(r.next.get(), Some(ts("2026-11-08T08:00:00Z")));
}

#[tokio::test(start_paused = true)]
async fn no_catch_up_without_a_record() {
    let t = time_trigger(&["00:00"], &[]);
    let mut r = rig_at(just_after_midnight(), &t, None).await;
    assert!(drain(&mut r.rx).is_empty());
}

#[tokio::test(start_paused = true)]
async fn no_catch_up_from_an_unreadable_record() {
    let t = time_trigger(&["00:00"], &[]);
    let mut r = rig_at(just_after_midnight(), &t, Some("yesterday-ish")).await;
    assert!(drain(&mut r.rx).is_empty());
}

#[tokio::test(start_paused = true)]
async fn down_three_days_gives_one_event_for_the_latest_deadline() {
    let t = time_trigger(&["00:00"], &[]);
    let mut r = rig_at(just_after_midnight(), &t, Some("2026-11-04T08:00:00Z")).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1, "{evs:?}");
    assert_eq!(evs[0].scheduled, Some(ts("2026-11-07T08:00:00Z")));
}

#[tokio::test(start_paused = true)]
async fn very_old_record_is_bounded_to_the_window() {
    let t = time_trigger(&["00:00"], &[]);
    let mut r = rig_at(just_after_midnight(), &t, Some("2020-01-01T00:00:00Z")).await;
    let evs = drain(&mut r.rx);
    assert_eq!(evs.len(), 1, "{evs:?}");
    assert_eq!(evs[0].scheduled, Some(ts("2026-11-07T08:00:00Z")));
}

#[tokio::test(start_paused = true)]
async fn catch_up_respects_weekdays() {
    // Saturday 00:20; the trigger is Mon-only, last run was Monday: the missed
    // Monday-only deadlines are all before last_fire, so nothing is due.
    let t = time_trigger(&["00:00"], &["mon"]);
    let mut r = rig_at(just_after_midnight(), &t, Some("2026-11-02T08:00:00Z")).await;
    let evs = drain(&mut r.rx);
    // Monday 2026-11-02 is last_fire itself; Monday 11-09 is in the future.
    assert!(evs.is_empty(), "{evs:?}");
}

#[tokio::test(start_paused = true)]
async fn disabled_trigger_is_not_armed() {
    let t = Trigger::Time {
        at: vec!["13:00".into()],
        weekday: vec![],
        common: Common {
            id: None,
            enabled: false,
        },
    };
    let mut r = rig(&t).await;
    advance(48 * HOUR).await;
    assert!(drain(&mut r.rx).is_empty());
    assert_eq!(r.next.get(), None);
}

#[test]
fn validate_reports_bad_at_and_weekday() {
    use lar_automation::trigger::validate;
    assert!(validate(&time_trigger(&["0:00", "23:59:59"], &["mon", "sun"]), None).is_empty());
    let errs = validate(&time_trigger(&["25:00", "12:00"], &["funday"]), None);
    assert_eq!(errs.len(), 2, "{errs:?}");
    assert!(errs[0].contains("25:00"));
    assert!(errs[1].contains("funday"));
    assert_eq!(validate(&time_trigger(&[], &[]), None).len(), 1);
}
