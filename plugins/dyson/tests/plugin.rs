//! The Dyson plugin against two mock Dysons on loopback (card DC). Real time, generous margins.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lar_plugin_api::testing::{FakeBackend, fake_ctx};
use lar_plugin_api::{
    ActionCall, Attributes, Ctx, EntityId, Health, Integration, PluginConfig, PluginError,
};
use lar_plugin_dyson::{Dyson, DysonConfig, Timings};
use mock_dyson::{DeviceSpec, Handle, MockDyson};
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tracing::field::{Field, Visit};

const OFFICE: &str = "AB1-US-ABC1234A";
const STUDY: &str = "CD2-GB-XYZ9876B";
const CRED_OFFICE: &str = "office-credential-aaaa1111";
const CRED_STUDY: &str = "study-credential-bbbb2222";
const CRED_WRONG: &str = "wrong-credential-cccc3333";
const ALL_SECRETS: [&str; 3] = [CRED_OFFICE, CRED_STUDY, CRED_WRONG];

fn timings() -> Timings {
    Timings {
        backoff_base: Duration::from_millis(50),
        backoff_max: Duration::from_millis(500),
        first_state: Duration::from_secs(1),
        connect_wait: Duration::from_secs(2),
        refresh_wait: Duration::from_secs(1),
        outage_grace: Duration::from_millis(500),
        environment_interval: Some(Duration::from_millis(300)),
        silence: Some(Duration::from_secs(1)),
    }
}

fn eid(s: &str) -> EntityId {
    EntityId::new(s).unwrap()
}

fn action(domain: &str, name: &str, target: &[&str], data: Value) -> ActionCall {
    ActionCall {
        domain: domain.into(),
        name: name.into(),
        target: target.iter().map(|t| eid(t)).collect(),
        data,
    }
}

fn spec(serial: &str, credential: &str) -> DeviceSpec {
    DeviceSpec {
        serial: serial.into(),
        credential: credential.into(),
        product_type: "455".into(),
    }
}

fn config_text(office_port: u16, study_port: u16, office_credential: &str) -> String {
    format!(
        "temperature_unit: fahrenheit\ndevices:\n\
         \x20 - name: Office\n    serial: {OFFICE}\n    credential: {office_credential}\n    host: 127.0.0.1\n    port: {office_port}\n\
         \x20 - name: Study\n    serial: {STUDY}\n    credential: {CRED_STUDY}\n    host: 127.0.0.1\n    port: {study_port}\n"
    )
}

fn plugin_config(text: String) -> PluginConfig {
    PluginConfig {
        path: "dyson.yaml".into(),
        text,
        redact: vec![],
    }
}

