//! Tests for the driver (card DR): `MockStick` plays the stick and `SimNode` plays the sensors.
//! Real time, short waits.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use lar_zwave::api::ALLOWED;
use lar_zwave::cc::{self, Report};
use lar_zwave::security::s2::KeyRef;
use lar_zwave::security::{FixedRandom, Keys, NetworkKey, SecurityClass};
use lar_zwave::testing::SimNode;
use lar_zwave::{Controller, ControllerConfig, Event, HomeId, Timings};
use mock_zwave::{Fault, MockConfig, MockNode, MockStick};
use tokio::sync::mpsc;

const HOME: u32 = 0xCAFE_F00D;
const CONTACT: u8 = 9;
const OTHER: u8 = 10;

fn keys(seed: u8) -> Keys {
    let key = |n: u8| {
        let hex: String = (0..16)
            .map(|i| format!("{:02x}", n.wrapping_add(i)))
            .collect();
        NetworkKey::from_hex(&hex).unwrap()
    };
    Keys {
        s2_unauthenticated: Some(key(seed)),
        s2_authenticated: Some(key(seed.wrapping_add(0x20))),
        s2_access_control: Some(key(seed.wrapping_add(0x40))),
    }
}

fn mock_config() -> MockConfig {
    let node = |id| MockNode {
        id,
        listening: false,
        generic: 0x07,
        specific: 0x01,
        nif: vec![],
    };
    MockConfig {
        home_id: HOME,
        own_node: 1,
        library: "Z-Wave 7.21".to_string(),
        chip: (7, 0),
        nodes: vec![node(CONTACT), node(OTHER)],
        nvm: vec![0; 16],
        supports_node_id_setup: true,
        supports_nvm_ext: false,
    }
}

struct Rig {
    stick: MockStick,
    ctrl: Controller,
    events: mpsc::Receiver<Event>,
}

async fn rig(security: &[(u16, SecurityClass)]) -> Rig {
    let (stick, io) = MockStick::spawn(mock_config());
    let cfg = ControllerConfig {
        port: "mock".into(),
        keys: keys(0x10),
        security: security.iter().copied().collect::<BTreeMap<_, _>>(),
        timings: Timings::default(),
    };
    let (ctrl, events) = Controller::open_stream(io, cfg, Arc::new(FixedRandom::new(0x80)))
        .await
        .unwrap();
    Rig {
        stick,
        ctrl,
        events,
    }
}

/// A sensor with Lar's keys, in class `class`.
fn sensor(keys: &Keys, class: SecurityClass) -> SimNode {
    SimNode::new(
        u16::from(CONTACT),
        1,
        HomeId(HOME),
        keys,
        class,
        Arc::new(FixedRandom::new(0x40)),
    )
}

impl Rig {
    async fn next(&mut self) -> Event {
        tokio::time::timeout(Duration::from_secs(2), self.events.recv())
            .await
            .expect("an event within 2 s")
            .expect("the event stream is open")
    }

    /// The next event that is not `Heard`.
    async fn next_real(&mut self) -> Event {
        loop {
            match self.next().await {
                Event::Heard { .. } => continue,
                other => return other,
            }
        }
    }
}

/// Waits until `f` is true, for at most 2 s.
async fn eventually(mut f: impl FnMut() -> bool) {
    for _ in 0..200 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the condition did not become true in 2 s");
}

#[tokio::test]
async fn open_runs_the_start_up_sequence() {
    let rig = rig(&[]).await;
    // Capabilities, version, controller capabilities, init data, three setup calls (list, 8-bit
    // ids, RF region), memory id (after the switch to 8-bit ids), radio on, then protocol info
    // for the stick and both nodes.
    let mut want = vec![0x07, 0x15, 0x05, 0x02, 0x0B, 0x0B, 0x0B, 0x20, 0x10];
    want.extend([0x41, 0x41, 0x41]);
    assert_eq!(rig.stick.functions(), want);
    let info = rig.ctrl.info();
    assert_eq!(info.home_id, HomeId(HOME));
    assert_eq!(info.own_node, 1);
    assert_eq!(info.library, "Z-Wave 7.21");
    assert_eq!(info.chip, (7, 0));
    assert_eq!(info.rf_region, Some(1));
    let ids: Vec<_> = info.nodes.iter().map(|n| n.id).collect();
    assert_eq!(ids, vec![1, 9, 10]);
    let nine = info.nodes.iter().find(|n| n.id == 9).unwrap();
    assert!(!nine.listening);
    // The mock leaves out the "has a specific class" bit, so only the generic class is checked.
    assert_eq!(nine.generic, 0x07);
    assert_eq!(rig.stick.node_id_bits(), 8);
    assert!(rig.stick.rf_on());
}

#[tokio::test]
async fn plain_report_from_an_unknown_node_has_no_class() {
    let mut rig = rig(&[]).await;
    rig.stick.inject(OTHER, &SimNode::battery(55)).await;
    assert_eq!(
        rig.next().await,
        Event::Report {
            node: 10,
            class: None,
            report: Report::Battery {
                level: 55,
                low: false
            },
        }
    );
    let stats = rig.ctrl.stats().await;
    assert_eq!(stats.len(), 1);
    assert_eq!(
        (stats[0].id, stats[0].frames, stats[0].plain_dropped),
        (10, 1, 0)
    );
    assert!(stats[0].last_heard.is_some());
}

