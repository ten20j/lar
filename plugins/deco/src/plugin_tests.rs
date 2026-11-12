//! Tests of the plugin against `FakeApi` and `FakeBackend` (card PL). Time is paused. The
//! backend's clock does not follow tokio's, so `Rig::step` moves both one second at a time.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use lar_plugin_api::testing::{FakeBackend, fake_ctx};
use lar_plugin_api::{
    ActionCall, ActionDesc, Attributes, Ctx, Health, Integration, PluginConfig, PluginError,
};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::fake::FakeApi;
use crate::model::{Client, Connection, DecoUnit, Mac};
use crate::presence::{Saved, Seen};
use crate::{ApiError, Deco, Timings};

const JIM: &str = "aa:00:00:00:00:01";
const STACY: &str = "aa:00:00:00:00:02";
const TV: &str = "aa:00:00:00:00:09";
const UNIT1: &str = "bb:00:00:00:00:01";
const UNIT2: &str = "bb:00:00:00:00:02";

fn mac(s: &str) -> Mac {
    Mac::parse(s).unwrap()
}

fn unit(m: &str, name: &str, main: bool) -> DecoUnit {
    DecoUnit {
        mac: mac(m),
        name: name.into(),
        ip: Some("192.168.68.1".into()),
        main,
        model: "X55".into(),
        hardware: "1.0".into(),
        firmware: "1.2.3".into(),
    }
}

fn client(m: &str, name: &str, on: Option<&str>) -> Client {
    Client {
        mac: mac(m),
        name: name.into(),
        ip: Some("192.168.68.20".into()),
        online: true,
        connection: Connection::Band5,
        interface: "main".into(),
        unit: on.map(mac),
    }
}

fn timings() -> Timings {
    Timings {
        poll: Some(Duration::from_secs(10)),
        consider_home: Some(Duration::from_secs(60)),
        outage: Some(Duration::from_secs(120)),
        units: Some(Duration::from_secs(1000)),
        refresh_wait: Some(Duration::from_secs(5)),
    }
}

fn config(text: &str) -> PluginConfig {
    PluginConfig {
        path: PathBuf::from("plugins/deco.yaml"),
        text: text.into(),
        redact: vec![],
    }
}

fn good_config() -> PluginConfig {
    config(
        "host: 192.168.68.1\npassword: pw-secret\npeople:\n  - name: Jim\n    macs: [AA-00-00-00-00-01]\n  - name: Stacy\n    macs: [aa:00:00:00:00:02]\n",
    )
}

fn call(name: &str) -> ActionCall {
    ActionCall {
        domain: "deco".into(),
        name: name.into(),
        target: vec![],
        data: Value::Null,
    }
}

struct Rig {
    plugin: Arc<Deco>,
    ctx: Ctx,
    backend: Arc<FakeBackend>,
    cancel: Box<dyn Fn()>,
    handle: JoinHandle<Result<(), PluginError>>,
}

impl Rig {
    /// Sets the plugin up and starts `run`. Nothing runs until the test first yields.
    async fn start(api: Arc<FakeApi>, t: Timings, saved: Option<Saved>) -> Rig {
        let (ctx, backend, cancel) = fake_ctx("deco");
        if let Some(saved) = saved {
            ctx.kv_put_json("presence", &saved);
        }
        let mut plugin = Deco::with_test_api(api.clone(), t);
        plugin.setup(&ctx, &good_config()).await.unwrap();
        let plugin = Arc::new(plugin);
        let handle = {
            let (plugin, ctx) = (plugin.clone(), ctx.clone());
            tokio::spawn(async move { plugin.run(ctx).await })
        };
        Rig {
            plugin,
            ctx,
            backend,
            cancel: Box::new(move || cancel.cancel()),
            handle,
        }
    }

