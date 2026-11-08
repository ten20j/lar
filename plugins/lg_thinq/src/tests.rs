//! Tests run against the ThinQ mock in `mock-cloud`, with real sockets and short delays.

use std::sync::Arc;
use std::time::Duration;

use lar_plugin_api::testing::{FakeBackend, fake_ctx};
use lar_plugin_api::{ActionCall, Ctx, EntityId, Health, Integration, PluginConfig, PluginError};
use mock_cloud::MockCloud;
use serde_json::{Value, json};

use super::*;

const TOKEN: &str = "pat-SECRET-123";

fn cfg(base: &str, extra: &str) -> PluginConfig {
    PluginConfig {
        path: "lg_thinq.yaml".into(),
        text: format!("access_token: {TOKEN}\napi_base: {base}\n{extra}"),
        redact: vec![TOKEN.into()],
    }
}

fn plugin() -> LgThinq {
    LgThinq {
        request_timeout: Duration::from_secs(2),
        action_poll_every: Duration::from_millis(30),
        action_poll_for: Duration::from_secs(3),
        ..LgThinq::default()
    }
}

fn select_call(entity: &str, option: &str) -> ActionCall {
    ActionCall {
        domain: "select".into(),
        name: "select_option".into(),
        target: vec![EntityId::new(entity).unwrap()],
        data: json!({"option": option}),
    }
}

fn refresh_call() -> ActionCall {
    ActionCall {
        domain: "lg_thinq".into(),
        name: "refresh".into(),
        target: vec![],
        data: Value::Null,
    }
}

struct Rig {
    mock: MockCloud,
    plugin: Arc<LgThinq>,
    ctx: Ctx,
    backend: Arc<FakeBackend>,
}

impl Rig {
    /// Starts the mock, sets the plugin up and runs it until its entities are declared.
    async fn new(extra: &str) -> Self {
        Self::with(|_| {}, extra).await
    }

    async fn with(prepare: impl FnOnce(&MockCloud), extra: &str) -> Self {
        let mock = mock_cloud::start("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        prepare(&mock);
        let (ctx, backend, _cancel) = fake_ctx("lg_thinq");
        let mut plugin = plugin();
        plugin
            .setup(&ctx, &cfg(&mock.base("thinq"), extra))
            .await
            .unwrap();
        let plugin = Arc::new(plugin);
        let (p, c) = (plugin.clone(), ctx.clone());
        tokio::spawn(async move { p.run(c).await });
        let rig = Rig {
            mock,
            plugin,
            ctx,
            backend,
        };
        rig.wait("devices to be read", || {
            rig.state("sensor.dryer_current_status").is_some()
        })
        .await;
        rig
    }

    /// The last state published for `entity`.
    fn state(&self, entity: &str) -> Option<String> {
        self.backend
            .published
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(id, _, _)| id.as_str() == entity)
            .map(|(_, s, _)| s.clone())
    }

    fn attributes(&self, entity: &str) -> Attributes {
        self.backend
            .published
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(id, _, _)| id.as_str() == entity)
            .map(|(_, _, a)| a.clone())
            .unwrap()
    }

    fn added(&self) -> Vec<String> {
        self.backend
            .added
            .lock()
            .unwrap()
            .iter()
            .map(|d| d.id.as_str().to_string())
            .collect()
    }

    fn health(&self) -> Option<Health> {
        self.backend.health.lock().unwrap().last().cloned()
    }

    async fn call(&self, call: ActionCall) -> Result<Value, PluginError> {
        self.plugin.call(&self.ctx, call).await
    }

    async fn wait(&self, what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..300 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}");
    }

    async fn wait_state(&self, entity: &str, want: &str) {
        self.wait(&format!("{entity} = {want}"), || {
            self.state(entity).as_deref() == Some(want)
        })
        .await;
    }
}

#[test]
fn message_ids_are_22_url_safe_characters_and_differ() {
    let a = message_id().unwrap();
    let b = message_id().unwrap();
    assert_eq!(a.len(), 22);
    assert!(
        a.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    );
    assert_ne!(a, b);
}