/// Polls `f` for up to 8 s (the machine may be loaded).
async fn wait_until(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(8) {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

struct Rig {
    /// Office, then Study. `None` while stopped.
    mocks: Vec<Option<MockDyson>>,
    addrs: Vec<SocketAddr>,
    plugin: Arc<Dyson>,
    ctx: Ctx,
    backend: Arc<FakeBackend>,
    cancel: Arc<dyn Fn() + Send + Sync>,
    task: Option<JoinHandle<Result<(), PluginError>>>,
}

impl Rig {
    async fn new() -> Self {
        Self::with_office_credential(CRED_OFFICE).await
    }

    /// `office_credential` is what the plugin's config says; the mock always wants `CRED_OFFICE`.
    async fn with_office_credential(office_credential: &str) -> Self {
        capture_logs();
        let office = mock_dyson::start("127.0.0.1:0".parse().unwrap(), spec(OFFICE, CRED_OFFICE))
            .await
            .unwrap();
        let study = mock_dyson::start("127.0.0.1:0".parse().unwrap(), spec(STUDY, CRED_STUDY))
            .await
            .unwrap();
        let addrs = vec![office.addr, study.addr];
        let (ctx, backend, cancel) = fake_ctx("dyson");
        let mut plugin = Dyson::with_test_timings(timings());
        let text = config_text(addrs[0].port(), addrs[1].port(), office_credential);
        plugin.setup(&ctx, &plugin_config(text)).await.unwrap();
        Rig {
            mocks: vec![Some(office), Some(study)],
            addrs,
            plugin: Arc::new(plugin),
            ctx,
            backend,
            cancel: Arc::new(move || cancel.cancel()),
            task: None,
        }
    }

    fn start(&mut self) {
        let plugin = self.plugin.clone();
        let ctx = self.ctx.clone();
        self.task = Some(tokio::spawn(async move { plugin.run(ctx).await }));
    }

    async fn up() -> Self {
        let mut rig = Self::new().await;
        rig.start();
        rig.wait_ok().await;
        rig
    }

    fn handle(&self, i: usize) -> Handle {
        self.mocks[i].as_ref().unwrap().handle.clone()
    }

    async fn stop_mock(&mut self, i: usize) {
        self.mocks[i].take().unwrap().stop().await;
    }

    async fn restart_mock(&mut self, i: usize) {
        let (serial, cred) = [(OFFICE, CRED_OFFICE), (STUDY, CRED_STUDY)][i];
        // The port was just freed; retry briefly in case the OS is slow to release it.
        let mut tries = 0;
        loop {
            match mock_dyson::start(self.addrs[i], spec(serial, cred)).await {
                Ok(m) => {
                    self.mocks[i] = Some(m);
                    return;
                }
                Err(e) if tries < 50 => {
                    tries += 1;
                    let _ = e;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(e) => panic!("could not restart the mock: {e}"),
            }
        }
    }

    async fn call(&self, c: ActionCall) -> Result<Value, PluginError> {
        self.plugin.call(&self.ctx, c).await
    }

    fn health(&self) -> Option<Health> {
        self.backend.health.lock().unwrap().last().cloned()
    }

    fn saw_health(&self, f: impl Fn(&Health) -> bool) -> bool {
        self.backend.health.lock().unwrap().iter().any(f)
    }

    fn state(&self, id: &str) -> Option<String> {
        let p = self.backend.published.lock().unwrap();
        p.iter()
            .rev()
            .find(|(e, _, _)| e.as_str() == id)
            .map(|(_, s, _)| s.clone())
    }

    fn attrs(&self, id: &str) -> Option<Attributes> {
        let p = self.backend.published.lock().unwrap();
        p.iter()
            .rev()
            .find(|(e, _, _)| e.as_str() == id)
            .map(|(_, _, a)| a.clone())
    }

    fn ever_state(&self, id: &str, want: &str) -> bool {
        let p = self.backend.published.lock().unwrap();
        p.iter().any(|(e, s, _)| e.as_str() == id && s == want)
    }

    async fn wait_state(&self, id: &str, want: &str) {
        wait_until(&format!("{id} to be {want}"), || {
            self.state(id).as_deref() == Some(want)
        })
        .await;
    }

    async fn wait_ok(&self) {
        wait_until("health Ok with both devices up", || {
            self.health() == Some(Health::Ok)
                && self.state("binary_sensor.office_connected").as_deref() == Some("on")
                && self.state("binary_sensor.study_connected").as_deref() == Some("on")
        })
        .await;
    }

    /// Every string the plugin produced: states, attributes, health, and the log.
    fn everything(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .backend
            .published
            .lock()
            .unwrap()
            .iter()
            .map(|(e, s, a)| format!("{e} {s} {a:?}"))
            .collect();
        out.extend(
            self.backend
                .health
                .lock()
                .unwrap()
                .iter()
                .map(|h| format!("{h:?}")),
        );
        out.extend(LINES.lock().unwrap().iter().cloned());
        out
    }

    fn assert_no_secrets(&self, more: &[String]) {
        for line in self.everything().iter().chain(more) {
            for secret in ALL_SECRETS {
                assert!(!line.contains(secret), "a credential leaked in: {line}");
            }
        }
    }

    fn office_commands_with(&self, key: &str, value: &str) -> bool {
        has_command(&self.handle(0), key, value)
    }

    async fn stop(mut self) {
        (self.cancel)();
        if let Some(task) = self.task.take() {
            let start = Instant::now();
            let r = tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .expect("run did not exit after cancellation")
                .unwrap();
            assert!(r.is_ok());
            assert!(
                start.elapsed() < Duration::from_secs(1),
                "run took {:?} to stop",
                start.elapsed()
            );
        }
        for m in self.mocks.drain(..).flatten() {
            m.stop().await;
        }
    }
}

fn has_command(h: &Handle, key: &str, value: &str) -> bool {
    h.commands().iter().any(|c| c["data"][key] == value)
}

#[tokio::test]
async fn setup_declares_entities_and_actions_without_touching_the_network() {
    // A port nothing listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (ctx, backend, _cancel) = fake_ctx("dyson");
    let mut plugin = Dyson::with_test_timings(timings());
    let setup = plugin
        .setup(&ctx, &plugin_config(config_text(port, port, CRED_OFFICE)))
        .await
        .unwrap();
    assert_eq!(setup.entities.len(), 18);
    assert_eq!(setup.actions.len(), 12);
    let names: Vec<String> = setup
        .actions
        .iter()
        .map(|a| format!("{}.{}", a.domain, a.name))
        .collect();
    assert!(names.contains(&"dyson.refresh".to_string()));
    assert!(names.contains(&"climate.set_temperature".to_string()));
    assert!(setup.entities.iter().any(|e| e.id.as_str() == "fan.study"));
    assert!(backend.published.lock().unwrap().is_empty());
}

#[tokio::test]
async fn setup_rejects_a_bad_config() {
    let (ctx, _backend, _cancel) = fake_ctx("dyson");
    let mut plugin = Dyson::default();
    let err = plugin
        .setup(&ctx, &plugin_config("devices: []\n".into()))
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::Config(_)));
    assert!(
        plugin
            .call(&ctx, action("dyson", "refresh", &[], Value::Null))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn both_connect_and_publish_converted_states() {
    let rig = Rig::up().await;
    assert_eq!(rig.state("climate.office").as_deref(), Some("heat"));
    assert_eq!(rig.state("climate.study").as_deref(), Some("heat"));
    // 2930 is 293.0 K, which is 19.85 C and 67.7 F.
    rig.wait_state("sensor.office_temperature", "67.7").await;
    let connected = rig.attrs("binary_sensor.office_connected").unwrap();
    assert_eq!(connected["host"], json!("127.0.0.1"));
    assert_eq!(connected["device_class"], json!("connectivity"));
    assert_eq!(rig.health(), Some(Health::Ok));
    rig.assert_no_secrets(&[]);
    rig.stop().await;
}

#[tokio::test]
async fn hvac_off_reaches_both_devices() {
    let rig = Rig::up().await;
    rig.call(action(
        "climate",
        "set_hvac_mode",
        &["climate.office", "climate.study"],
        json!({"hvac_mode": "off"}),
    ))
    .await
    .unwrap();
    assert!(has_command(&rig.handle(0), "fmod", "OFF"));
    assert!(has_command(&rig.handle(1), "fmod", "OFF"));
    rig.wait_state("climate.office", "off").await;
    rig.wait_state("climate.study", "off").await;
    rig.stop().await;
}

#[tokio::test]
async fn one_failing_target_does_not_stop_the_other() {
    let mut rig = Rig::up().await;
    rig.stop_mock(1).await;
    rig.wait_state("binary_sensor.study_connected", "off").await;
    let err = rig
        .call(action(
            "climate",
            "set_hvac_mode",
            &["climate.office", "climate.study"],
            json!({"hvac_mode": "off"}),
        ))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("climate.study: not connected"), "{err}");
    assert!(!err.contains("climate.office"), "{err}");
    assert!(rig.office_commands_with("fmod", "OFF"));
    rig.assert_no_secrets(&[err]);
    rig.stop().await;
}

#[tokio::test]
async fn bad_data_is_rejected_before_anything_is_sent() {
    let rig = Rig::up().await;
    let err = rig
        .call(action(
            "fan",
            "set_percentage",
            &["fan.office"],
            json!({"percentage": 400}),
        ))
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::BadData(m) if m.starts_with("fan.office: ")));
    let err = rig
        .call(action(
            "switch",
            "turn_on",
            &["binary_sensor.office_tilt"],
            Value::Null,
        ))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, PluginError::BadData(m) if m.starts_with("binary_sensor.office_tilt: tilt sensor does not support")),
        "{err}"
    );
    let err = rig
        .call(action("fan", "turn_on", &["fan.nope"], Value::Null))
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::BadData(_)));
    let err = rig
        .call(action("light", "turn_on", &["fan.office"], Value::Null))
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::UnknownAction(_)));
    assert!(
        rig.handle(0)
            .commands()
            .iter()
            .all(|c| c["msg"] != "STATE-SET")
    );
    rig.stop().await;
}