#[tokio::test]
async fn supervised_door_open_after_a_restart() {
    let mut rig = rig(&[]).await;
    let node = sensor(&keys(0x10), SecurityClass::S2Authenticated);
    rig.stick.set_responder(CONTACT, node.responder());
    // A fresh controller has no SPAN: the sensor's first frame is a Nonce Get.
    let door = SimNode::supervised(5, &SimNode::door_open());
    let first = node.secure(&door);
    rig.stick.inject(CONTACT, &first).await;
    assert!(matches!(rig.next().await, Event::Heard { node: 9 }));
    let event = rig.next_real().await;
    assert_eq!(
        event,
        Event::Report {
            node: 9,
            class: Some(SecurityClass::S2Authenticated),
            report: Report::Notification {
                kind: 0x06,
                event: 0x16,
                params: vec![]
            },
        }
    );
    // The Supervision Report reached the sensor, encrypted, with SUCCESS and the same session id.
    eventually(|| node.received().len() == 1).await;
    assert_eq!(node.received()[0], cc::supervision_report_success(5));
    assert_eq!(node.received()[0][3], 0xFF);
    // The first thing Lar sent was a Nonce Report (plain), the second was encrypted.
    let sent = rig.stick.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(&sent[0].1[..2], &[0x9F, 0x02]);
    assert_eq!(&sent[1].1[..2], &[0x9F, 0x03]);
    // The class was learned: a plain report from the node is now dropped.
    rig.stick.inject(CONTACT, &SimNode::battery(90)).await;
    assert!(matches!(rig.next().await, Event::Heard { node: 9 }));
}

async fn next_raw(raw: &mut mpsc::Receiver<lar_zwave::RawFrame>) -> lar_zwave::RawFrame {
    tokio::time::timeout(Duration::from_secs(2), raw.recv())
        .await
        .expect("a raw frame within 2 s")
        .expect("the raw stream is open")
}

#[tokio::test]
async fn raw_frames_show_the_wire_bytes_and_the_plain_ones_after_s2() {
    let mut rig = rig(&[]).await;
    let mut raw = rig.ctrl.subscribe_raw();
    // A plain battery report: the wire bytes only.
    rig.stick.inject(OTHER, &SimNode::battery(55)).await;
    let frame = next_raw(&mut raw).await;
    assert_eq!(frame.node, u16::from(OTHER));
    assert_eq!(frame.wire, SimNode::battery(55));
    assert_eq!((frame.plain, frame.key), (None, None));
    let _ = rig.next().await;

    // An S2 door-open after a restart: first the Nonce Get, then (after the resync) the frame.
    let node = sensor(&keys(0x10), SecurityClass::S2Authenticated);
    rig.stick.set_responder(CONTACT, node.responder());
    let door = SimNode::door_open();
    rig.stick.inject(CONTACT, &node.secure(&door)).await;
    let nonce_get = next_raw(&mut raw).await;
    assert_eq!(&nonce_get.wire[..2], &[0x9F, 0x01]);
    assert_eq!(nonce_get.plain, None);
    let secure = next_raw(&mut raw).await;
    assert_eq!(&secure.wire[..2], &[0x9F, 0x03]);
    assert_ne!(secure.wire, door, "the wire bytes are the ciphertext");
    assert_eq!(secure.plain.as_deref(), Some(door.as_slice()));
    assert_eq!(
        secure.key,
        Some(KeyRef::Class(SecurityClass::S2Authenticated))
    );
    // Debug shows lengths, never the decrypted bytes.
    assert!(format!("{secure:?}").contains("plain_len"));
    assert_eq!(rig.ctrl.raw_dropped(), 0);
}

#[tokio::test]
async fn a_later_subscriber_replaces_the_earlier_one() {
    let rig = rig(&[]).await;
    let mut first = rig.ctrl.subscribe_raw();
    let mut second = rig.ctrl.subscribe_raw();
    rig.stick.inject(OTHER, &SimNode::battery(55)).await;
    assert_eq!(next_raw(&mut second).await.wire, SimNode::battery(55));
    assert!(first.recv().await.is_none(), "the first stream ends");
}

#[tokio::test]
async fn wake_up_notification_gets_no_more_information() {
    let mut rig = rig(&[(9, SecurityClass::S2Authenticated)]).await;
    let node = sensor(&keys(0x10), SecurityClass::S2Authenticated);
    rig.stick.set_responder(CONTACT, node.responder());
    rig.stick
        .inject(CONTACT, &node.secure(&SimNode::wake_up_notification()))
        .await;
    assert_eq!(
        rig.next_real().await,
        Event::Report {
            node: 9,
            class: Some(SecurityClass::S2Authenticated),
            report: Report::WakeUpNotification,
        }
    );
    eventually(|| node.received() == vec![cc::wake_up_no_more_information()]).await;
}

