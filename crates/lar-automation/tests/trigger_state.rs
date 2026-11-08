//! State and numeric_state trigger tests (card S1): paused tokio time, `FakeClock`, a real
//! `StateMachine` publishing on a real `Bus`.

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_automation::Templates;
use lar_automation::trigger::{self, ArmCtx, NextSlot, TriggerEvent};
use lar_config::{Common, DurationSpec, Trigger};
use lar_core::{Bus, FakeClock, MemoryKv, StateMachine};
use lar_plugin_api::{Attributes, EntityId};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const X: &str = "sensor.x";

fn noon() -> Timestamp {
    "2026-11-07T20:00:00Z".parse().unwrap()
}

fn common() -> Common {
    Common {
        id: None,
        enabled: true,
    }
}

fn opts(items: &[&str]) -> Vec<Option<String>> {
    items.iter().map(|s| Some(s.to_string())).collect()
}

/// A state trigger on `sensor.x`; tests override fields with struct update syntax.
fn state_trigger() -> Trigger {
    Trigger::State {
        entity_id: vec![X.into()],
        attribute: None,
        from: None,
        to: None,
        not_from: vec![],
        not_to: vec![],
        for_: None,
        common: common(),
    }
}

fn numeric(above: Option<f64>, below: Option<f64>) -> Trigger {
    Trigger::NumericState {
        entity_id: vec![X.into()],
        attribute: None,
        value_template: None,
        above,
        below,
        for_: None,
        common: common(),
    }
}

/// A state trigger with some fields overridden (enum variants have no `..base` syntax).
macro_rules! st {
    ($($f:ident : $v:expr),* $(,)?) => {{
        let mut t = state_trigger();
        #[allow(unused_variables)]
        if let Trigger::State { $($f,)* .. } = &mut t {
            $(*$f = $v;)*
        }
        t
    }};
}

/// A numeric_state trigger with some fields overridden.
macro_rules! nm {
    ($($f:ident : $v:expr),* $(,)?) => {{
        let mut t = numeric(None, None);
        if let Trigger::NumericState { $($f,)* .. } = &mut t {
            $(*$f = $v;)*
        }
        t
    }};
}

struct Rig {
    sm: Arc<StateMachine>,
    rx: mpsc::Receiver<TriggerEvent>,
    cancel: CancellationToken,
}

async fn rig_cap(t: &Trigger, cap: usize) -> Rig {
    let clock = FakeClock::new(noon());
    let tz = TimeZone::get("America/Los_Angeles").unwrap();
    let bus = Bus::new();
    let sm = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
    let cancel = CancellationToken::new();
    let ctx = ArmCtx {
        automation: "t".into(),
        clock: clock.clone(),
        tz: tz.clone(),
        states: sm.clone(),
        bus,
        templates: Arc::new(Templates::new(clock.clone(), tz, sm.clone())),
        kv: Arc::new(MemoryKv::default()),
        location: None,
        cancel: cancel.clone(),
    };
    let (tx, rx) = mpsc::channel(cap);
    trigger::arm(t, 3, &ctx, tx, NextSlot::default())
        .await
        .unwrap();
    Rig { sm, rx, cancel }
}