#[tokio::test]
async fn an_action_connects_on_demand() {
    let mut rig = Rig::up().await;
    rig.stop_mock(0).await;
    rig.wait_state("binary_sensor.office_connected", "off")
        .await;
    rig.restart_mock(0).await;
    rig.call(action(
        "climate",
        "turn_off",
        &["climate.office"],
        Value::Null,
    ))
    .await
    .unwrap();
    assert!(rig.office_commands_with("fmod", "OFF"));
    rig.stop().await;
}

#[tokio::test]
async fn dropped_clients_reconnect_through_degraded_health() {
    let rig = Rig::up().await;
    rig.handle(0).drop_clients();
    wait_until("a Degraded health", || {
        rig.saw_health(|h| matches!(h, Health::Degraded(r) if r == "reconnecting to Office"))
    })
    .await;
    wait_until("climate.office to go unavailable", || {
        rig.ever_state("climate.office", "unavailable")
    })
    .await;
    rig.wait_ok().await;
    assert_eq!(rig.state("climate.office").as_deref(), Some("heat"));
    assert!(!rig.saw_health(|h| matches!(h, Health::Down(_))));
    rig.stop().await;
}

#[tokio::test]
async fn silence_trips_the_watchdog() {
    let rig = Rig::up().await;
    rig.handle(0).go_silent(true);
    wait_until("the watchdog to drop Office", || {
        rig.state("binary_sensor.office_connected").as_deref() == Some("off")
    })
    .await;
    let seen = rig
        .backend
        .published
        .lock()
        .unwrap()
        .iter()
        .any(|(_, _, a)| {
            a.get("last_error")
                .and_then(Value::as_str)
                .is_some_and(|e| e.contains("no messages from Office for 1s"))
        });
    assert!(seen, "the watchdog's reason was not reported");
    rig.handle(0).go_silent(false);
    rig.wait_ok().await;
    rig.stop().await;
}