#[test]
fn base64url_matches_rfc_4648_vectors() {
    // RFC 4648 section 10 vectors, without padding; the last two use the URL-safe alphabet.
    assert_eq!(base64url(b""), "");
    assert_eq!(base64url(b"f"), "Zg");
    assert_eq!(base64url(b"fo"), "Zm8");
    assert_eq!(base64url(b"foo"), "Zm9v");
    assert_eq!(base64url(b"foob"), "Zm9vYg");
    assert_eq!(base64url(&[0xfb, 0xff, 0xbf]), "-_-_");
    assert_eq!(base64url(&[0xfb]), "-w");
}

#[test]
fn client_ids_are_version_4_uuids() {
    let id = uuid_v4().unwrap();
    let parts: Vec<&str> = id.split('-').collect();
    assert_eq!(
        parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
        [8, 4, 4, 4, 12]
    );
    assert!(parts[2].starts_with('4'));
    assert!(matches!(parts[3].as_bytes()[0], b'8' | b'9' | b'a' | b'b'));
}

#[tokio::test]
async fn requests_carry_the_required_headers() {
    let rig = Rig::new("country: us\n").await;
    rig.call(select_call("select.dryer_operation", "start"))
        .await
        .unwrap();
    // The mock answers 400 for a missing or malformed header, so reaching here already proves
    // the shapes; this checks the values and that only control requests are conditional.
    let log = rig.mock.thinq.requests();
    let get = log.iter().find(|r| r.path == "/devices").unwrap();
    assert_eq!(get.headers["authorization"], format!("Bearer {TOKEN}"));
    assert_eq!(get.headers["x-country"], "US");
    assert_eq!(get.headers["x-service-phase"], "OP");
    assert_eq!(get.headers["x-api-key"], mock_cloud::thinq::API_KEY);
    assert!(!get.headers.contains_key("x-conditional-control"));
    let post = log.iter().find(|r| r.method == "POST").unwrap();
    assert_eq!(post.path, "/devices/dryer-1/control");
    assert_eq!(post.headers["x-conditional-control"], "true");
    let ids: HashSet<_> = log
        .iter()
        .map(|r| r.headers["x-message-id"].clone())
        .collect();
    assert_eq!(
        ids.len(),
        log.len(),
        "every request gets a fresh message id"
    );
}

#[tokio::test]
async fn client_id_survives_a_restart() {
    let rig = Rig::new("").await;
    let first = rig.mock.thinq.requests()[0].headers["x-client-id"].clone();
    assert_eq!(
        rig.backend.kv.lock().unwrap().get("client_id").cloned(),
        Some(serde_json::to_vec(&first).unwrap())
    );

    // A new plugin instance on the same kv, as after a restart of Lar.
    let mut again = plugin();
    again
        .setup(&rig.ctx, &cfg(&rig.mock.base("thinq"), ""))
        .await
        .unwrap();
    let marker = rig.mock.thinq.requests().len();
    let again = Arc::new(again);
    let (p, c) = (again.clone(), rig.ctx.clone());
    tokio::spawn(async move { p.run(c).await });
    rig.wait("the second plugin's first request", || {
        rig.mock.thinq.requests().len() > marker
    })
    .await;
    assert_eq!(
        rig.mock.thinq.requests()[marker].headers["x-client-id"],
        first
    );
}