    async fn settle(&self) {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    /// Moves both clocks forward, one second at a time.
    async fn step(&self, secs: u64) {
        for _ in 0..secs {
            self.backend
                .set_now(self.ctx.now() + jiff::SignedDuration::from_secs(1));
            tokio::time::advance(Duration::from_secs(1)).await;
            self.settle().await;
        }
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

    /// The latest state and attributes published for `id`.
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

    async fn clients(&self) -> Value {
        self.plugin.call(&self.ctx, call("clients")).await.unwrap()
    }
}

/// One Deco unit; Jim's phone and a TV on it.
fn simple_api() -> Arc<FakeApi> {
    let api = Arc::new(FakeApi::new());
    api.script_units(Ok(vec![unit(UNIT1, "Living room", true)]));
    api.script_clients(
        Some(mac(UNIT1)),
        Ok(vec![
            client(JIM, "Jim's iPhone", Some(UNIT1)),
            client(TV, "TV", Some(UNIT1)),
        ]),
    );
    api
}

#[tokio::test(start_paused = true)]
async fn setup_declares_the_entities_and_actions() {
    let (ctx, _backend, _cancel) = fake_ctx("deco");
    let mut plugin = Deco::with_test_api(Arc::new(FakeApi::new()), timings());
    let setup = plugin.setup(&ctx, &good_config()).await.unwrap();
    let ids: Vec<(String, Option<String>)> = setup
        .entities
        .iter()
        .map(|e| (e.id.to_string(), e.name.clone()))
        .collect();
    assert_eq!(
        ids,
        [
            ("device_tracker.jim".to_string(), Some("Jim".to_string())),
            (
                "device_tracker.stacy".to_string(),
                Some("Stacy".to_string())
            ),
            (
                "binary_sensor.adult_home".to_string(),
                Some("Adult home".to_string())
            ),
            (
                "sensor.deco_clients_online".to_string(),
                Some("Devices online".to_string())
            ),
        ]
    );
    assert_eq!(
        setup.actions,
        [
            ActionDesc::service("deco", "clients"),
            ActionDesc::service("deco", "refresh")
        ]
    );
    assert_eq!(plugin.domain(), "deco");
}

#[tokio::test(start_paused = true)]
async fn bad_config_names_the_field() {
    let (ctx, _backend, _cancel) = fake_ctx("deco");
    let mut plugin = Deco::with_test_api(Arc::new(FakeApi::new()), timings());
    let bad =
        config("host: 192.168.68.1\npassword: pw\npeople:\n  - name: Jim\n    macs: [\"aa:bb\"]\n");
    let err = plugin.setup(&ctx, &bad).await.unwrap_err();
    assert!(
        matches!(&err, PluginError::Config(m) if m.contains("people[0].macs[0]")),
        "{err}"
    );
    let bad = config("host: 192.168.68.1\npassword: pw\nbogus: 1\n");
    let err = plugin.setup(&ctx, &bad).await.unwrap_err();
    assert!(matches!(err, PluginError::Config(_)), "{err}");
}

#[tokio::test(start_paused = true)]
async fn the_first_working_poll_publishes_everything() {
    let api = simple_api();
    api.fail_all(ApiError::Unreachable("down".into()));
    let rig = Rig::start(api.clone(), timings(), None).await;
    rig.step(30).await;
    assert!(rig.published().is_empty(), "nothing before a working poll");

    api.heal();
    rig.step(10).await;
    let p = rig.published();
    assert_eq!(p.len(), 4, "{p:?}");
    let (state, attrs) = rig.latest("device_tracker.jim").unwrap();
    assert_eq!(state, "home");
    assert_eq!(
        attrs,
        json!({
            "friendly_name": "Jim",
            "source_type": "router",
            "mac": JIM,
            "ip": "192.168.68.20",
            "host_name": "Jim's iPhone",
            "deco": "Living room",
            "connection": "5 GHz",
        })
    );
    // Stacy has never been seen and the grace period has not ended.
    let (state, attrs) = rig.latest("device_tracker.stacy").unwrap();
    assert_eq!(state, "unknown");
    assert_eq!(
        attrs,
        json!({"friendly_name": "Stacy", "source_type": "router"})
    );
    let (state, attrs) = rig.latest("binary_sensor.adult_home").unwrap();
    assert_eq!(state, "on");
    assert_eq!(
        attrs,
        json!({"friendly_name": "Adult home", "device_class": "presence", "people_home": ["Jim"]})
    );
    let (state, attrs) = rig.latest("sensor.deco_clients_online").unwrap();
    assert_eq!(state, "2");
    assert_eq!(
        attrs,
        json!({"friendly_name": "Devices online", "state_class": "measurement", "icon": "mdi:lan-connect"})
    );
    assert_eq!(rig.health().last(), Some(&Health::Ok));
}

#[tokio::test(start_paused = true)]
async fn an_identical_poll_publishes_nothing() {
    let api = simple_api();
    let rig = Rig::start(api.clone(), timings(), None).await;
    rig.settle().await;
    assert_eq!(rig.published().len(), 4);
    let calls = api.calls().len();
    rig.step(40).await;
    assert!(api.calls().len() > calls, "more polls happened");
    assert_eq!(rig.published().len(), 4, "{:?}", rig.published());
    assert_eq!(rig.health(), [Health::Ok], "and health did not repeat");
}

#[tokio::test(start_paused = true)]
async fn leaving_takes_consider_home_and_returning_is_at_once() {
    let api = simple_api();
    let rig = Rig::start(api.clone(), timings(), None).await;
    rig.settle().await;
    assert_eq!(rig.state("device_tracker.jim"), "home");
    let last_seen = rig.ctx.now();

    api.script_clients(Some(mac(UNIT1)), Ok(vec![client(TV, "TV", Some(UNIT1))]));
    rig.step(50).await;
    assert_eq!(
        rig.state("device_tracker.jim"),
        "home",
        "still in the grace period"
    );
    assert_eq!(rig.state("binary_sensor.adult_home"), "on");
    rig.step(10).await;
    let (state, attrs) = rig.latest("device_tracker.jim").unwrap();
    assert_eq!(state, "not_home");
    assert_eq!(attrs["away_since"], json!(last_seen.to_string()));
    assert_eq!(rig.state("sensor.deco_clients_online"), "1");

    api.script_clients(
        Some(mac(UNIT1)),
        Ok(vec![client(JIM, "Jim's iPhone", Some(UNIT1))]),
    );
    rig.step(10).await;
    let (state, attrs) = rig.latest("device_tracker.jim").unwrap();
    assert_eq!(state, "home");
    assert!(attrs.get("away_since").is_none());
}

#[tokio::test(start_paused = true)]
async fn an_outage_makes_trackers_unavailable_and_health_down_then_heals() {
    let api = simple_api();
    let rig = Rig::start(api.clone(), timings(), None).await;
    rig.settle().await;
    assert_eq!(rig.state("device_tracker.jim"), "home");

    api.fail_all(ApiError::Unreachable("down".into()));
    rig.step(60).await;
    assert_eq!(rig.state("device_tracker.jim"), "home", "keeps its state");
    assert_eq!(rig.state("sensor.deco_clients_online"), "2");
    assert_eq!(
        rig.health().last(),
        Some(&Health::Degraded("the Deco is not answering".into()))
    );

    rig.step(70).await;
    assert_eq!(rig.state("device_tracker.jim"), "unavailable");
    assert_eq!(rig.state("binary_sensor.adult_home"), "unavailable");
    assert_eq!(rig.state("sensor.deco_clients_online"), "unavailable");

    rig.step(60).await;
    api.heal();
    rig.step(10).await;
    assert_eq!(rig.state("device_tracker.jim"), "home");
    assert_eq!(rig.state("binary_sensor.adult_home"), "on");
    assert_eq!(rig.state("sensor.deco_clients_online"), "2");
    // One `Down` only, with its minutes fixed when it began.
    assert_eq!(
        rig.health(),
        [
            Health::Ok,
            Health::Degraded("the Deco is not answering".into()),
            Health::Down(
                "the Deco has not answered for 2 minutes: the Deco did not answer: down".into()
            ),
            Health::Ok,
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_failure_from_the_start_ends_in_unavailable() {
    let api = simple_api();
    api.fail_all(ApiError::Unreachable("down".into()));
    let rig = Rig::start(api, timings(), None).await;
    rig.step(100).await;
    assert!(rig.published().is_empty());
    rig.step(40).await;
    assert_eq!(rig.state("device_tracker.jim"), "unavailable");
    assert_eq!(rig.state("sensor.deco_clients_online"), "unavailable");
    assert!(matches!(rig.health().last(), Some(Health::Down(_))));
}

#[tokio::test(start_paused = true)]
async fn the_password_never_reaches_a_health_reason() {
    let api = simple_api();
    api.fail_all(ApiError::Unreachable("refused with pw-secret".into()));
    let rig = Rig::start(api, timings(), None).await;
    rig.step(150).await;
    let health = format!("{:?}", rig.health());
    assert!(health.contains("Down"), "{health}");
    assert!(!health.contains("pw-secret"), "{health}");
}

#[tokio::test(start_paused = true)]
async fn when_every_unit_fails_default_is_asked_once() {
    let api = Arc::new(FakeApi::new());
    api.script_units(Ok(vec![
        unit(UNIT1, "Living room", true),
        unit(UNIT2, "Bedroom", false),
    ]));
    api.script_clients(Some(mac(UNIT1)), Err(ApiError::Unreachable("x".into())));
    api.script_clients(Some(mac(UNIT2)), Err(ApiError::Protocol("y".into())));
    api.script_clients(None, Ok(vec![client(JIM, "Jim's iPhone", None)]));
    let rig = Rig::start(api.clone(), timings(), None).await;
    rig.settle().await;
    assert_eq!(
        api.calls(),
        [
            "units",
            "clients bb:00:00:00:00:01",
            "clients bb:00:00:00:00:02",
            "clients default"
        ]
    );
    let (state, attrs) = rig.latest("device_tracker.jim").unwrap();
    assert_eq!(state, "home");
    assert!(
        attrs.get("deco").is_none(),
        "default does not say which unit"
    );
    assert_eq!(rig.health(), [Health::Ok]);
}

#[tokio::test(start_paused = true)]
async fn one_failing_unit_is_filled_in_from_default() {
    let api = Arc::new(FakeApi::new());
    api.script_units(Ok(vec![
        unit(UNIT1, "Living room", true),
        unit(UNIT2, "Bedroom", false),
    ]));
    api.script_clients(
        Some(mac(UNIT1)),
        Ok(vec![client(JIM, "Jim's iPhone", Some(UNIT1))]),
    );
    api.script_clients(Some(mac(UNIT2)), Err(ApiError::Unreachable("x".into())));
    api.script_clients(None, Ok(vec![client(STACY, "Stacy's phone", None)]));
    let rig = Rig::start(api, timings(), None).await;
    rig.settle().await;
    assert_eq!(rig.state("device_tracker.jim"), "home");
    assert_eq!(rig.state("device_tracker.stacy"), "home");
    assert_eq!(rig.state("sensor.deco_clients_online"), "2");
}

#[tokio::test(start_paused = true)]
async fn a_wrong_password_stops_all_polling() {
    let api = simple_api();
    api.fail_all(ApiError::WrongPassword {
        attempts_left: Some(4),
    });
    let rig = Rig::start(api.clone(), timings(), None).await;
    rig.step(30).await;
    let calls = api.calls().len();
    assert!(calls >= 1);
    rig.step(300).await;
    assert_eq!(api.calls().len(), calls, "no more requests");
    assert_eq!(
        rig.health(),
        [Health::Down(
            "the Deco rejected the owner password (4 attempts left)".into()
        )]
    );
    // `deco.refresh` still answers, with the same reason and without asking the Deco.
    let err = rig
        .plugin
        .call(&rig.ctx, call("refresh"))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("rejected the owner password"),
        "{err}"
    );
    assert_eq!(api.calls().len(), calls);
    // The run loop is still alive and still stops on request.
    (rig.cancel)();
    assert!(rig.handle.await.unwrap().is_ok());
}

#[tokio::test(start_paused = true)]
async fn a_login_backoff_is_degraded() {
    let api = simple_api();
    api.fail_all(ApiError::LoginBackoff(60));
    let rig = Rig::start(api, timings(), None).await;
    rig.step(20).await;
    assert_eq!(
        rig.health(),
        [Health::Degraded(ApiError::LoginBackoff(60).to_string())]
    );
}

#[tokio::test(start_paused = true)]
async fn sightings_are_saved_and_a_restart_keeps_the_grace_period() {
    let api = simple_api();
    let rig = Rig::start(api, timings(), None).await;
    rig.settle().await;
    let saved: Saved =
        serde_json::from_slice(rig.backend.kv.lock().unwrap().get("presence").unwrap()).unwrap();
    assert_eq!(saved.keys().collect::<Vec<_>>(), ["jim"]);
    assert_eq!(saved["jim"].last_seen, rig.ctx.now());
    assert_eq!(saved["jim"].mac, mac(JIM));
    (rig.cancel)();
    rig.handle.await.unwrap().unwrap();

    // A new plugin starts 5 minutes after Jim was last seen. He is not in its first poll.
    let (ctx, backend, cancel) = fake_ctx("deco");
    let last_seen = ctx.now() - jiff::SignedDuration::from_secs(300);
    let mut old = Saved::new();
    old.insert(
        "jim".into(),
        Seen {
            last_seen,
            mac: mac(JIM),
            ip: Some("192.168.68.20".into()),
            unit: Some("Living room".into()),
            connection: Some("5 GHz".into()),
        },
    );
    ctx.kv_put_json("presence", &old);
    let api = Arc::new(FakeApi::new());
    api.script_units(Ok(vec![unit(UNIT1, "Living room", true)]));
    api.script_clients(Some(mac(UNIT1)), Ok(vec![client(TV, "TV", Some(UNIT1))]));
    let mut t = timings();
    t.consider_home = Some(Duration::from_secs(600));
    let mut plugin = Deco::with_test_api(api, t);
    plugin.setup(&ctx, &good_config()).await.unwrap();
    let plugin = Arc::new(plugin);
    let handle = {
        let (plugin, ctx) = (plugin.clone(), ctx.clone());
        tokio::spawn(async move { plugin.run(ctx).await })
    };
    let rig = Rig {
        plugin,
        ctx,
        backend,
        cancel: Box::new(move || cancel.cancel()),
        handle,
    };
    rig.settle().await;
    let (state, attrs) = rig.latest("device_tracker.jim").unwrap();
    assert_eq!(state, "home", "5 of 10 minutes have passed");
    assert_eq!(attrs["ip"], "192.168.68.20", "the saved sighting is shown");
    assert_eq!(rig.state("device_tracker.stacy"), "unknown");
    rig.step(290).await;
    assert_eq!(rig.state("device_tracker.jim"), "home");
    rig.step(10).await;
    assert_eq!(rig.state("device_tracker.jim"), "not_home");
}

#[tokio::test(start_paused = true)]
async fn an_unreadable_saved_value_starts_empty() {
    let (ctx, _backend, _cancel) = fake_ctx("deco");
    ctx.kv_put("presence", b"not json".to_vec());
    let mut plugin = Deco::with_test_api(simple_api(), timings());
    plugin.setup(&ctx, &good_config()).await.unwrap();
    let plugin = Arc::new(plugin);
    let handle = {
        let (plugin, ctx) = (plugin.clone(), ctx.clone());
        tokio::spawn(async move { plugin.run(ctx).await })
    };
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert!(!handle.is_finished());
    let clients = plugin.call(&ctx, call("clients")).await.unwrap();
    assert_eq!(clients["clients"].as_array().unwrap().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn deco_clients_is_empty_before_the_first_poll_then_sorted_with_people() {
    let api = Arc::new(FakeApi::new());
    api.script_units(Ok(vec![
        unit(UNIT1, "Living room", true),
        unit(UNIT2, "Bedroom", false),
    ]));
    api.script_clients(
        Some(mac(UNIT1)),
        Ok(vec![
            client(TV, "Zed's TV", Some(UNIT1)),
            client(JIM, "Jim's iPhone", Some(UNIT1)),
        ]),
    );
    api.script_clients(
        Some(mac(UNIT2)),
        Ok(vec![client("aa:00:00:00:00:0a", "Alexa", Some(UNIT2))]),
    );
    api.fail_all(ApiError::Unreachable("down".into()));
    let rig = Rig::start(api.clone(), timings(), None).await;
    rig.step(5).await;
    assert_eq!(
        rig.clients().await,
        json!({"updated": null, "units": [], "clients": []})
    );

    api.heal();
    rig.step(10).await;
    let got = rig.clients().await;
    assert_eq!(
        got["units"],
        json!([
            {"mac": UNIT1, "name": "Living room", "ip": "192.168.68.1", "main": true, "model": "X55", "firmware": "1.2.3"},
            {"mac": UNIT2, "name": "Bedroom", "ip": "192.168.68.1", "main": false, "model": "X55", "firmware": "1.2.3"},
        ])
    );
    let row = |m: &str, name: &str, unit: &str, person: Value| {
        json!({"mac": m, "name": name, "ip": "192.168.68.20", "unit": unit,
               "connection": "5 GHz", "interface": "main", "online": true, "person": person})
    };
    assert_eq!(
        got["clients"],
        json!([
            row("aa:00:00:00:00:0a", "Alexa", "Bedroom", Value::Null),
            row(JIM, "Jim's iPhone", "Living room", json!("Jim")),
            row(TV, "Zed's TV", "Living room", Value::Null),
        ])
    );
    let updated: jiff::Timestamp = got["updated"].as_str().unwrap().parse().unwrap();
    assert!(updated <= rig.ctx.now());
}

#[tokio::test(start_paused = true)]
async fn deco_refresh_polls_at_once_and_returns_the_count() {
    let api = simple_api();
    let rig = Rig::start(api.clone(), timings(), None).await;
    rig.step(3).await;
    let before = api.calls().len();
    let answer = rig.plugin.call(&rig.ctx, call("refresh")).await.unwrap();
    assert_eq!(answer, json!({"clients": 2}));
    assert_eq!(
        api.calls().len(),
        before + 1,
        "one more client list, and the units list was not asked again"
    );
    assert_eq!(rig.ctx.now(), "2026-01-01T00:00:03Z".parse().unwrap());
}

#[tokio::test(start_paused = true)]
async fn deco_refresh_fails_with_the_polls_error() {
    let api = simple_api();
    let rig = Rig::start(api.clone(), timings(), None).await;
    rig.settle().await;
    api.fail_all(ApiError::Unreachable("down".into()));
    let err = rig
        .plugin
        .call(&rig.ctx, call("refresh"))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("the Deco did not answer: down"),
        "{err}"
    );
}

#[tokio::test(start_paused = true)]
async fn an_unknown_action_is_refused() {
    let rig = Rig::start(simple_api(), timings(), None).await;
    let err = rig.plugin.call(&rig.ctx, call("reboot")).await.unwrap_err();
    assert!(matches!(err, PluginError::UnknownAction(_)), "{err}");
}

#[tokio::test(start_paused = true)]
async fn cancelling_saves_logs_out_and_returns_within_a_second() {
    let api = simple_api();
    let rig = Rig::start(api.clone(), timings(), None).await;
    rig.step(5).await;
    (rig.cancel)();
    let started = tokio::time::Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(1), rig.handle)
        .await
        .expect("run returned within 1 s")
        .unwrap();
    assert!(result.is_ok());
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(api.calls().last().map(String::as_str), Some("logout"));
    assert!(rig.backend.kv.lock().unwrap().contains_key("presence"));
}