#[tokio::test]
async fn a_long_outage_is_down_and_recovery_is_ok() {
    let mut rig = Rig::up().await;
    rig.stop_mock(0).await;
    wait_until(
        "health Down",
        || matches!(rig.health(), Some(Health::Down(r)) if r.contains("Office")),
    )
    .await;
    assert!(rig.saw_health(|h| matches!(h, Health::Degraded(_))));
    if let Some(Health::Down(r)) = rig.health() {
        assert!(!r.contains("Study"), "{r}");
    }
    rig.restart_mock(0).await;
    rig.wait_ok().await;
    rig.stop().await;
}

#[tokio::test]
async fn a_wrong_credential_is_reported_and_never_leaked() {
    let mut rig = Rig::with_office_credential(CRED_WRONG).await;
    rig.start();
    wait_until("the refusal", || {
        rig.attrs("binary_sensor.office_connected")
            .and_then(|a| a.get("last_error").cloned())
            == Some(json!("the credential was refused"))
    })
    .await;
    wait_until("health Down", || {
        matches!(rig.health(), Some(Health::Down(r)) if r.contains("Office: the credential was refused"))
    })
    .await;
    // The other device is unaffected.
    rig.wait_state("binary_sensor.study_connected", "on").await;
    let config: DysonConfig = serde_json::from_value(json!({"devices": [{
        "name": "Office", "serial": OFFICE, "credential": CRED_WRONG, "host": "h"
    }]}))
    .unwrap();
    rig.assert_no_secrets(&[format!("{config:?}")]);
    rig.stop().await;
}

#[tokio::test]
async fn environment_changes_arrive_within_two_intervals() {
    let rig = Rig::up().await;
    rig.handle(0).set_env("tact", "2980");
    // 298.0 K is 24.85 C, 76.7 F. Two intervals are 600 ms; the wait is generous.
    rig.wait_state("sensor.office_temperature", "76.7").await;
    rig.stop().await;
}

#[tokio::test]
async fn refresh_asks_every_device() {
    let rig = Rig::up().await;
    let out = rig
        .call(action("dyson", "refresh", &[], Value::Null))
        .await
        .unwrap();
    assert_eq!(out, json!({"devices": 2}));

    rig.handle(1).go_silent(true);
    let err = rig
        .call(action("dyson", "refresh", &[], Value::Null))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("Study"), "{err}");
    assert!(!err.contains("Office"), "{err}");
    rig.stop().await;
}

#[tokio::test]
async fn run_before_setup_is_an_error_and_cancel_is_prompt() {
    let (ctx, _backend, _cancel) = fake_ctx("dyson");
    assert!(Dyson::default().run(ctx).await.is_err());

    // A device that never answers: cancellation must still be quick.
    let mut rig = Rig::new().await;
    rig.handle(0).go_silent(true);
    rig.start();
    tokio::time::sleep(Duration::from_millis(200)).await;
    rig.stop().await;
}

