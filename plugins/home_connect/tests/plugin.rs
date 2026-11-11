//! The Home Connect plugin against the mock cloud (card HB). Real time, short timeouts.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lar_plugin_api::testing::{FakeBackend, fake_ctx};
use lar_plugin_api::{ActionCall, Ctx, EntityId, Health, Integration, PluginConfig, PluginError};
use lar_plugin_home_connect::{HomeConnect, HomeConnectConfig};
use mock_cloud::MockCloud;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tracing::field::{Field, Visit};

const CLIENT_SECRET: &str = "very-secret-client-value";

fn cfg(base: &str, extra: &str) -> PluginConfig {
    PluginConfig {
        path: "home_connect.yaml".into(),
        text: format!(
            "client_id: test-client\nclient_secret: {CLIENT_SECRET}\napi_base: {base}\nstream_timeout_secs: 1\n{extra}"
        ),
        redact: vec![],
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

async fn wait_until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..300 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

struct Rig {
    cloud: MockCloud,
    plugin: Arc<HomeConnect>,
    ctx: Ctx,
    backend: Arc<FakeBackend>,
    cancel: Arc<dyn Fn() + Send + Sync>,
    task: Option<JoinHandle<Result<(), PluginError>>>,
}

impl Rig {
    /// A plugin set up against a fresh mock; `run` is not started yet.
    async fn new() -> Self {
        capture_logs();
        let cloud = mock_cloud::start("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        cloud.home_connect.set_keepalive(Duration::from_millis(100));
        cloud
            .home_connect
            .set_delays(Duration::from_millis(30), Duration::from_millis(30));
        let (ctx, backend, cancel) = fake_ctx("home_connect");
        Self::build(cloud, ctx, backend, Arc::new(move || cancel.cancel())).await
    }

    async fn build(
        cloud: MockCloud,
        ctx: Ctx,
        backend: Arc<FakeBackend>,
        cancel: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let mut plugin =
            HomeConnect::with_test_timings(Duration::from_millis(50), Duration::from_millis(20));
        let base = cloud.base("home_connect");
        plugin.setup(&ctx, &cfg(&base, "")).await.unwrap();
        Rig {
            cloud,
            plugin: Arc::new(plugin),
            ctx,
            backend,
            cancel,
            task: None,
        }
    }

    fn start(&mut self) {
        let plugin = self.plugin.clone();
        let ctx = self.ctx.clone();
        self.task = Some(tokio::spawn(async move { plugin.run(ctx).await }));
    }

    async fn call(&self, c: ActionCall) -> Result<Value, PluginError> {
        self.plugin.call(&self.ctx, c).await
    }

    fn health(&self) -> Option<Health> {
        self.backend.health.lock().unwrap().last().cloned()
    }

    fn state(&self, id: &str) -> Option<String> {
        let p = self.backend.published.lock().unwrap();
        p.iter()
            .rev()
            .find(|(e, _, _)| e.as_str() == id)
            .map(|(_, s, _)| s.clone())
    }

    fn requests_to(&self, method: &str, path_end: &str) -> usize {
        self.cloud
            .home_connect
            .requests()
            .iter()
            .filter(|r| r.method == method && r.path.ends_with(path_end))
            .count()
    }

    async fn wait_state(&self, id: &str, want: &str) {
        let got = || self.state(id).as_deref() == Some(want);
        for _ in 0..300 {
            if got() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{id}: wanted {want:?}, have {:?}", self.state(id));
    }

    async fn wait_ok(&self) {
        wait_until("health Ok", || self.health() == Some(Health::Ok)).await;
    }

    /// Signs in through the login action and waits until the plugin is up.
    async fn sign_in(&self) -> Value {
        wait_until("Down health", || {
            matches!(self.health(), Some(Health::Down(_)))
        })
        .await;
        let reply = self
            .call(action("home_connect", "login", &[], Value::Null))
            .await
            .unwrap();
        self.wait_ok().await;
        reply
    }

    async fn stop(mut self) {
        (self.cancel)();
        if let Some(t) = self.task.take() {
            tokio::time::timeout(Duration::from_secs(1), t)
                .await
                .expect("run exits within 1 s of cancellation")
                .unwrap()
                .unwrap();
        }
        self.cloud.stop().await;
    }
}

async fn signed_in_rig() -> Rig {
    let mut rig = Rig::new().await;
    rig.start();
    rig.sign_in().await;
    rig.wait_state("sensor.dishwasher_operation_state", "ready")
        .await;
    rig
}

#[tokio::test]
async fn setup_declares_actions_and_no_entities() {
    let cloud = mock_cloud::start("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let (ctx, _b, _c) = fake_ctx("home_connect");
    let mut plugin = HomeConnect::default();
    let setup = plugin
        .setup(&ctx, &cfg(&cloud.base("home_connect"), ""))
        .await
        .unwrap();
    assert!(setup.entities.is_empty());
    let names: Vec<String> = setup
        .actions
        .iter()
        .map(|a| format!("{}.{}", a.domain, a.name))
        .collect();
    for want in [
        "home_connect.refresh",
        "home_connect.login",
        "switch.turn_on",
        "switch.turn_off",
        "select.select_option",
        "button.press",
    ] {
        assert!(names.iter().any(|n| n == want), "missing {want}");
    }
    assert!(cloud.home_connect.requests().is_empty(), "setup is offline");
    cloud.stop().await;
}

#[tokio::test]
async fn setup_rejects_bad_config() {
    let (ctx, _b, _c) = fake_ctx("home_connect");
    let mut plugin = HomeConnect::default();
    let bad = PluginConfig {
        path: "home_connect.yaml".into(),
        text: "client_id: x\nclient_secret: y\napi_base: ftp://nope\n".into(),
        redact: vec![],
    };
    assert!(plugin.setup(&ctx, &bad).await.is_err());
}

#[tokio::test]
async fn not_signed_in_then_login_brings_entities_up() {
    let mut rig = Rig::new().await;
    rig.start();
    wait_until(
        "Down health",
        || matches!(rig.health(), Some(Health::Down(ref m)) if m.starts_with("not signed in")),
    )
    .await;
    assert!(rig.backend.added.lock().unwrap().is_empty());

    let reply = rig
        .call(action("home_connect", "login", &[], Value::Null))
        .await
        .unwrap();
    assert_eq!(reply["code"], "MOCK-1234");
    assert!(
        reply["url"]
            .as_str()
            .unwrap()
            .starts_with("https://verify.home-connect.com")
    );
    assert_eq!(reply["expires_in"], 300);
    assert!(matches!(rig.health(), Some(Health::Degraded(m)) if m.contains("waiting for sign-in")));

    rig.wait_ok().await;
    assert_eq!(rig.backend.added.lock().unwrap().len(), 8);
    rig.wait_state("sensor.dishwasher_operation_state", "ready")
        .await;
    assert_eq!(rig.state("switch.dishwasher_power").as_deref(), Some("off"));
    assert_eq!(
        rig.state("binary_sensor.dishwasher_door").as_deref(),
        Some("off")
    );
    assert_eq!(
        rig.state("binary_sensor.dishwasher_remote_start")
            .as_deref(),
        Some("on")
    );
    assert_eq!(
        rig.state("binary_sensor.dishwasher_connected").as_deref(),
        Some("on")
    );
    assert_eq!(
        rig.state("select.dishwasher_active_program").as_deref(),
        Some("unknown")
    );
    rig.stop().await;
}

#[tokio::test]
async fn denied_sign_in_goes_down() {
    let mut rig = Rig::new().await;
    rig.cloud.home_connect.deny_device_flow();
    rig.start();
    wait_until("Down health", || {
        matches!(rig.health(), Some(Health::Down(_)))
    })
    .await;
    rig.call(action("home_connect", "login", &[], Value::Null))
        .await
        .unwrap();
    wait_until(
        "denied",
        || matches!(rig.health(), Some(Health::Down(m)) if m.contains("denied")),
    )
    .await;
    rig.stop().await;
}

#[tokio::test]
async fn tokens_survive_a_restart() {
    let rig = signed_in_rig().await;
    let saved = rig.backend.kv.lock().unwrap().clone();
    assert!(saved.contains_key("tokens"));
    let Rig {
        cloud,
        cancel,
        task,
        ..
    } = rig;
    cancel();
    drop(task);

    let (ctx, backend, cancel) = fake_ctx("home_connect");
    *backend.kv.lock().unwrap() = saved;
    let mut second = Rig::build(cloud, ctx, backend, Arc::new(move || cancel.cancel())).await;
    let logins_before = second.requests_to("POST", "device_authorization");
    second.start();
    second.wait_ok().await;
    second
        .wait_state("sensor.dishwasher_operation_state", "ready")
        .await;
    assert_eq!(
        second.requests_to("POST", "device_authorization"),
        logins_before,
        "no new sign-in"
    );
    second.stop().await;
}

#[tokio::test]
async fn a_401_refreshes_once_and_retries() {
    let rig = signed_in_rig().await;
    let refreshes = || {
        rig.cloud
            .home_connect
            .requests()
            .iter()
            .filter(|r| r.path.ends_with("/token") && r.body["grant_type"] == "refresh_token")
            .count()
    };
    assert_eq!(refreshes(), 0);
    rig.cloud.home_connect.expire_tokens();
    rig.call(action("home_connect", "refresh", &[], Value::Null))
        .await
        .unwrap();
    assert_eq!(refreshes(), 1);
    // The new token is kept: another call needs no refresh.
    rig.call(action("home_connect", "refresh", &[], Value::Null))
        .await
        .unwrap();
    assert_eq!(refreshes(), 1);
    rig.stop().await;
}

#[tokio::test]
async fn power_on_then_program_start_reaches_run() {
    let rig = signed_in_rig().await;
    rig.call(action(
        "switch",
        "turn_on",
        &["switch.dishwasher_power"],
        Value::Null,
    ))
    .await
    .unwrap();
    rig.wait_state("switch.dishwasher_power", "on").await;

    rig.call(action(
        "select",
        "select_option",
        &["select.dishwasher_active_program"],
        json!({"option": "dishcare_dishwasher_program_auto_2"}),
    ))
    .await
    .unwrap();
    rig.wait_state("sensor.dishwasher_operation_state", "run")
        .await;
    rig.wait_state(
        "select.dishwasher_active_program",
        "dishcare_dishwasher_program_auto_2",
    )
    .await;
    let put = rig
        .cloud
        .home_connect
        .requests()
        .into_iter()
        .find(|r| r.method == "PUT" && r.path.ends_with("/programs/active"))
        .unwrap();
    assert_eq!(put.body["data"]["key"], "Dishcare.Dishwasher.Program.Auto2");

    rig.call(action(
        "switch",
        "turn_off",
        &["switch.dishwasher_power"],
        Value::Null,
    ))
    .await
    .unwrap();
    rig.wait_state("switch.dishwasher_power", "off").await;
    rig.stop().await;
}

#[tokio::test]
async fn select_option_accepts_raw_keys_and_lists_options_on_error() {
    let rig = signed_in_rig().await;
    rig.cloud.home_connect.set_power(true);
    rig.wait_state("switch.dishwasher_power", "on").await;
    let err = rig
        .call(action(
            "select",
            "select_option",
            &["select.dishwasher_active_program"],
            json!({"option": "bogus"}),
        ))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("dishcare_dishwasher_program_eco_50"), "{err}");

    rig.call(action(
        "select",
        "select_option",
        &["select.dishwasher_active_program"],
        json!({"option": "Dishcare.Dishwasher.Program.Eco50"}),
    ))
    .await
    .unwrap();
    rig.wait_state("sensor.dishwasher_operation_state", "run")
        .await;
    rig.stop().await;
}

#[tokio::test]
async fn open_door_error_carries_the_key() {
    let rig = signed_in_rig().await;
    rig.cloud.home_connect.set_power(true);
    rig.cloud.home_connect.set_door("Open");
    rig.wait_state("binary_sensor.dishwasher_door", "on").await;
    let err = rig
        .call(action(
            "select",
            "select_option",
            &["select.dishwasher_active_program"],
            json!({"option": "dishcare_dishwasher_program_auto_2"}),
        ))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("SDK.Error.WrongDoorState"), "{err}");
    rig.stop().await;
}

#[tokio::test]
async fn power_on_timeout_errors_yet_the_event_turns_the_switch_on() {
    let rig = signed_in_rig().await;
    rig.cloud.home_connect.power_on_times_out(true);
    let err = rig
        .call(action(
            "switch",
            "turn_on",
            &["switch.dishwasher_power"],
            Value::Null,
        ))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("SDK.Error.GatewayTimeout"), "{err}");
    rig.wait_state("switch.dishwasher_power", "on").await;
    rig.stop().await;
}

#[tokio::test]
async fn silent_stream_reconnects_after_the_watchdog_and_refreshes() {
    let rig = signed_in_rig().await;
    let streams = || rig.requests_to("GET", "/events");
    let statuses = || rig.requests_to("GET", "/status");
    assert_eq!(streams(), 1);
    let statuses_before = statuses();
    rig.cloud.home_connect.go_silent();
    wait_until("a second stream", || streams() >= 2).await;
    wait_until("a refresh after reconnecting", || {
        statuses() > statuses_before
    })
    .await;
    rig.cloud.home_connect.set_silent(false);
    rig.wait_ok().await;
    rig.stop().await;
}

#[tokio::test]
async fn dropped_stream_reconnects() {
    let rig = signed_in_rig().await;
    assert_eq!(rig.cloud.home_connect.open_streams(), 1);
    rig.cloud.home_connect.drop_streams();
    wait_until("a second stream", || {
        rig.requests_to("GET", "/events") >= 2 && rig.cloud.home_connect.open_streams() == 1
    })
    .await;
    rig.wait_ok().await;
    // An event after the reconnect still arrives.
    rig.cloud.home_connect.set_door("Open");
    rig.wait_state("binary_sensor.dishwasher_door", "on").await;
    rig.stop().await;
}

#[tokio::test]
async fn disconnect_makes_entities_unavailable_and_connect_restores_them() {
    let rig = signed_in_rig().await;
    rig.cloud.home_connect.disconnect();
    rig.wait_state("binary_sensor.dishwasher_connected", "off")
        .await;
    for id in [
        "sensor.dishwasher_operation_state",
        "switch.dishwasher_power",
        "binary_sensor.dishwasher_door",
        "select.dishwasher_active_program",
    ] {
        rig.wait_state(id, "unavailable").await;
    }
    rig.cloud.home_connect.connect();
    rig.wait_state("binary_sensor.dishwasher_connected", "on")
        .await;
    rig.wait_state("sensor.dishwasher_operation_state", "ready")
        .await;
    rig.stop().await;
}

#[tokio::test]
async fn failed_refresh_makes_entities_unavailable_and_errors() {
    let rig = signed_in_rig().await;
    rig.cloud.home_connect.fail_next(1, 500);
    let err = rig
        .call(action("home_connect", "refresh", &[], Value::Null))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("mock.InjectedFailure"), "{err}");
    assert_eq!(
        rig.state("sensor.dishwasher_operation_state").as_deref(),
        Some("unavailable")
    );
    rig.call(action("home_connect", "refresh", &[], Value::Null))
        .await
        .unwrap();
    assert_eq!(
        rig.state("sensor.dishwasher_operation_state").as_deref(),
        Some("ready")
    );
    rig.stop().await;
}

#[tokio::test]
async fn resume_from_pause() {
    let rig = signed_in_rig().await;
    rig.cloud.home_connect.set_operation_state("Pause");
    rig.wait_state("sensor.dishwasher_operation_state", "pause")
        .await;
    assert_eq!(
        rig.state("button.dishwasher_resume_program").as_deref(),
        Some("unknown")
    );
    rig.call(action(
        "button",
        "press",
        &["button.dishwasher_resume_program"],
        Value::Null,
    ))
    .await
    .unwrap();
    rig.wait_state("sensor.dishwasher_operation_state", "run")
        .await;
    let pressed = rig.state("button.dishwasher_resume_program").unwrap();
    assert!(pressed.parse::<jiff::Timestamp>().is_ok(), "{pressed}");
    rig.stop().await;
}

#[tokio::test]
async fn entity_actions_need_a_target_that_belongs_to_the_right_role() {
    let rig = signed_in_rig().await;
    let none = rig
        .call(action("switch", "turn_on", &[], Value::Null))
        .await;
    assert!(matches!(none, Err(PluginError::BadData(_))));
    let wrong = rig
        .call(action(
            "switch",
            "turn_on",
            &["sensor.dishwasher_operation_state"],
            Value::Null,
        ))
        .await;
    assert!(matches!(wrong, Err(PluginError::BadData(_))));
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
async fn no_secret_appears_in_errors_logs_or_debug_output() {
    let rig = signed_in_rig().await;
    let stored = String::from_utf8(rig.backend.kv.lock().unwrap()["tokens"].clone()).unwrap();
    let tokens: Value = serde_json::from_str(&stored).unwrap();
    let access = tokens["access_token"].as_str().unwrap().to_string();
    let refresh = tokens["refresh_token"].as_str().unwrap().to_string();

    // Provoke the error paths: a refresh, a 401, a failure and a rejected action.
    let mut errors = Vec::new();
    rig.cloud.home_connect.expire_tokens();
    rig.call(action("home_connect", "refresh", &[], Value::Null))
        .await
        .unwrap();
    rig.cloud.home_connect.fail_next(1, 500);
    errors.push(
        rig.call(action("home_connect", "refresh", &[], Value::Null))
            .await
            .unwrap_err()
            .to_string(),
    );
    // Entities stay unavailable until a refresh succeeds.
    rig.call(action("home_connect", "refresh", &[], Value::Null))
        .await
        .unwrap();
    rig.cloud.home_connect.set_door("Open");
    rig.cloud.home_connect.set_power(true);
    rig.wait_state("binary_sensor.dishwasher_door", "on").await;
    errors.push(
        rig.call(action(
            "select",
            "select_option",
            &["select.dishwasher_active_program"],
            json!({"option": "dishcare_dishwasher_program_auto_2"}),
        ))
        .await
        .unwrap_err()
        .to_string(),
    );
    rig.cloud.home_connect.drop_streams();
    wait_until("reconnect", || rig.requests_to("GET", "/events") >= 2).await;

    let config: HomeConnectConfig =
        serde_json::from_value(json!({"client_id": "id", "client_secret": CLIENT_SECRET})).unwrap();
    let mut everything = errors;
    everything.push(format!("{config:?}"));
    everything.push(format!("{:?}", rig.health()));
    everything.extend(LINES.lock().unwrap().iter().cloned());
    assert!(everything.iter().any(|l| l.contains("reconnecting")));
    for line in &everything {
        for secret in [CLIENT_SECRET, access.as_str(), refresh.as_str()] {
            assert!(!line.contains(secret), "secret leaked in: {line}");
        }
    }
    rig.stop().await;
}

/// Read-only check against Jim's real dishwasher. Needs `HOME_CONNECT_CLIENT_ID`,
/// `HOME_CONNECT_CLIENT_SECRET` and `HOME_CONNECT_TOKENS` (the JSON Lar stores under `tokens`).
#[tokio::test]
#[ignore = "talks to the real Home Connect cloud"]
async fn home_connect_live() {
    let var = |k: &str| std::env::var(k).unwrap();
    let (ctx, backend, cancel) = fake_ctx("home_connect");
    backend
        .kv
        .lock()
        .unwrap()
        .insert("tokens".into(), var("HOME_CONNECT_TOKENS").into_bytes());
    let mut plugin = HomeConnect::default();
    let config = PluginConfig {
        path: "home_connect.yaml".into(),
        text: format!(
            "client_id: {}\nclient_secret: {}\n",
            var("HOME_CONNECT_CLIENT_ID"),
            var("HOME_CONNECT_CLIENT_SECRET")
        ),
        redact: vec![],
    };
    plugin.setup(&ctx, &config).await.unwrap();
    plugin
        .call(&ctx, action("home_connect", "refresh", &[], Value::Null))
        .await
        .unwrap();
    for (e, s, _) in backend.published.lock().unwrap().iter() {
        println!("{e} = {s}");
    }
    cancel.cancel();
}

/// A newly found dishwasher is first published with its real status, not as `unknown` while the
/// status is still being read: otherwise every restart leaves a gap in its history.
#[tokio::test]
async fn first_publish_carries_the_real_status() {
    let rig = signed_in_rig().await;
    {
        let p = rig.backend.published.lock().unwrap();
        for id in [
            "sensor.dishwasher_operation_state",
            "binary_sensor.dishwasher_door",
            "switch.dishwasher_power",
        ] {
            let first = p
                .iter()
                .find(|(e, _, _)| e.as_str() == id)
                .map(|(_, s, _)| s.clone());
            assert!(
                first
                    .as_deref()
                    .is_some_and(|s| s != "unknown" && s != "unavailable"),
                "{id} was first published as {first:?}"
            );
        }
    }
    rig.stop().await;
}