#[tokio::test]
async fn plain_report_from_a_known_node_is_dropped_and_counted() {
    let mut rig = rig(&[(9, SecurityClass::S2Authenticated)]).await;
    rig.stick.inject(CONTACT, &SimNode::door_open()).await;
    assert_eq!(rig.next().await, Event::Heard { node: 9 });
    let stats = rig.ctrl.stats().await;
    let s = stats.iter().find(|s| s.id == 9).unwrap();
    assert_eq!(s.plain_dropped, 1);
    assert_eq!(s.class, Some(SecurityClass::S2Authenticated));
}

#[tokio::test]
async fn a_node_with_another_key_is_undecryptable() {
    let mut rig = rig(&[]).await;
    let node = sensor(&keys(0x90), SecurityClass::S2Authenticated);
    rig.stick.set_responder(CONTACT, node.responder());
    rig.stick
        .inject(CONTACT, &node.secure(&SimNode::door_open()))
        .await;
    match rig.next_real().await {
        Event::Undecryptable { node, .. } => assert_eq!(node, 9),
        other => panic!("expected Undecryptable, got {other:?}"),
    }
    let stats = rig.ctrl.stats().await;
    assert!(stats.iter().find(|s| s.id == 9).unwrap().decrypt_failures >= 1);
    // Nothing was published as a report.
    tokio::time::sleep(Duration::from_millis(100)).await;
    while let Ok(ev) = rig.events.try_recv() {
        assert!(!matches!(ev, Event::Report { .. }), "{ev:?}");
    }
}

#[tokio::test]
async fn failed_replies_are_counted_and_the_loop_goes_on() {
    let mut rig = rig(&[]).await;
    // A plain Supervision Get from a node with no class gets a plain Supervision Report.
    let get = SimNode::supervised(1, &SimNode::door_open());
    rig.stick.fault(Fault::RejectNextSendData);
    rig.stick.inject(OTHER, &get).await;
    assert!(matches!(rig.next().await, Event::Report { .. }));
    rig.stick.fault(Fault::FailNextSendDataCallback);
    rig.stick.inject(OTHER, &get).await;
    assert!(matches!(rig.next().await, Event::Report { .. }));
    let stats = rig.ctrl.stats().await;
    assert_eq!(stats[0].replies_failed, 2);
    // A third one goes through.
    rig.stick.inject(OTHER, &get).await;
    assert!(matches!(rig.next().await, Event::Report { .. }));
    assert_eq!(rig.stick.sent().len(), 3);
    assert_eq!(rig.ctrl.stats().await[0].replies_failed, 2);
}

#[tokio::test]
async fn the_event_stream_ends_when_the_stick_goes_away() {
    let mut rig = rig(&[]).await;
    rig.stick.close();
    let end = tokio::time::timeout(Duration::from_secs(1), rig.events.recv())
        .await
        .expect("the stream ends within 1 s");
    assert!(end.is_none());
}

#[tokio::test]
async fn close_ends_the_event_stream() {
    let mut rig = rig(&[]).await;
    rig.ctrl.close().await;
    let end = tokio::time::timeout(Duration::from_secs(1), rig.events.recv())
        .await
        .expect("the stream ends within 1 s");
    assert!(end.is_none());
}

#[tokio::test]
async fn the_stick_only_sees_allowed_functions() {
    let mut rig = rig(&[]).await;
    let node = sensor(&keys(0x10), SecurityClass::S2Authenticated);
    rig.stick.set_responder(CONTACT, node.responder());
    rig.stick
        .inject(
            CONTACT,
            &node.secure(&SimNode::supervised(2, &SimNode::door_open())),
        )
        .await;
    let _ = rig.next_real().await;
    rig.stick.wait_sent(2, Duration::from_secs(2)).await;
    for f in rig.stick.functions() {
        assert!(ALLOWED.contains(&f), "function 0x{f:02X} is not allowed");
    }
}

/// Opens the real stick named by `ZWAVE_PORT` and prints what it says. Never run by CI.
#[tokio::test]
#[ignore = "needs a real stick: set ZWAVE_PORT"]
async fn open_live() {
    let port = std::env::var("ZWAVE_PORT").expect("ZWAVE_PORT");
    let cfg = ControllerConfig {
        port: port.into(),
        keys: Keys::default(),
        security: BTreeMap::new(),
        timings: Timings::default(),
    };
    let (ctrl, _events) = Controller::open(cfg, Arc::new(lar_zwave::security::SystemRandom))
        .await
        .unwrap();
    println!("{:#?}", ctrl.info());
    ctrl.close().await;
}

#[tokio::test]
async fn soft_reset_sends_function_0x08_and_returns_on_the_ack() {
    let rig = rig(&[]).await;
    tokio::time::timeout(Duration::from_secs(2), rig.ctrl.soft_reset())
        .await
        .expect("done within 2 s")
        .expect("the stick ACKed");
    assert_eq!(rig.stick.functions().last(), Some(&0x08));
    assert!(ALLOWED.contains(&0x08));
}
