//! Pairing and removal against `MockStick` and `SimJoiner` (card IN). Real time, short waits.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use lar_zwave::cc::Report;
use lar_zwave::security::{FixedRandom, Keys, NetworkKey, SecurityClass};
use lar_zwave::testing::SimNode;
use lar_zwave::testing::join::{DEFAULT_BATTERY, DEFAULT_WAKE_UP_SECONDS, SimJoiner};
use lar_zwave::{
    Controller, ControllerConfig, Error, Event, GrantPolicy, HomeId, InclusionUi, Timings,
};
use mock_zwave::{MockConfig, MockNode, MockStick};
use tokio::sync::mpsc;

const HOME: u32 = 0xCAFE_F00D;
const NEW: u8 = 9;

#[derive(Default)]
struct Lines(Mutex<Vec<String>>);

impl InclusionUi for Lines {
    fn status(&self, text: &str) {
        self.0.lock().unwrap().push(text.to_string());
    }
}

fn keys() -> Keys {
    let key = |n: u8| {
        let hex: String = (0..16).map(|i| format!("{:02x}", n + i)).collect();
        NetworkKey::from_hex(&hex).unwrap()
    };
    Keys {
        s2_unauthenticated: Some(key(0x10)),
        s2_authenticated: Some(key(0x30)),
        s2_access_control: Some(key(0x50)),
    }
}

fn node(id: u8, nif: Vec<u8>) -> MockNode {
    MockNode {
        id,
        listening: false,
        generic: 0x07,
        specific: 0x01,
        nif,
    }
}

/// S2 plus the classes a Ring sensor lists.
fn s2_nif() -> Vec<u8> {
    vec![0x9F, 0x6C, 0x71, 0x80, 0x84]
}

async fn setup(nodes: Vec<MockNode>) -> (MockStick, Controller, mpsc::Receiver<Event>) {
    let (stick, io) = MockStick::spawn(MockConfig {
        home_id: HOME,
        own_node: 1,
        library: "Z-Wave 7.21".into(),
        chip: (7, 0),
        nodes,
        nvm: vec![],
        supports_node_id_setup: true,
        supports_nvm_ext: false,
    });
    let cfg = ControllerConfig {
        port: "mock".into(),
        keys: keys(),
        security: Default::default(),
        timings: Timings::default(),
    };
    let (ctrl, events) = Controller::open_stream(io, cfg, Arc::new(FixedRandom::new(3)))
        .await
        .unwrap();
    (stick, ctrl, events)
}

fn joiner(requested: Vec<SecurityClass>) -> SimJoiner {
    SimJoiner::new(
        NEW.into(),
        1,
        HomeId(HOME),
        requested,
        &keys(),
        Arc::new(FixedRandom::new(0x70)),
    )
}

fn policy(pin: Option<u16>) -> GrantPolicy {
    GrantPolicy {
        pin,
        allow_access_control: pin.is_some(),
    }
}

async fn next_report(events: &mut mpsc::Receiver<Event>) -> Event {
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("no report in time")
            .expect("event stream ended");
        if matches!(ev, Event::Report { .. }) {
            return ev;
        }
    }
}

#[tokio::test]
async fn authenticated_pairing_with_the_right_pin() {
    let (stick, ctrl, mut events) = setup(vec![]).await;
    let sim = joiner(vec![SecurityClass::S2Authenticated]);
    stick.set_responder(NEW, sim.responder());
    stick.arm_join(node(NEW, s2_nif()));
    let got = ctrl
        .include(
            policy(Some(sim.pin())),
            Duration::from_secs(20),
            &Lines::default(),
        )
        .await
        .unwrap();
    assert_eq!(got.node, 9);
    assert_eq!(got.granted, vec![SecurityClass::S2Authenticated]);
    assert_eq!(got.class, Some(SecurityClass::S2Authenticated));
    assert!(got.dsk.is_some());
    assert!(got.lifeline);
    assert_eq!(got.wake_up_seconds, Some(DEFAULT_WAKE_UP_SECONDS));
    assert_eq!(got.battery, Some(DEFAULT_BATTERY));
    assert!(sim.paired());
    assert_eq!(
        sim.granted_keys().unwrap().s2_authenticated,
        keys().s2_authenticated
    );
    // What the sensor saw, in order.
    assert_eq!(
        sim.received(),
        vec![
            vec![0x85, 0x01, 0x01, 0x01],
            vec![0x85, 0x02, 0x01],
            vec![0x84, 0x05],
            vec![0x84, 0x04, 0x00, 0x38, 0x40, 0x01],
            vec![0x80, 0x02],
            vec![0x84, 0x08],
        ]
    );
    assert_eq!(sim.wake_up_destination(), 1);
    // A door report now decrypts and names the class.
    stick.inject(NEW, &sim.secure(&SimNode::door_open())).await;
    match next_report(&mut events).await {
        Event::Report {
            node,
            class,
            report: Report::Notification { kind, event, .. },
        } => {
            assert_eq!((node, kind, event), (9, 0x06, 0x16));
            assert_eq!(class, Some(SecurityClass::S2Authenticated));
        }
        other => panic!("{other:?}"),
    }
    ctrl.close().await;
}

