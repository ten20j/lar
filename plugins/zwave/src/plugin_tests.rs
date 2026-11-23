//! Tests of the plugin against `FakeStick` and `FakeBackend` (card PL). Time is paused. The
//! backend's clock does not follow tokio's, so `Rig::step` moves both together.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use lar_plugin_api::testing::{FakeBackend, fake_ctx};
use lar_plugin_api::{ActionCall, ActionDesc, Attributes, Ctx, Health, Integration, PluginConfig};
use lar_zwave::cc::{Report, notification};
use lar_zwave::{Error, Event, NodeId};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::fake::FakeStick;
use crate::{KV_HEARD, Zwave};

const KEY: &str = "00112233445566778899aabbccddeeff";
const HOUR: u64 = 3600;

fn config() -> PluginConfig {
    PluginConfig {
        path: PathBuf::from("plugins/zwave.yaml"),
        text: format!(
            "port: /dev/null\nkeys:\n  s2_authenticated: {KEY}\nnodes:\n  - {{id: 9, name: Front door, kind: contact, security: s2_authenticated}}\n  - {{id: 14, name: Kitchen sink, kind: leak}}\n"
        ),
        redact: vec![KEY.into()],
    }
}

fn note(node: NodeId, kind: u8, event: u8, params: &[u8]) -> Event {
    Event::Report {
        node,
        class: None,
        report: Report::Notification {
            kind,
            event,
            params: params.to_vec(),
        },
    }
}

fn door(node: NodeId, open: bool) -> Event {
    note(
        node,
        notification::ACCESS_CONTROL,
        if open { 0x16 } else { 0x17 },
        &[],
    )
}

struct Rig {
    plugin: Arc<Zwave>,
    ctx: Ctx,
    backend: Arc<FakeBackend>,
    stick: FakeStick,
    cancel: Box<dyn Fn()>,
    handle: JoinHandle<Result<(), lar_plugin_api::PluginError>>,
}

impl Rig {
    /// Sets the plugin up and starts `run`. Nothing runs until the test first yields.
    async fn start(stick: FakeStick, saved: Option<BTreeMap<NodeId, i64>>) -> Rig {
        let (ctx, backend, cancel) = fake_ctx("zwave");
        if let Some(saved) = saved {
            ctx.kv_put_json(KV_HEARD, &saved);
        }
        let mut plugin = Zwave::with_test_stick(Arc::new(stick.clone()));
        plugin.setup(&ctx, &config()).await.unwrap();
        let plugin = Arc::new(plugin);
        let handle = {
            let (plugin, ctx) = (plugin.clone(), ctx.clone());
            tokio::spawn(async move { plugin.run(ctx).await })
        };
        Rig {
            plugin,
            ctx,
            backend,
            stick,
            cancel: Box::new(move || cancel.cancel()),
            handle,
        }
    }

    /// A rig whose first open works.
    async fn working() -> (Rig, mpsc::Sender<Event>) {
        let stick = FakeStick::new();
        let tx = stick.push_open(FakeStick::sample_info(&[2, 9, 12, 14]));
        (Rig::start(stick, None).await, tx)
    }