#[tokio::test]
async fn setup_declares_the_actions_and_no_entities() {
    let mock = mock_cloud::start("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let (ctx, _backend, _cancel) = fake_ctx("lg_thinq");
    let mut p = plugin();
    let setup = p.setup(&ctx, &cfg(&mock.base("thinq"), "")).await.unwrap();
    assert!(setup.entities.is_empty());
    let actions: Vec<_> = setup
        .actions
        .iter()
        .map(|a| (a.domain.as_str(), a.name.as_str(), a.kind))
        .collect();
    assert_eq!(
        actions,
        [
            ("lg_thinq", "refresh", lar_plugin_api::ActionKind::Service),
            (
                "select",
                "select_option",
                lar_plugin_api::ActionKind::Entity
            ),
        ]
    );
    assert!(
        mock.thinq.requests().is_empty(),
        "setup must not touch the network"
    );
}

#[tokio::test]
async fn discovery_adds_the_three_dryer_entities() {
    let rig = Rig::new("").await;
    assert_eq!(
        rig.added(),
        [
            "sensor.dryer_current_status",
            "binary_sensor.dryer_remote_start",
            "select.dryer_operation"
        ]
    );
    let names: Vec<_> = rig
        .backend
        .added
        .lock()
        .unwrap()
        .iter()
        .map(|d| d.name.clone().unwrap())
        .collect();
    assert_eq!(names[0], "Dryer current status");
}

#[tokio::test]
async fn discovery_keeps_dryers_and_washers_and_skips_the_rest() {
    let rig = Rig::with(
        |m| {
            m.thinq.add_device("washer-1", "DEVICE_WASHER", "LG Washer");
            m.thinq
                .add_device("fridge-1", "DEVICE_REFRIGERATOR", "Fridge");
            m.thinq.add_device("dryer-2", "DEVICE_DRYER", "Dryer");
        },
        "",
    )
    .await;
    rig.wait("the third appliance", || rig.added().len() == 9)
        .await;
    let added = rig.added();
    assert!(added.contains(&"select.lg_washer_operation".to_string()));
    assert!(added.contains(&"sensor.dryer_2_current_status".to_string()));
    assert!(!added.iter().any(|e| e.contains("fridge")));

    // A washer takes its own operation-mode property.
    rig.call(select_call("select.lg_washer_operation", "power_off"))
        .await
        .unwrap();
    let post = rig
        .mock
        .thinq
        .requests()
        .into_iter()
        .find(|r| r.method == "POST")
        .unwrap();
    assert_eq!(post.path, "/devices/washer-1/control");
    assert_eq!(
        post.body,
        Some(json!({"operation": {"washerOperationMode": "POWER_OFF"}}))
    );
}

#[tokio::test]
async fn refresh_publishes_the_states() {
    let rig = Rig::new("poll_interval_secs: 0\n").await;
    assert_eq!(
        rig.state("sensor.dryer_current_status").as_deref(),
        Some("initial")
    );
    assert_eq!(
        rig.state("binary_sensor.dryer_remote_start").as_deref(),
        Some("on")
    );
    assert_eq!(
        rig.state("select.dryer_operation").as_deref(),
        Some("unknown")
    );
    assert_eq!(
        rig.attributes("select.dryer_operation")["options"],
        json!(["start", "stop", "power_off"])
    );

    rig.mock.thinq.set_state("END");
    rig.mock.thinq.set_remote(false);
    let reply = rig.call(refresh_call()).await.unwrap();
    assert_eq!(reply, json!({"devices": 1}));
    assert_eq!(
        rig.state("sensor.dryer_current_status").as_deref(),
        Some("end")
    );
    assert_eq!(
        rig.state("binary_sensor.dryer_remote_start").as_deref(),
        Some("off")
    );
    assert!(matches!(rig.health(), Some(Health::Ok)));
}

#[tokio::test]
async fn both_state_shapes_are_read() {
    let rig = Rig::with(|m| m.thinq.set_list_shape(true), "").await;
    assert_eq!(
        rig.state("sensor.dryer_current_status").as_deref(),
        Some("initial")
    );
    assert_eq!(
        rig.state("binary_sensor.dryer_remote_start").as_deref(),
        Some("on")
    );

    rig.mock.thinq.set_list_shape(false);
    rig.mock.thinq.set_state("PAUSE");
    rig.call(refresh_call()).await.unwrap();
    assert_eq!(
        rig.state("sensor.dryer_current_status").as_deref(),
        Some("pause")
    );
}

#[tokio::test]
async fn starting_the_dryer_polls_until_running() {
    let rig = Rig::with(
        |m| m.thinq.set_run_delay(Duration::from_millis(300)),
        "poll_interval_secs: 0\n",
    )
    .await;
    rig.call(select_call("select.dryer_operation", "start"))
        .await
        .unwrap();
    // The action returns once the POST succeeded, before the dryer has changed state.
    assert_eq!(
        rig.state("sensor.dryer_current_status").as_deref(),
        Some("initial")
    );
    let post = rig
        .mock
        .thinq
        .requests()
        .into_iter()
        .find(|r| r.method == "POST")
        .unwrap();
    assert_eq!(
        post.body,
        Some(json!({"operation": {"dryerOperationMode": "START"}}))
    );
    rig.wait_state("sensor.dryer_current_status", "running")
        .await;
    // And the watcher stops once it saw the change.
    let seen = rig.mock.thinq.requests().len();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(rig.mock.thinq.requests().len() <= seen + 1);
}

#[tokio::test]
async fn remote_control_off_is_an_error() {
    let rig = Rig::new("").await;
    rig.mock.thinq.set_remote(false);
    let err = rig
        .call(select_call("select.dryer_operation", "start"))
        .await
        .unwrap_err();
    let text = err.to_string();
    assert!(text.starts_with("2301: "), "{text}");
    assert_eq!(rig.mock.thinq.state(), "INITIAL");
}

#[tokio::test]
async fn bad_select_calls_are_rejected_before_any_request() {
    let rig = Rig::new("").await;
    let before = rig.mock.thinq.requests().len();
    let bad_option = rig
        .call(select_call("select.dryer_operation", "explode"))
        .await;
    assert!(matches!(bad_option, Err(PluginError::BadData(_))));
    let bad_target = rig.call(select_call("select.nope", "start")).await;
    assert!(matches!(bad_target, Err(PluginError::BadData(_))));
    let mut untargeted = select_call("select.dryer_operation", "start");
    untargeted.target.clear();
    assert!(matches!(
        rig.call(untargeted).await,
        Err(PluginError::BadData(_))
    ));
    let unknown = rig
        .call(ActionCall {
            domain: "lg_thinq".into(),
            name: "dance".into(),
            target: vec![],
            data: Value::Null,
        })
        .await;
    assert!(matches!(unknown, Err(PluginError::UnknownAction(_))));
    assert_eq!(rig.mock.thinq.requests().len(), before);
}

#[tokio::test]
async fn failures_make_entities_unavailable_and_three_in_a_row_mark_the_plugin_down() {
    let rig = Rig::new("poll_interval_secs: 0\n").await;
    rig.mock.thinq.fail_next(3, 500);
    for n in 1..=3 {
        let err = rig.call(refresh_call()).await.unwrap_err();
        assert!(err.to_string().starts_with("2000: "), "{err}");
        for e in [
            "sensor.dryer_current_status",
            "binary_sensor.dryer_remote_start",
            "select.dryer_operation",
        ] {
            assert_eq!(rig.state(e).as_deref(), Some(UNAVAILABLE), "{e}");
        }
        let down = matches!(rig.health(), Some(Health::Down(_)));
        assert_eq!(down, n == 3, "after {n} failures");
    }
    // A good read brings everything back.
    rig.call(refresh_call()).await.unwrap();
    assert_eq!(
        rig.state("sensor.dryer_current_status").as_deref(),
        Some("initial")
    );
    assert_eq!(
        rig.state("select.dryer_operation").as_deref(),
        Some("unknown")
    );
    assert!(matches!(rig.health(), Some(Health::Ok)));
}

#[tokio::test]
async fn background_polling_picks_up_changes() {
    let rig = Rig::new("poll_interval_secs: 1\n").await;
    rig.mock.thinq.set_state("END");
    rig.wait_state("sensor.dryer_current_status", "end").await;
}

#[tokio::test]
async fn run_stops_when_cancelled() {
    let mock = mock_cloud::start("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let (ctx, _backend, cancel) = fake_ctx("lg_thinq");
    let mut p = plugin();
    p.setup(&ctx, &cfg(&mock.base("thinq"), "")).await.unwrap();
    let p = Arc::new(p);
    let (p2, c2) = (p.clone(), ctx.clone());
    let task = tokio::spawn(async move { p2.run(c2).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    cancel.cancel();
    let done = tokio::time::timeout(Duration::from_secs(1), task).await;
    assert!(matches!(done, Ok(Ok(Ok(())))));
}

#[tokio::test]
async fn the_token_never_appears_in_debug_or_errors() {
    let config = LgThinqConfig {
        access_token: TOKEN.into(),
        country: "US".into(),
        region: Region::Aic,
        poll_interval_secs: 600,
        api_base: None,
    };
    let shown = format!("{config:?}");
    assert!(!shown.contains(TOKEN), "{shown}");
    assert!(shown.contains("<secret>"));

    // A config error that quotes the offending value.
    let mock = mock_cloud::start("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let (ctx, _backend, _cancel) = fake_ctx("lg_thinq");
    let mut p = plugin();
    let bad = cfg(&mock.base("thinq"), &format!("bogus: {TOKEN}\n"));
    let err = p.setup(&ctx, &bad).await.unwrap_err().to_string();
    assert!(!err.contains(TOKEN), "{err}");

    // The cloud refusing the token, and an unreachable server.
    mock.thinq.set_token("a-different-token");
    p.setup(&ctx, &cfg(&mock.base("thinq"), "")).await.unwrap();
    let err = p.run(ctx.clone()).await.unwrap_err().to_string();
    assert!(err.starts_with("1103: "), "{err}");
    assert!(!err.contains(TOKEN), "{err}");

    let mut p = plugin();
    p.setup(&ctx, &cfg("http://127.0.0.1:1", "")).await.unwrap();
    let err = p.run(ctx.clone()).await.unwrap_err().to_string();
    assert!(err.contains("could not reach"), "{err}");
    assert!(!err.contains(TOKEN), "{err}");
}

#[tokio::test]
async fn config_problems_are_reported() {
    let (ctx, _backend, _cancel) = fake_ctx("lg_thinq");
    for (text, want) in [
        ("access_token: ''\n", "access_token"),
        ("access_token: x\ncountry: USA\n", "country"),
        ("access_token: x\napi_base: ftp://nope\n", "api_base"),
    ] {
        let config = PluginConfig {
            path: "lg_thinq.yaml".into(),
            text: text.into(),
            redact: vec![],
        };
        let err = plugin().setup(&ctx, &config).await.unwrap_err().to_string();
        assert!(err.contains(want), "{err}");
    }
    // Defaults: region aic gives the US base URL.
    let mut config: LgThinqConfig = PluginConfig {
        path: "x".into(),
        text: "access_token: x\n".into(),
        redact: vec![],
    }
    .parse()
    .unwrap();
    config.validate().unwrap();
    assert_eq!(config.base_url(), "https://api-aic.lgthinq.com");
    assert_eq!(config.poll_interval_secs, 600);
}

/// Lists the real devices. Needs `LG_THINQ_TOKEN` (and optionally `LG_THINQ_COUNTRY`); run with
/// `cargo test -p lar-plugin-lg-thinq lg_live -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "talks to the real LG ThinQ cloud"]
async fn lg_live() {
    let token = std::env::var("LG_THINQ_TOKEN").expect("set LG_THINQ_TOKEN");
    let country = std::env::var("LG_THINQ_COUNTRY").unwrap_or_else(|_| "US".into());
    let (ctx, backend, _cancel) = fake_ctx("lg_thinq");
    let mut p = plugin();
    let config = PluginConfig {
        path: "lg_thinq.yaml".into(),
        text: format!("access_token: {token}\ncountry: {country}\n"),
        redact: vec![token],
    };
    p.setup(&ctx, &config).await.unwrap();
    let core = p.core().unwrap().clone();
    core.discover(&ctx).await.unwrap();
    core.refresh_all(&ctx).await.unwrap();
    for (id, state, _) in backend.published.lock().unwrap().iter() {
        println!("{id} = {state}");
    }
    assert!(
        !backend.added.lock().unwrap().is_empty(),
        "no dryer or washer found"
    );
}
