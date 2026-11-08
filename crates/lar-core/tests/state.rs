//! Tests for the state machine and event bus (card A1).

use std::sync::Arc;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};
use lar_core::{Bus, Clock, FakeClock, StateMachine, StateReader};
use lar_plugin_api::{Attributes, EntityId, Event, PublishError};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};

fn base() -> Timestamp {
    "2026-11-07T20:00:00Z".parse().unwrap()
}

fn id(s: &str) -> EntityId {
    EntityId::new(s).unwrap()
}

fn attrs(v: i64) -> Attributes {
    let mut a = Attributes::new();
    a.insert("n".into(), v.into());
    a
}

fn setup() -> (Arc<StateMachine>, Bus, Arc<FakeClock>) {
    let bus = Bus::new();
    let clock = FakeClock::new(base());
    let sm = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
    (sm, bus, clock)
}

fn secs(n: i64) -> SignedDuration {
    SignedDuration::from_secs(n)
}

#[tokio::test(start_paused = true)]
async fn new_entity_sets_both_timestamps_and_emits() {
    let (sm, bus, _) = setup();
    let mut rx = bus.subscribe();
    let s = sm.set(&id("sensor.a"), "1", attrs(0)).unwrap().unwrap();
    assert_eq!(s.last_changed, base());
    assert_eq!(s.last_updated, base());
    match rx.try_recv().unwrap() {
        Event::StateChanged {
            entity_id,
            old,
            new,
        } => {
            assert_eq!(entity_id, id("sensor.a"));
            assert!(old.is_none());
            assert_eq!(new.state, "1");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(sm.get("sensor.a").unwrap().state, "1");
    assert!(sm.get("sensor.missing").is_none());
}

#[tokio::test(start_paused = true)]
async fn identical_set_is_a_noop() {
    let (sm, bus, clock) = setup();
    sm.set(&id("sensor.a"), "1", attrs(0)).unwrap();
    let mut rx = bus.subscribe();
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(clock.now() > base());
    assert!(sm.set(&id("sensor.a"), "1", attrs(0)).unwrap().is_none());
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    assert_eq!(sm.get("sensor.a").unwrap().last_updated, base());
}

#[tokio::test(start_paused = true)]
async fn different_state_updates_both_timestamps() {
    let (sm, bus, _) = setup();
    sm.set(&id("sensor.a"), "1", attrs(0)).unwrap();
    let mut rx = bus.subscribe();
    tokio::time::advance(Duration::from_secs(5)).await;
    let s = sm.set(&id("sensor.a"), "2", attrs(0)).unwrap().unwrap();
    let t = base() + secs(5);
    assert_eq!(s.last_changed, t);
    assert_eq!(s.last_updated, t);
    match rx.try_recv().unwrap() {
        Event::StateChanged { old, new, .. } => {
            assert_eq!(old.unwrap().state, "1");
            assert_eq!(new.state, "2");
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn attribute_only_change_keeps_last_changed() {
    let (sm, bus, _) = setup();
    sm.set(&id("sensor.a"), "1", attrs(0)).unwrap();
    let mut rx = bus.subscribe();
    tokio::time::advance(Duration::from_secs(5)).await;
    let s = sm.set(&id("sensor.a"), "1", attrs(1)).unwrap().unwrap();
    assert_eq!(s.last_changed, base());
    assert_eq!(s.last_updated, base() + secs(5));
    assert!(matches!(rx.try_recv(), Ok(Event::StateChanged { .. })));
}

#[tokio::test(start_paused = true)]
async fn too_long_state_is_rejected_and_not_stored() {
    let (sm, bus, _) = setup();
    let mut rx = bus.subscribe();
    let long = "x".repeat(256);
    assert!(matches!(
        sm.set(&id("sensor.a"), long, Attributes::new()),
        Err(PublishError::TooLong)
    ));
    assert!(sm.get("sensor.a").is_none());
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    // Counted in characters, not bytes.
    let ok = "é".repeat(255);
    assert!(
        sm.set(&id("sensor.a"), ok, Attributes::new())
            .unwrap()
            .is_some()
    );
    let too_long = "é".repeat(256);
    assert!(
        sm.set(&id("sensor.a"), too_long, Attributes::new())
            .is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn restore_inserts_as_is_without_events_and_overwrites() {
    let (sm, bus, _) = setup();
    sm.set(&id("sensor.a"), "old", attrs(0)).unwrap();
    let mut rx = bus.subscribe();
    let earlier = base() - secs(3600);
    let mk = |e: &str, s: &str| lar_plugin_api::State {
        entity_id: id(e),
        state: s.into(),
        attributes: attrs(7),
        last_changed: earlier,
        last_updated: earlier,
    };
    sm.restore(vec![mk("sensor.a", "restored"), mk("sensor.b", "b")]);
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    let a = sm.get("sensor.a").unwrap();
    assert_eq!(a.state, "restored");
    assert_eq!(a.last_changed, earlier);
    assert_eq!(sm.get("sensor.b").unwrap().attributes, attrs(7));
}

#[tokio::test(start_paused = true)]
async fn mark_unavailable_keeps_attributes_and_follows_set_rules() {
    let (sm, bus, _) = setup();
    sm.set(&id("sensor.a"), "1", attrs(3)).unwrap();
    let mut rx = bus.subscribe();
    tokio::time::advance(Duration::from_secs(5)).await;
    sm.mark_unavailable(&[id("sensor.a"), id("sensor.unknown")]);
    let a = sm.get("sensor.a").unwrap();
    assert_eq!(a.state, "unavailable");
    assert_eq!(a.attributes, attrs(3));
    assert_eq!(a.last_changed, base() + secs(5));
    assert!(sm.get("sensor.unknown").is_none());
    assert!(matches!(rx.try_recv(), Ok(Event::StateChanged { .. })));
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    // Already unavailable: no event.
    sm.mark_unavailable(&[id("sensor.a")]);
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
}

#[tokio::test(start_paused = true)]
async fn all_is_sorted_by_entity_id() {
    let (sm, _, _) = setup();
    for e in ["sensor.c", "light.z", "sensor.a", "light.b"] {
        sm.set(&id(e), "on", Attributes::new()).unwrap();
    }
    let ids: Vec<String> = sm.all().iter().map(|s| s.entity_id.to_string()).collect();
    assert_eq!(ids, ["light.b", "light.z", "sensor.a", "sensor.c"]);
}

#[tokio::test(start_paused = true)]
async fn events_for_one_entity_arrive_in_call_order() {
    let (sm, bus, _) = setup();
    let mut rx = bus.subscribe();
    for i in 0..50 {
        sm.set(&id("sensor.a"), i.to_string(), Attributes::new())
            .unwrap();
    }
    for i in 0..50 {
        match rx.recv().await.unwrap() {
            Event::StateChanged { new, .. } => assert_eq!(new.state, i.to_string()),
            other => panic!("unexpected {other:?}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn slow_subscriber_sees_lagged() {
    let bus = Bus::new();
    let mut rx = bus.subscribe();
    let sm = StateMachine::new(bus.clone(), FakeClock::new(base()));
    for i in 0..(Bus::CAPACITY + 10) {
        sm.set(&id("sensor.a"), i.to_string(), Attributes::new())
            .unwrap();
    }
    assert!(matches!(rx.recv().await, Err(RecvError::Lagged(_))));
    // After resyncing from all(), the receiver keeps working.
    assert_eq!(sm.all().len(), 1);
    assert!(rx.recv().await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_sets_lose_nothing() {
    let (sm, _, _) = setup();
    let mut tasks = Vec::new();
    for t in 0..8 {
        let sm = Arc::clone(&sm);
        tasks.push(tokio::spawn(async move {
            for i in 0..1000 {
                let e = id(&format!("sensor.t{t}_{i}"));
                sm.set(&e, "v", Attributes::new()).unwrap();
                tokio::task::yield_now().await;
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    assert_eq!(sm.all().len(), 8000);
}