#[tokio::test]
async fn wrong_pin_fails_fast() {
    let (stick, ctrl, _events) = setup(vec![]).await;
    let sim = joiner(vec![SecurityClass::S2Authenticated]);
    stick.set_responder(NEW, sim.responder());
    stick.arm_join(node(NEW, s2_nif()));
    let started = std::time::Instant::now();
    let err = ctrl
        .include(
            policy(Some(sim.pin().wrapping_add(1))),
            Duration::from_secs(20),
            &Lines::default(),
        )
        .await
        .unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5), "{err}");
    let Error::Inclusion(msg) = err else {
        panic!("{err:?}")
    };
    assert!(msg.contains("joined without security"), "{msg}");
    assert!(msg.contains("zwave-cli exclude"), "{msg}");
    assert!(!sim.paired());
    assert!(sim.failure().is_some(), "the node was sent KEX Fail");
    ctrl.close().await;
}

#[tokio::test]
async fn no_pin_grants_unauthenticated_only() {
    let (stick, ctrl, mut events) = setup(vec![]).await;
    let sim = joiner(vec![
        SecurityClass::S2Unauthenticated,
        SecurityClass::S2Authenticated,
    ]);
    stick.set_responder(NEW, sim.responder());
    stick.arm_join(node(NEW, s2_nif()));
    let got = ctrl
        .include(policy(None), Duration::from_secs(20), &Lines::default())
        .await
        .unwrap();
    assert_eq!(got.granted, vec![SecurityClass::S2Unauthenticated]);
    assert_eq!(got.class, Some(SecurityClass::S2Unauthenticated));
    stick
        .inject(NEW, &sim.secure(&SimNode::door_closed()))
        .await;
    match next_report(&mut events).await {
        Event::Report { class, .. } => assert_eq!(class, Some(SecurityClass::S2Unauthenticated)),
        other => panic!("{other:?}"),
    }
    ctrl.close().await;
}

#[tokio::test]
async fn nothing_pressed_stops_pairing() {
    let (stick, ctrl, _events) = setup(vec![]).await;
    let err = ctrl
        .include(policy(None), Duration::from_millis(300), &Lines::default())
        .await
        .unwrap_err();
    let Error::Inclusion(msg) = err else {
        panic!("{err:?}")
    };
    assert!(msg.contains("no device was found"), "{msg}");
    let adds = stick.functions().iter().filter(|f| **f == 0x4A).count();
    assert_eq!(adds, 3, "stop a leftover mode, start, stop");
    ctrl.close().await;
}

#[tokio::test]
async fn exclude_reports_the_node_that_left() {
    let (stick, ctrl, _events) = setup(vec![node(9, vec![])]).await;
    stick.arm_leave(9);
    let got = ctrl
        .exclude(Duration::from_secs(20), &Lines::default())
        .await
        .unwrap();
    assert_eq!(got.node, Some(9));
    assert_eq!(stick.functions().iter().filter(|f| **f == 0x4B).count(), 3);
    ctrl.close().await;
}

#[tokio::test]
async fn exclude_times_out_and_stops() {
    let (stick, ctrl, _events) = setup(vec![]).await;
    let err = ctrl
        .exclude(Duration::from_millis(300), &Lines::default())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Inclusion(_)));
    assert_eq!(stick.functions().iter().filter(|f| **f == 0x4B).count(), 3);
    ctrl.close().await;
}

#[tokio::test]
async fn multi_channel_association_gets_the_multi_channel_set() {
    let (stick, ctrl, _events) = setup(vec![]).await;
    let sim = joiner(vec![SecurityClass::S2Authenticated]);
    stick.set_responder(NEW, sim.responder());
    let mut nif = s2_nif();
    nif.push(0x8E);
    stick.arm_join(node(NEW, nif));
    let got = ctrl
        .include(
            policy(Some(sim.pin())),
            Duration::from_secs(20),
            &Lines::default(),
        )
        .await
        .unwrap();
    assert!(got.lifeline);
    assert!(sim.received().contains(&vec![0x8E, 0x01, 0x01, 0x01]));
    assert!(!sim.received().iter().any(|c| c[0] == 0x85));
    ctrl.close().await;
}

#[tokio::test]
async fn a_device_without_s2_pairs_in_the_clear() {
    let (stick, ctrl, _events) = setup(vec![]).await;
    let sim = joiner(vec![]);
    stick.set_responder(NEW, sim.responder());
    stick.arm_join(node(NEW, vec![0x80, 0x84, 0x85]));
    let got = ctrl
        .include(policy(None), Duration::from_secs(20), &Lines::default())
        .await
        .unwrap();
    assert!(got.granted.is_empty());
    assert_eq!(got.class, None);
    assert!(got.lifeline);
    assert_eq!(got.battery, Some(DEFAULT_BATTERY));
    ctrl.close().await;
}