async fn rig(t: &Trigger) -> Rig {
    rig_cap(t, 16).await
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

impl Rig {
    async fn set(&self, id: &str, state: &str) {
        self.set_attrs(id, state, json!({})).await;
    }

    async fn set_attrs(&self, id: &str, state: &str, attrs: Value) {
        let attrs: Attributes = attrs.as_object().unwrap().clone();
        self.sm
            .set(&EntityId::new(id).unwrap(), state, attrs)
            .unwrap();
        settle().await;
    }

    fn events(&mut self) -> Vec<TriggerEvent> {
        let mut out = vec![];
        while let Ok(e) = self.rx.try_recv() {
            out.push(e);
        }
        out
    }

    fn one(&mut self) -> TriggerEvent {
        let mut e = self.events();
        assert_eq!(e.len(), 1, "expected exactly one event, got {e:?}");
        e.remove(0)
    }

    fn none(&mut self) {
        let e = self.events();
        assert!(e.is_empty(), "expected no events, got {e:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn fires_on_state_change_with_vars_shape() {
    let mut r = rig(&state_trigger()).await;
    r.set_attrs(X, "ready", json!({"friendly_name": "Washer"}))
        .await;
    r.none_or_new_entity();
    r.set_attrs(X, "run", json!({"friendly_name": "Washer"}))
        .await;
    let e = r.one();
    assert_eq!(e.platform, "state");
    assert_eq!((e.idx, e.id.as_str()), (3, "3"));
    assert_eq!(e.scheduled, None);
    assert_eq!(e.summary, "state sensor.x: ready → run");
    let v = &e.vars;
    assert_eq!(v["platform"], "state");
    assert_eq!(v["entity_id"], X);
    assert_eq!(v["id"], "3");
    assert_eq!(v["idx"], "3");
    assert_eq!(v["for"], Value::Null);
    assert_eq!(v["attribute"], Value::Null);
    assert_eq!(v["description"], "state of sensor.x");
    assert!(v.get("above").is_none());
    assert_eq!(v["from_state"]["state"], "ready");
    let to = &v["to_state"];
    assert_eq!(to["state"], "run");
    assert_eq!(to["entity_id"], X);
    assert_eq!(to["domain"], "sensor");
    assert_eq!(to["object_id"], "x");
    assert_eq!(to["name"], "Washer");
    assert_eq!(to["attributes"]["friendly_name"], "Washer");
    assert!(to["last_changed"].as_str().unwrap().contains("-08:00"));
    assert!(to["last_updated"].is_string());
}

impl Rig {
    /// The first set of a new entity also fires an unfiltered trigger; drain it.
    fn none_or_new_entity(&mut self) {
        let _ = self.events();
    }
}

#[tokio::test(start_paused = true)]
async fn other_entities_are_ignored() {
    let mut r = rig(&state_trigger()).await;
    r.set("sensor.other", "1").await;
    r.set("sensor.other", "2").await;
    r.none();
}

#[tokio::test(start_paused = true)]
async fn custom_trigger_id_is_used() {
    let t = st! {
        common: Common {
            id: Some("washer".into()),
            enabled: true,
        },
    };
    let mut r = rig(&t).await;
    r.set(X, "a").await;
    let e = r.one();
    assert_eq!(e.id, "washer");
    assert_eq!(e.vars["id"], "washer");
}

#[tokio::test(start_paused = true)]
async fn attribute_changes_count_only_without_filters() {
    let mut r = rig(&state_trigger()).await;
    r.set_attrs(X, "on", json!({"a": 1})).await;
    r.none_or_new_entity();
    r.set_attrs(X, "on", json!({"a": 2})).await;
    assert_eq!(r.one().summary, "state sensor.x: on → on");

    let mut r = rig(&st! {
        to: Some(opts(&["on"])),
    })
    .await;
    r.set_attrs(X, "on", json!({"a": 1})).await;
    r.none_or_new_entity();
    r.set_attrs(X, "on", json!({"a": 2})).await;
    r.none();
}

#[tokio::test(start_paused = true)]
async fn from_and_to_lists_match_any_item() {
    let t = st! {
        from: Some(opts(&["a", "b"])),
        to: Some(opts(&["c", "d"])),
    };
    let mut r = rig(&t).await;
    r.set(X, "a").await;
    r.none(); // new entity: no `from`
    r.set(X, "c").await;
    assert_eq!(r.one().summary, "state sensor.x: a → c");
    r.set(X, "b").await;
    r.none(); // from "c" is not listed
    r.set(X, "x").await;
    r.none();
    r.set(X, "b").await;
    r.none();
    r.set(X, "d").await;
    assert_eq!(r.one().summary, "state sensor.x: b → d");
}

#[tokio::test(start_paused = true)]
async fn to_null_means_any_state_change_but_not_attribute_only() {
    let t = st! {
        to: Some(vec![None]),
    };
    let mut r = rig(&t).await;
    r.set_attrs(X, "a", json!({"n": 1})).await;
    r.one(); // new entity: no `from` was asked for
    r.set_attrs(X, "b", json!({"n": 1})).await;
    r.one();
    r.set_attrs(X, "b", json!({"n": 2})).await;
    r.none();
}

#[tokio::test(start_paused = true)]
async fn new_entity_has_null_from_which_matches_no_from() {
    let t = st! {
        from: Some(vec![None]),
    };
    let mut r = rig(&t).await;
    r.set(X, "first").await;
    r.none();
    r.set(X, "second").await;
    r.one();

    let t = st! {
        from: Some(opts(&["unknown"])),
        to: Some(opts(&["on"])),
    };
    let mut r = rig(&t).await;
    r.set(X, "on").await;
    r.none();
}

#[tokio::test(start_paused = true)]
async fn not_from_and_not_to_exclude_values() {
    let t = st! {
        not_from: vec!["unavailable".into()],
        not_to: vec!["unavailable".into(), "unknown".into()],
    };
    let mut r = rig(&t).await;
    r.set(X, "a").await;
    r.one(); // a new entity has no from value to exclude
    r.set(X, "unavailable").await;
    r.none(); // not_to
    r.set(X, "b").await;
    r.none(); // not_from
    r.set(X, "c").await;
    r.one();
    r.set(X, "unknown").await;
    r.none();
}

#[tokio::test(start_paused = true)]
async fn attribute_compares_the_attribute_as_a_string() {
    let t = st! {
        attribute: Some("mode".into()),
        to: Some(opts(&["3"])),
    };
    let mut r = rig(&t).await;
    r.set_attrs(X, "on", json!({"mode": 1})).await;
    r.set_attrs(X, "off", json!({"mode": 1})).await;
    r.none(); // the state changed, the attribute did not
    r.set_attrs(X, "off", json!({"mode": 3})).await;
    let e = r.one();
    assert_eq!(e.vars["attribute"], "mode");
    assert_eq!(e.summary, "state sensor.x: 1 → 3");
    r.set_attrs(X, "off", json!({"mode": 4})).await;
    r.none();
}

#[tokio::test(start_paused = true)]
async fn numeric_fires_on_crossing_only() {
    let mut r = rig(&numeric(Some(10.0), None)).await;
    r.set(X, "5").await;
    r.none();
    r.set(X, "12").await;
    let e = r.one();
    assert_eq!(e.platform, "numeric_state");
    assert_eq!(e.summary, "numeric_state sensor.x: 5 → 12");
    assert_eq!(e.vars["platform"], "numeric_state");
    assert_eq!(e.vars["above"], 10.0);
    assert_eq!(e.vars["below"], Value::Null);
    assert_eq!(e.vars["from_state"]["state"], "5");
    assert_eq!(e.vars["to_state"]["state"], "12");
    r.set(X, "15").await;
    r.none(); // still above: no new crossing
    r.set_attrs(X, "15", json!({"u": "W"})).await;
    r.none();
    r.set(X, "3").await;
    r.none();
    r.set(X, "11").await;
    r.one(); // crossed again
}

#[tokio::test(start_paused = true)]
async fn numeric_bounds_are_strict_and_both_apply() {
    let mut r = rig(&numeric(Some(10.0), Some(20.0))).await;
    r.set(X, "0").await;
    r.set(X, "10").await;
    r.none(); // not strictly above
    r.set(X, "10.5").await;
    r.one();
    r.set(X, "20").await;
    r.none(); // leaves the window
    r.set(X, "19.9").await;
    r.one();
    r.set(X, "25").await;
    r.none();

    let mut r = rig(&numeric(None, Some(5.0))).await;
    r.set(X, "9").await;
    r.set(X, "5").await;
    r.none();
    r.set(X, "4").await;
    r.one();
}

#[tokio::test(start_paused = true)]
async fn numeric_non_numbers_never_match_and_new_entity_can_cross() {
    let mut r = rig(&numeric(Some(1.0), None)).await;
    r.set(X, "unavailable").await;
    r.none();
    r.set(X, "nan").await;
    r.none();
    r.set(X, "2").await;
    r.one(); // from a non-number counts as not matching

    let mut r = rig(&numeric(Some(1.0), None)).await;
    r.set(X, "50").await; // a brand new entity above the bound
    r.one();
}

#[tokio::test(start_paused = true)]
async fn numeric_reads_attribute_or_value_template() {
    let t = nm! {
        attribute: Some("watts".into()),
        above: Some(100.0),
    };
    let mut r = rig(&t).await;
    r.set_attrs(X, "on", json!({"watts": 50})).await;
    r.set_attrs(X, "on", json!({"watts": 150})).await;
    r.one();
    r.set_attrs(X, "on", json!({})).await;
    r.none(); // attribute missing

    let t = nm! {
        value_template: Some("{{ state.state | float / 1000 }}".into()),
        above: Some(1.0),
    };
    let mut r = rig(&t).await;
    r.set(X, "500").await;
    r.none();
    r.set(X, "1500").await;
    r.one();
}

#[tokio::test(start_paused = true)]
async fn for_fires_after_the_hold_with_the_state_at_match_time() {
    let t = st! {
        to: Some(opts(&["idle"])),
        for_: Some(DurationSpec::Fixed(Duration::from_secs(60))),
    };
    let mut r = rig(&t).await;
    r.set(X, "run").await;
    r.set(X, "idle").await;
    advance(Duration::from_secs(59)).await;
    r.none();
    // An attribute-only change meanwhile neither cancels nor restarts the timer.
    r.set_attrs(X, "idle", json!({"k": 1})).await;
    advance(Duration::from_secs(2)).await;
    let e = r.one();
    assert_eq!(e.vars["for"], "0:01:00");
    assert_eq!(e.vars["to_state"]["state"], "idle");
    assert_eq!(e.vars["to_state"]["attributes"], json!({}));
    assert_eq!(e.summary, "state sensor.x: run → idle");
    assert!(e.fired_at > noon());
    advance(Duration::from_secs(300)).await;
    r.none(); // once only
}

#[tokio::test(start_paused = true)]
async fn for_is_cancelled_by_a_non_matching_change_and_restarts_on_a_new_match() {
    let t = st! {
        to: Some(opts(&["idle"])),
        for_: Some(DurationSpec::Fixed(Duration::from_secs(60))),
    };
    let mut r = rig(&t).await;
    r.set(X, "run").await;
    r.set(X, "idle").await;
    advance(Duration::from_secs(30)).await;
    r.set(X, "run").await;
    advance(Duration::from_secs(120)).await;
    r.none(); // cancelled
    r.set(X, "idle").await;
    advance(Duration::from_secs(30)).await;
    r.none(); // the old timer must not fire this one early
    advance(Duration::from_secs(31)).await;
    r.one();
}

#[tokio::test(start_paused = true)]
async fn numeric_for_holds_and_cancels_when_the_value_leaves() {
    let t = nm! {
        for_: Some(DurationSpec::Fixed(Duration::from_secs(10))),
        above: Some(10.0),
    };
    let mut r = rig(&t).await;
    r.set(X, "5").await;
    r.set(X, "20").await;
    advance(Duration::from_secs(6)).await;
    r.set(X, "25").await; // still matching: the timer is not restarted
    advance(Duration::from_secs(5)).await;
    let e = r.one();
    assert_eq!(e.vars["to_state"]["state"], "20");
    assert_eq!(e.vars["for"], "0:00:10");

    r.set(X, "5").await;
    r.set(X, "30").await;
    advance(Duration::from_secs(5)).await;
    r.set(X, "1").await; // leaves
    advance(Duration::from_secs(60)).await;
    r.none();
}

#[tokio::test(start_paused = true)]
async fn for_template_is_rendered_when_the_trigger_matches() {
    let t = st! {
        to: Some(opts(&["on"])),
        for_: Some(DurationSpec::Template(
            "{{ 30 if trigger.to_state.state == 'on' else 5 }}".into(),
        )),
    };
    let mut r = rig(&t).await;
    r.set(X, "off").await;
    r.set(X, "on").await;
    advance(Duration::from_secs(29)).await;
    r.none();
    advance(Duration::from_secs(2)).await;
    assert_eq!(r.one().vars["for"], "0:00:30");
}

#[tokio::test(start_paused = true)]
async fn a_full_channel_drops_the_event_without_blocking() {
    let mut r = rig_cap(&state_trigger(), 1).await;
    r.set(X, "a").await;
    r.set(X, "b").await;
    r.set(X, "c").await;
    let e = r.events();
    assert_eq!(e.len(), 1);
    assert_eq!(e[0].summary, "state sensor.x: none → a");
    // The watcher is still alive afterwards.
    r.set(X, "d").await;
    assert_eq!(r.one().summary, "state sensor.x: c → d");
}

#[tokio::test(start_paused = true)]
async fn events_between_arm_and_first_poll_are_not_lost() {
    // No settle() between arm and the change: the subscription must already exist.
    let r = rig(&state_trigger()).await;
    r.sm.set(&EntityId::new(X).unwrap(), "a", Attributes::new())
        .unwrap();
    let mut r = r;
    settle().await;
    r.one();
}

#[tokio::test(start_paused = true)]
async fn lagging_is_survived() {
    let mut r = rig(&state_trigger()).await;
    // Overflow the bus without yielding so the watcher sees `Lagged`.
    for i in 0..(Bus::CAPACITY + 10) {
        r.sm.set(
            &EntityId::new("sensor.noise").unwrap(),
            i.to_string(),
            Attributes::new(),
        )
        .unwrap();
    }
    settle().await;
    r.none();
    r.set(X, "after").await;
    r.one();
}

#[tokio::test(start_paused = true)]
async fn cancellation_stops_the_watcher_and_pending_timers() {
    let t = st! {
        for_: Some(DurationSpec::Fixed(Duration::from_secs(60))),
    };
    let mut r = rig(&t).await;
    r.set(X, "a").await;
    r.cancel.cancel();
    settle().await;
    advance(Duration::from_secs(120)).await;
    r.none();
    r.set(X, "b").await;
    advance(Duration::from_secs(120)).await;
    r.none();
    // The watcher dropped its sender, so the channel is closed.
    assert!(matches!(
        r.rx.try_recv(),
        Err(mpsc::error::TryRecvError::Disconnected)
    ));
}

#[tokio::test(start_paused = true)]
async fn disabled_trigger_is_not_armed() {
    let t = st! {
        common: Common {
            id: None,
            enabled: false,
        },
    };
    let mut r = rig(&t).await;
    r.set(X, "a").await;
    r.none();
}

#[test]
fn validate_reports_bad_settings() {
    assert!(trigger::validate(&state_trigger(), None).is_empty());
    assert!(trigger::validate(&numeric(Some(1.0), None), None).is_empty());
    let p = trigger::validate(&numeric(None, None), None);
    assert!(p.iter().any(|m| m.contains("above")), "{p:?}");
    let p = trigger::validate(
        &st! {
            entity_id: vec![],
        },
        None,
    );
    assert!(p.iter().any(|m| m.contains("entity_id")), "{p:?}");
    let p = trigger::validate(
        &st! {
            entity_id: vec!["nodot".into()],
        },
        None,
    );
    assert!(p.iter().any(|m| m.contains("nodot")), "{p:?}");
}