/// Records every tracing event as one line of text.
struct Capture;

/// Every event any test in this binary logged. A global subscriber, because tracing caches each
/// callsite's interest from the first subscriber it sees, which breaks per-test subscribers.
static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn capture_logs() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // Err would mean another subscriber is installed; nothing else does that in this binary.
        let _ = tracing::subscriber::set_global_default(Capture);
    });
}

struct Fields(String);

impl Visit for Fields {
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        let _ = write!(self.0, "{}={v:?} ", f.name());
    }
}

impl tracing::Subscriber for Capture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, e: &tracing::Event<'_>) {
        let mut f = Fields(String::new());
        e.record(&mut f);
        LINES.lock().unwrap().push(f.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn no_credential_appears_in_logs_errors_or_debug_output() {
    let mut rig = Rig::up().await;
    // Provoke warnings and error paths: a drop, a failed action, a refresh.
    rig.handle(0).drop_clients();
    rig.stop_mock(1).await;
    wait_until("Study to go down", || {
        rig.state("binary_sensor.study_connected").as_deref() == Some("off")
    })
    .await;
    let mut errors = Vec::new();
    errors.push(
        rig.call(action(
            "climate",
            "turn_off",
            &["climate.study"],
            Value::Null,
        ))
        .await
        .unwrap_err()
        .to_string(),
    );
    errors.push(
        rig.call(action("dyson", "refresh", &[], Value::Null))
            .await
            .unwrap_err()
            .to_string(),
    );
    assert!(
        LINES
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("reconnecting"))
    );
    rig.assert_no_secrets(&errors);
    rig.stop().await;
}

/// Read-only check against Jim's real Dysons. `LAR_DYSON_LIVE_CONFIG` is a Lar config directory;
/// `plugins/dyson.yaml` is loaded from it with `secrets.yaml` applied. It sends only state
/// requests, never a STATE-SET.
#[tokio::test]
#[ignore = "talks to the real Dysons"]
async fn dyson_live() {
    let dir = std::env::var("LAR_DYSON_LIVE_CONFIG").unwrap();
    let config = lar_config::load_plugin(std::path::Path::new(&dir), "dyson")
        .unwrap_or_else(|e| panic!("loading plugins/dyson.yaml: {e}"));
    let (ctx, backend, cancel) = fake_ctx("dyson");
    let mut plugin = Dyson::default();
    plugin.setup(&ctx, &config).await.unwrap();
    let plugin = Arc::new(plugin);
    let run = {
        let (plugin, ctx) = (plugin.clone(), ctx.clone());
        tokio::spawn(async move { plugin.run(ctx).await })
    };
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30)
        && backend.health.lock().unwrap().last() != Some(&Health::Ok)
    {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    println!("health: {:?}", backend.health.lock().unwrap().last());
    let mut latest = std::collections::BTreeMap::new();
    for (e, s, _) in backend.published.lock().unwrap().iter() {
        latest.insert(e.to_string(), s.clone());
    }
    for (e, s) in latest {
        println!("{e} = {s}");
    }
    cancel.cancel();
    let _ = run.await;
}

/// A restart must not leave a gap: nothing is published before the first connection, and nothing
/// on cancellation, so the states restored from `lar.db` carry over (only a failed connection
/// publishes `unavailable`).
#[tokio::test]
async fn start_and_stop_publish_no_unavailable() {
    let rig = Rig::up().await;
    for id in ["climate.office", "fan.study", "sensor.office_temperature"] {
        assert!(
            !rig.ever_state(id, "unavailable"),
            "{id} went unavailable at start"
        );
    }
    assert!(!rig.ever_state("binary_sensor.office_connected", "off"));
    // The first publish waits for the environment data too, so no sensor flashes `unknown`.
    for id in ["sensor.office_temperature", "sensor.study_humidity"] {
        assert!(
            !rig.ever_state(id, "unknown"),
            "{id} was unknown after connecting"
        );
    }
    let backend = rig.backend.clone();
    let before = backend.published.lock().unwrap().len();
    rig.stop().await;
    let after = backend.published.lock().unwrap().len();
    assert_eq!(before, after, "something was published on cancellation");
}