    async fn settle(&self) {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    /// Moves both clocks forward in chunks of `chunk` seconds.
    async fn step_by(&self, total: u64, chunk: u64) {
        let mut left = total;
        while left > 0 {
            let n = left.min(chunk);
            self.backend
                .set_now(self.ctx.now() + jiff::SignedDuration::from_secs(n as i64));
            tokio::time::advance(Duration::from_secs(n)).await;
            self.settle().await;
            left -= n;
        }
    }

    async fn step(&self, secs: u64) {
        self.step_by(secs, 1).await;
    }

    async fn send(&self, tx: &mpsc::Sender<Event>, ev: Event) {
        tx.send(ev).await.unwrap();
        self.settle().await;
    }

    fn published(&self) -> Vec<(String, String, Attributes)> {
        self.backend
            .published
            .lock()
            .unwrap()
            .iter()
            .map(|(id, s, a)| (id.to_string(), s.clone(), a.clone()))
            .collect()
    }

    fn latest(&self, id: &str) -> Option<(String, Value)> {
        self.published()
            .into_iter()
            .rev()
            .find(|(i, _, _)| i == id)
            .map(|(_, s, a)| (s, Value::Object(a)))
    }

    fn state(&self, id: &str) -> String {
        self.latest(id).map(|l| l.0).unwrap_or_default()
    }

    fn health(&self) -> Vec<Health> {
        self.backend.health.lock().unwrap().clone()
    }

    async fn nodes(&self) -> Value {
        let call = ActionCall {
            domain: "zwave".into(),
            name: "nodes".into(),
            target: vec![],
            data: Value::Null,
        };
        self.plugin.call(&self.ctx, call).await.unwrap()
    }
}

const ALL: [&str; 7] = [
    "binary_sensor.front_door",
    "binary_sensor.front_door_tamper",
    "sensor.front_door_battery",
    "binary_sensor.kitchen_sink_leak",
    "binary_sensor.kitchen_sink_freeze",
    "binary_sensor.kitchen_sink_tamper",
    "sensor.kitchen_sink_battery",
];

#[tokio::test(start_paused = true)]
async fn setup_declares_the_entities_and_the_action() {
    let (ctx, _backend, _cancel) = fake_ctx("zwave");
    let mut plugin = Zwave::with_test_stick(Arc::new(FakeStick::new()));
    let setup = plugin.setup(&ctx, &config()).await.unwrap();
    let ids: Vec<String> = setup.entities.iter().map(|e| e.id.to_string()).collect();
    assert_eq!(ids, ALL, "3 for the contact, 4 for the leak sensor");
    assert_eq!(setup.actions, [ActionDesc::service("zwave", "nodes")]);
    assert_eq!(plugin.domain(), "zwave");
}

#[tokio::test(start_paused = true)]
async fn a_door_report_moves_the_door_entity() {
    let (rig, tx) = Rig::working().await;
    rig.settle().await;
    assert!(rig.published().is_empty(), "nothing before a report");
    assert_eq!(rig.health(), [Health::Ok]);

    rig.send(&tx, door(9, true)).await;
    let (state, attrs) = rig.latest("binary_sensor.front_door").unwrap();
    assert_eq!(state, "on");
    assert_eq!(attrs, json!({"device_class": "door", "node_id": 9}));
    rig.send(&tx, door(9, false)).await;
    assert_eq!(rig.state("binary_sensor.front_door"), "off");
}

#[tokio::test(start_paused = true)]
async fn the_real_ring_sensor_notifications_move_the_door() {
    let (rig, tx) = Rig::working().await;
    let report = |bytes: &[u8]| Event::Report {
        node: 9,
        class: None,
        report: lar_zwave::cc::parse(bytes).unwrap().unwrap(),
    };
    rig.send(&tx, report(&[0x71, 0x05, 0, 0, 0, 0xff, 0x07, 0x02, 0x00]))
        .await;
    assert_eq!(rig.state("binary_sensor.front_door"), "on");
    rig.send(
        &tx,
        report(&[0x71, 0x05, 0, 0, 0, 0xff, 0x07, 0x00, 0x01, 0x02]),
    )
    .await;
    assert_eq!(rig.state("binary_sensor.front_door"), "off");
}

#[tokio::test(start_paused = true)]
async fn tamper_and_its_idle() {
    let (rig, tx) = Rig::working().await;
    rig.send(&tx, note(9, notification::HOME_SECURITY, 0x03, &[]))
        .await;
    assert_eq!(rig.state("binary_sensor.front_door_tamper"), "on");
    rig.send(&tx, note(9, notification::HOME_SECURITY, 0x00, &[0x03]))
        .await;
    assert_eq!(rig.state("binary_sensor.front_door_tamper"), "off");
}

#[tokio::test(start_paused = true)]
async fn leak_and_freeze() {
    let (rig, tx) = Rig::working().await;
    rig.send(&tx, note(14, notification::WATER, 0x02, &[]))
        .await;
    assert_eq!(rig.state("binary_sensor.kitchen_sink_leak"), "on");
    rig.send(&tx, note(14, notification::WATER, 0x00, &[]))
        .await;
    assert_eq!(rig.state("binary_sensor.kitchen_sink_leak"), "off");
    rig.send(&tx, note(14, notification::HEAT, 0x05, &[])).await;
    let (state, attrs) = rig.latest("binary_sensor.kitchen_sink_freeze").unwrap();
    assert_eq!(state, "on");
    assert_eq!(attrs, json!({"device_class": "cold", "node_id": 14}));
    rig.send(&tx, note(14, notification::HEAT, 0x00, &[])).await;
    assert_eq!(rig.state("binary_sensor.kitchen_sink_freeze"), "off");
}

#[tokio::test(start_paused = true)]
async fn battery_levels_and_low() {
    let (rig, tx) = Rig::working().await;
    let battery = |level, low| Event::Report {
        node: 9,
        class: None,
        report: Report::Battery { level, low },
    };
    rig.send(&tx, battery(87, false)).await;
    let (state, attrs) = rig.latest("sensor.front_door_battery").unwrap();
    assert_eq!(state, "87");
    assert_eq!(
        attrs,
        json!({"device_class": "battery", "node_id": 9, "unit_of_measurement": "%", "state_class": "measurement"})
    );
    rig.send(&tx, battery(0, true)).await;
    let (state, attrs) = rig.latest("sensor.front_door_battery").unwrap();
    assert_eq!(state, "0");
    assert_eq!(attrs["low_battery"], json!(true));
}

#[tokio::test(start_paused = true)]
async fn a_binary_sensor_report_moves_the_door() {
    let (rig, tx) = Rig::working().await;
    let ev = Event::Report {
        node: 9,
        class: None,
        report: Report::BinarySensor { value: true },
    };
    rig.send(&tx, ev).await;
    assert_eq!(rig.state("binary_sensor.front_door"), "on");
}

#[tokio::test(start_paused = true)]
async fn an_unconfigured_node_publishes_nothing_and_is_listed() {
    let (rig, tx) = Rig::working().await;
    rig.send(&tx, door(12, true)).await;
    assert!(rig.published().is_empty());
    let table = rig.nodes().await;
    let row = |id: u64| {
        table["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == json!(id))
            .cloned()
            .unwrap()
    };
    assert_eq!(row(12)["configured"], json!(false));
    assert!(row(12)["last_heard"].is_string());
    assert_eq!(row(9)["configured"], json!(true));
    assert_eq!(row(9)["name"], json!("Front door"));
    assert_eq!(row(9)["class"], json!("s2_authenticated"));
    assert_eq!(
        table["stick"],
        json!("stick OK: Z-Wave 7.21, home ABCD1234, 4 nodes")
    );
    let ids: Vec<_> = table["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].clone())
        .collect();
    assert_eq!(ids, [json!(2), json!(9), json!(12), json!(14)]);
}

#[tokio::test(start_paused = true)]
async fn a_quiet_node_goes_unavailable_and_comes_back_with_its_last_values() {
    let (rig, tx) = Rig::working().await;
    rig.send(&tx, door(9, true)).await;
    // The kitchen sink keeps reporting, so the radio is not silent (D125).
    for _ in 0..24 {
        rig.step_by(HOUR, 60).await;
        rig.send(&tx, Event::Heard { node: 14 }).await;
    }
    rig.step_by(HOUR - 60, 60).await;
    assert_eq!(rig.state("binary_sensor.front_door"), "on");
    rig.step_by(60, 60).await;
    assert_eq!(rig.state("binary_sensor.front_door"), "unavailable");
    assert_eq!(rig.state("sensor.front_door_battery"), "unavailable");
    rig.send(&tx, Event::Heard { node: 9 }).await;
    assert_eq!(rig.state("binary_sensor.front_door"), "on");
    assert_eq!(
        rig.state("sensor.front_door_battery"),
        "unknown",
        "no battery report was ever seen"
    );
    assert_eq!(rig.health().last(), Some(&Health::Ok));
}

#[tokio::test(start_paused = true)]
async fn an_outage_makes_everything_unavailable_then_heals() {
    let stick = FakeStick::new();
    let first = stick.push_open(FakeStick::sample_info(&[9, 14]));
    for _ in 0..7 {
        stick.push_open_error(Error::Busy("/dev/x".into()));
    }
    let _second = stick.push_open(FakeStick::sample_info(&[9, 14]));
    let rig = Rig::start(stick, None).await;
    rig.send(&first, door(9, true)).await;
    drop(first);
    rig.settle().await;
    // The stream ended: Down at once, with the reopen after 1 s.
    assert!(matches!(rig.health().last(), Some(Health::Down(_))));
    assert_eq!(rig.stick.opens(), 1);
    rig.step(1).await;
    assert_eq!(rig.stick.opens(), 2);
    match rig.health().last() {
        Some(Health::Down(text)) => assert!(text.contains("busy"), "{text}"),
        other => panic!("{other:?}"),
    }
    rig.step(100).await;
    assert_eq!(rig.state("binary_sensor.front_door"), "on", "not yet");
    rig.step(25).await;
    for id in ALL {
        assert_eq!(rig.state(id), "unavailable", "{id}");
    }
    // The ninth open works.
    rig.step(80).await;
    assert_eq!(rig.stick.opens(), 9);
    assert_eq!(rig.health().last(), Some(&Health::Ok));
    assert_eq!(rig.state("binary_sensor.front_door"), "on");
    assert_eq!(rig.state("binary_sensor.kitchen_sink_leak"), "unknown");
}

#[tokio::test(start_paused = true)]
async fn the_first_failures_wait_one_then_two_seconds() {
    let stick = FakeStick::new();
    stick.push_open_error(Error::Busy("/dev/x".into()));
    stick.push_open_error(Error::Timeout("the first reply"));
    let _tx = stick.push_open(FakeStick::sample_info(&[9]));
    let rig = Rig::start(stick, None).await;
    rig.settle().await;
    assert_eq!(rig.stick.opens(), 1);
    assert!(matches!(rig.health().last(), Some(Health::Down(t)) if t.contains("busy")));
    rig.step(1).await;
    assert_eq!(rig.stick.opens(), 2);
    rig.step(1).await;
    assert_eq!(rig.stick.opens(), 2);
    rig.step(1).await;
    assert_eq!(rig.stick.opens(), 3);
    assert_eq!(rig.health().last(), Some(&Health::Ok));
}

#[tokio::test(start_paused = true)]
async fn the_stream_ending_means_down_then_reopen() {
    let stick = FakeStick::new();
    let first = stick.push_open(FakeStick::sample_info(&[9]));
    let _second = stick.push_open(FakeStick::sample_info(&[9]));
    let rig = Rig::start(stick, None).await;
    rig.settle().await;
    assert_eq!(rig.health(), [Health::Ok]);
    drop(first);
    rig.settle().await;
    assert!(matches!(rig.health().last(), Some(Health::Down(_))));
    rig.step(1).await;
    assert_eq!(rig.stick.opens(), 2);
    assert_eq!(rig.health().last(), Some(&Health::Ok));
}

#[tokio::test(start_paused = true)]
async fn after_a_restart_old_times_still_count() {
    let stick = FakeStick::new();
    let _tx = stick.push_open(FakeStick::sample_info(&[9, 14]));
    // The fake backend's clock starts at 2026-01-01T00:00:00Z.
    let now = 1_767_225_600_i64;
    let saved = BTreeMap::from([(9u16, now - 26 * 3600), (14u16, now - 3600)]);
    let rig = Rig::start(stick, Some(saved)).await;
    rig.settle().await;
    assert_eq!(rig.state("binary_sensor.front_door"), "unavailable");
    assert_eq!(rig.state("sensor.front_door_battery"), "unavailable");
    let sink: Vec<_> = rig
        .published()
        .into_iter()
        .filter(|(id, _, _)| id.contains("kitchen_sink"))
        .collect();
    assert!(
        sink.is_empty(),
        "heard an hour ago: nothing published, {sink:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn last_heard_times_are_saved() {
    let (rig, tx) = Rig::working().await;
    rig.send(&tx, Event::Heard { node: 14 }).await;
    rig.step(60).await;
    let raw = rig
        .backend
        .kv
        .lock()
        .unwrap()
        .get(KV_HEARD)
        .cloned()
        .unwrap();
    let saved: BTreeMap<NodeId, i64> = serde_json::from_slice(&raw).unwrap();
    assert!(saved.contains_key(&14));
}

#[tokio::test(start_paused = true)]
async fn three_undecryptable_frames_degrade_health_until_a_report() {
    let (rig, tx) = Rig::working().await;
    let bad = || Event::Undecryptable {
        node: 9,
        reason: "no SPAN".into(),
    };
    rig.send(&tx, bad()).await;
    rig.send(&tx, bad()).await;
    assert_eq!(rig.health(), [Health::Ok]);
    rig.send(&tx, bad()).await;
    match rig.health().last() {
        Some(Health::Degraded(text)) => assert!(text.contains("node 9 (Front door)"), "{text}"),
        other => panic!("{other:?}"),
    }
    rig.send(&tx, door(9, true)).await;
    assert_eq!(rig.health().last(), Some(&Health::Ok));
}

#[tokio::test(start_paused = true)]
async fn a_device_reset_degrades_health() {
    let (rig, tx) = Rig::working().await;
    let ev = Event::Report {
        node: 9,
        class: None,
        report: Report::DeviceResetLocally,
    };
    rig.send(&tx, ev).await;
    assert_eq!(
        rig.health().last(),
        Some(&Health::Degraded(
            "node 9 (Front door) was reset at the device".into()
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn cancelling_closes_the_stick_within_a_second() {
    let (rig, _tx) = Rig::working().await;
    rig.settle().await;
    (rig.cancel)();
    let done = tokio::time::timeout(Duration::from_secs(1), rig.handle).await;
    assert!(matches!(done, Ok(Ok(Ok(())))), "{done:?}");
    assert_eq!(rig.stick.closed(), 1);
}

#[tokio::test(start_paused = true)]
async fn no_key_text_reaches_debug_or_health() {
    let stick = FakeStick::new();
    stick.push_open_error(Error::Open {
        path: "/dev/x".into(),
        reason: format!("odd failure mentioning {KEY}"),
    });
    let rig = Rig::start(stick, None).await;
    rig.settle().await;
    assert!(!format!("{:?}", rig.plugin).contains(KEY));
    for h in rig.health() {
        assert!(!format!("{h:?}").contains(KEY), "{h:?}");
    }
    assert!(matches!(rig.health().last(), Some(Health::Down(_))));
}

#[tokio::test(start_paused = true)]
async fn a_silent_radio_gets_one_soft_reset_and_reports_down_until_a_sensor_speaks() {
    let stick = FakeStick::new();
    let first = stick.push_open(FakeStick::sample_info(&[9, 14]));
    let second = stick.push_open(FakeStick::sample_info(&[9, 14]));
    let rig = Rig::start(stick, None).await;
    rig.send(&first, door(9, true)).await;
    rig.step_by(2 * HOUR - 60, 60).await;
    assert_eq!(rig.stick.soft_resets(), 0, "not yet");
    assert_eq!(rig.state("binary_sensor.front_door"), "on");
    rig.step_by(60, 60).await;
    // Two hours with no node: soft reset, stick closed, everything unavailable, down.
    assert_eq!(rig.stick.soft_resets(), 1);
    assert_eq!(rig.stick.closed(), 1);
    for id in ALL {
        assert_eq!(rig.state(id), "unavailable", "{id}");
    }
    match rig.health().last() {
        Some(Health::Down(text)) => {
            assert!(text.contains("2 hours"), "{text}");
            assert!(text.contains("unplug the stick"), "{text}");
        }
        other => panic!("{other:?}"),
    }
    // The stick opens again after the reset wait, and stays down while nothing is heard.
    assert_eq!(rig.stick.opens(), 1);
    rig.step(5).await;
    assert_eq!(rig.stick.opens(), 2);
    assert!(matches!(rig.health().last(), Some(Health::Down(_))));
    assert_eq!(rig.state("binary_sensor.front_door"), "unavailable");
    // A second silent window brings no second reset.
    rig.step_by(3 * HOUR, 60).await;
    assert_eq!(rig.stick.soft_resets(), 1);
    assert_eq!(rig.stick.opens(), 2);
    // Any frame heals it, with the last known values.
    rig.send(&second, Event::Heard { node: 14 }).await;
    assert_eq!(rig.health().last(), Some(&Health::Ok));
    assert_eq!(rig.state("binary_sensor.front_door"), "on");
}

#[tokio::test(start_paused = true)]
async fn after_a_healed_silence_the_next_silence_gets_its_own_reset() {
    let stick = FakeStick::new();
    let first = stick.push_open(FakeStick::sample_info(&[9]));
    let _second = stick.push_open(FakeStick::sample_info(&[9]));
    let third = stick.push_open(FakeStick::sample_info(&[9]));
    let _fourth = stick.push_open(FakeStick::sample_info(&[9]));
    let rig = Rig::start(stick, None).await;
    rig.settle().await;
    drop(first);
    rig.settle().await;
    rig.step(1).await;
    assert_eq!(rig.stick.opens(), 2);
    rig.step_by(2 * HOUR, 60).await;
    assert_eq!(rig.stick.soft_resets(), 1);
    // The reset closed the second session; the third one hears a node.
    rig.step(5).await;
    assert_eq!(rig.stick.opens(), 3);
    rig.send(&third, Event::Heard { node: 9 }).await;
    assert_eq!(rig.health().last(), Some(&Health::Ok));
    rig.step_by(2 * HOUR, 60).await;
    assert_eq!(rig.stick.soft_resets(), 2);
}

#[tokio::test(start_paused = true)]
async fn hourly_reports_keep_the_radio_from_counting_as_silent() {
    let (rig, tx) = Rig::working().await;
    for _ in 0..6 {
        rig.step_by(HOUR, 60).await;
        rig.send(&tx, Event::Heard { node: 9 }).await;
    }
    assert_eq!(rig.stick.soft_resets(), 0);
    assert_eq!(rig.health().last(), Some(&Health::Ok));
}
