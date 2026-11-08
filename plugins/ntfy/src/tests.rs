//! Tests run against `mock-ntfy` with real time and short timeouts.

use std::sync::Arc;
use std::time::Duration;

use lar_plugin_api::testing::{FakeBackend, fake_ctx};
use lar_plugin_api::{ActionCall, Ctx, Health, Integration, PluginConfig, PluginError};
use mock_ntfy::MockNtfy;
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use super::*;

const TOPIC: &str = "lar-test";

fn cfg(text: String) -> PluginConfig {
    PluginConfig {
        path: "ntfy.yaml".into(),
        text,
        redact: vec![],
    }
}

fn yaml(server: &str, extra: &str) -> PluginConfig {
    cfg(format!(
        "server: {server}\ntopic: {TOPIC}\nidle_timeout_secs: 1\n{extra}"
    ))
}

fn notify(data: Value) -> ActionCall {
    ActionCall {
        domain: "notify".into(),
        name: "ntfy".into(),
        target: vec![],
        data,
    }
}

struct Rig {
    mock: MockNtfy,
    plugin: Arc<Ntfy>,
    ctx: Ctx,
    backend: Arc<FakeBackend>,
    cancel: Box<dyn Fn()>,
}

impl Rig {
    async fn new(keepalive: Duration, extra: &str) -> Self {
        let mock = MockNtfy::start_local(keepalive).await.unwrap();
        let (ctx, backend, cancel) = fake_ctx("ntfy");
        let mut plugin = Ntfy {
            backoff_base: Duration::from_millis(50),
            ..Ntfy::default()
        };
        plugin.setup(&ctx, &yaml(&mock.url(), extra)).await.unwrap();
        Rig {
            mock,
            plugin: Arc::new(plugin),
            ctx,
            backend,
            cancel: Box::new(move || cancel.cancel()),
        }
    }

    fn spawn_run(&self) -> JoinHandle<Result<(), PluginError>> {
        let plugin = self.plugin.clone();
        let ctx = self.ctx.clone();
        tokio::spawn(async move { plugin.run(ctx).await })
    }

    fn states(&self) -> Vec<String> {
        let published = self.backend.published.lock().unwrap();
        published.iter().map(|(_, s, _)| s.clone()).collect()
    }

    async fn wait_states(&self, n: usize) {
        wait_until(|| self.states().len() >= n).await;
    }

    async fn wait_open(&self) {
        wait_until(|| self.backend.health.lock().unwrap().last() == Some(&Health::Ok)).await;
    }
}

async fn wait_until(mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for condition");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn publish_sends_json_and_returns_id() {
    let rig = Rig::new(Duration::from_secs(30), "").await;
    let reply = rig
        .plugin
        .call(
            &rig.ctx,
            notify(json!({"message": "hi", "title": "T", "priority": 4, "tags": ["a", "b"]})),
        )
        .await
        .unwrap();
    assert_eq!(
        rig.mock.publishes(),
        vec![json!({
            "topic": TOPIC, "message": "hi", "title": "T", "priority": 4, "tags": ["a", "b"]
        })]
    );
    assert_eq!(reply["event"], "message");
    assert!(!reply["id"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn publish_omits_unset_fields() {
    let rig = Rig::new(Duration::from_secs(30), "").await;
    rig.plugin
        .call(&rig.ctx, notify(json!({"message": "hi"})))
        .await
        .unwrap();
    assert_eq!(
        rig.mock.publishes(),
        vec![json!({"topic": TOPIC, "message": "hi"})]
    );
}

#[tokio::test]
async fn bad_action_data_is_rejected() {
    let rig = Rig::new(Duration::from_secs(30), "").await;
    for data in [
        json!({}),
        json!({"message": "x", "priority": 9}),
        json!({"message": "x", "bogus": 1}),
        Value::Null,
    ] {
        let err = rig.plugin.call(&rig.ctx, notify(data)).await.unwrap_err();
        assert!(matches!(err, PluginError::BadData(_)), "{err}");
    }
    let mut other = notify(json!({"message": "x"}));
    other.name = "nope".into();
    let err = rig.plugin.call(&rig.ctx, other).await.unwrap_err();
    assert!(matches!(err, PluginError::UnknownAction(_)), "{err}");
    assert!(rig.mock.publishes().is_empty());
}

#[tokio::test]
async fn publish_500_is_an_error_with_status() {
    let rig = Rig::new(Duration::from_secs(30), "").await;
    rig.mock.set_publish_failure(true);
    let err = rig
        .plugin
        .call(&rig.ctx, notify(json!({"message": "x"})))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("500"), "{err}");
    assert!(err.contains("mock failure"), "{err}");
}

#[tokio::test]
async fn published_message_comes_back_on_the_stream() {
    let rig = Rig::new(Duration::from_secs(30), "").await;
    let run = rig.spawn_run();
    rig.wait_open().await;
    let reply = rig
        .plugin
        .call(
            &rig.ctx,
            notify(json!({"message": "hello", "title": "T", "priority": 5, "tags": ["x"]})),
        )
        .await
        .unwrap();
    rig.wait_states(1).await;
    let published = rig.backend.published.lock().unwrap().clone();
    let (id, state, attrs) = &published[0];
    assert_eq!(id.as_str(), "sensor.ntfy_last_message");
    assert_eq!(state, "hello");
    assert_eq!(attrs["title"], "T");
    assert_eq!(attrs["priority"], 5);
    assert_eq!(attrs["tags"], json!(["x"]));
    assert_eq!(attrs["ntfy_id"], reply["id"]);
    let time = attrs["time"].as_str().unwrap();
    assert!(time.parse::<jiff::Timestamp>().is_ok(), "{time}");
    assert!(time.ends_with('Z'), "{time}");
    (rig.cancel)();
    run.await.unwrap().unwrap();
}

#[tokio::test]
async fn keepalives_publish_nothing() {
    let rig = Rig::new(Duration::from_millis(30), "").await;
    let run = rig.spawn_run();
    rig.wait_open().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(rig.states().is_empty());
    assert_eq!(rig.mock.stream_requests().len(), 1);
    (rig.cancel)();
    run.await.unwrap().unwrap();
}

#[tokio::test]
async fn bad_line_is_skipped() {
    let rig = Rig::new(Duration::from_secs(30), "").await;
    let run = rig.spawn_run();
    rig.wait_open().await;
    rig.mock.send_raw_line(TOPIC, "this is not json {");
    rig.mock
        .send_raw_line(TOPIC, r#"{"event":"message","message":7}"#);
    rig.mock.push(TOPIC, "after");
    rig.wait_states(1).await;
    assert_eq!(rig.states(), vec!["after"]);
    assert_eq!(rig.mock.stream_requests().len(), 1, "stream must survive");
    (rig.cancel)();
    run.await.unwrap().unwrap();
}

#[tokio::test]
async fn dropped_stream_reconnects_with_since() {
    let rig = Rig::new(Duration::from_secs(30), "").await;
    let run = rig.spawn_run();
    rig.wait_open().await;
    let first = rig.mock.push(TOPIC, "one");
    rig.wait_states(1).await;
    rig.mock.drop_streams();
    // Sent while nobody is connected; it must still arrive through `since`.
    rig.mock.push(TOPIC, "two");
    rig.wait_states(2).await;
    assert_eq!(rig.states(), vec!["one", "two"]);
    let requests = rig.mock.stream_requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].since, None);
    assert_eq!(requests[1].since.as_deref(), Some(first.as_str()));
    (rig.cancel)();
    run.await.unwrap().unwrap();
}

#[tokio::test]
async fn silent_stream_reconnects_after_idle_timeout() {
    let rig = Rig::new(Duration::from_millis(100), "").await;
    let run = rig.spawn_run();
    rig.wait_open().await;
    rig.mock.set_silent(true);
    wait_until(|| rig.mock.stream_requests().len() >= 2).await;
    assert!(matches!(
        rig.backend.health.lock().unwrap().last(),
        Some(Health::Degraded(_))
    ));
    rig.mock.set_silent(false);
    rig.mock.push(TOPIC, "back");
    rig.wait_states(1).await;
    assert_eq!(rig.states(), vec!["back"]);
    (rig.cancel)();
    run.await.unwrap().unwrap();
}

#[tokio::test]
async fn long_multibyte_message_is_cut_to_255_chars() {
    let rig = Rig::new(Duration::from_secs(30), "").await;
    let run = rig.spawn_run();
    rig.wait_open().await;
    rig.mock.push(TOPIC, &"héllo日本🙂".repeat(50));
    rig.wait_states(1).await;
    let state = &rig.states()[0];
    assert_eq!(state.chars().count(), 255);
    assert!("héllo日本🙂".repeat(50).starts_with(state.as_str()));
    (rig.cancel)();
    run.await.unwrap().unwrap();
}

#[tokio::test]
async fn cancellation_ends_run_within_a_second() {
    let rig = Rig::new(Duration::from_secs(30), "").await;
    let run = rig.spawn_run();
    rig.wait_open().await;
    let t = Instant::now();
    (rig.cancel)();
    run.await.unwrap().unwrap();
    assert!(t.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn cancellation_during_backoff_ends_run() {
    let mut rig = Rig::new(Duration::from_secs(30), "").await;
    Arc::get_mut(&mut rig.plugin).unwrap().backoff_base = Duration::from_secs(60);
    let run = rig.spawn_run();
    rig.wait_open().await;
    rig.mock.drop_streams();
    wait_until(|| {
        matches!(
            rig.backend.health.lock().unwrap().last(),
            Some(Health::Degraded(_))
        )
    })
    .await;
    let t = Instant::now();
    (rig.cancel)();
    run.await.unwrap().unwrap();
    assert!(t.elapsed() < Duration::from_secs(1));
}

#[tokio::test]
async fn subscribe_false_just_waits_for_cancellation() {
    let rig = Rig::new(Duration::from_secs(30), "subscribe: false\n").await;
    let run = rig.spawn_run();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!run.is_finished());
    assert!(rig.mock.stream_requests().is_empty());
    (rig.cancel)();
    run.await.unwrap().unwrap();
}

#[tokio::test]
async fn setup_declares_entity_and_action() {
    let (ctx, _b, _c) = fake_ctx("ntfy");
    let mut plugin = Ntfy::default();
    let setup = plugin
        .setup(&ctx, &cfg("topic: abc\n".into()))
        .await
        .unwrap();
    assert_eq!(setup.entities.len(), 1);
    assert_eq!(setup.entities[0].id.as_str(), "sensor.ntfy_last_message");
    assert_eq!(setup.actions.len(), 1);
    assert_eq!(
        (
            setup.actions[0].domain.as_str(),
            setup.actions[0].name.as_str()
        ),
        ("notify", "ntfy")
    );
    let config = plugin.config.as_ref().unwrap();
    assert_eq!(config.server, "https://ntfy.sh");
    assert!(config.subscribe);
    assert_eq!(config.idle_timeout_secs, 120);
}

#[tokio::test]
async fn bad_config_is_rejected() {
    let (ctx, _b, _c) = fake_ctx("ntfy");
    for text in [
        "topic: ''\n",
        "topic: a/b\n",
        "server: ftp://x\ntopic: t\n",
        "server: 'http://'\ntopic: t\n",
        "server: ntfy.sh\ntopic: t\n",
        "topic: t\nidle_timeout_secs: 0\n",
        "topic: t\nbogus: 1\n",
        "server: https://ntfy.sh\n",
    ] {
        let err = Ntfy::default().setup(&ctx, &cfg(text.into())).await;
        assert!(matches!(err, Err(PluginError::Config(_))), "{text}");
    }
}

#[test]
fn trailing_slash_is_trimmed_from_server() {
    let mut c = NtfyConfig {
        server: "http://127.0.0.1:1/".into(),
        topic: "t".into(),
        subscribe: true,
        idle_timeout_secs: 1,
    };
    c.validate().unwrap();
    assert_eq!(c.server, "http://127.0.0.1:1");
}

#[test]
fn schema_describes_the_config() {
    let schema = serde_json::to_value(Ntfy::default().config_schema()).unwrap();
    assert!(schema["properties"]["topic"].is_object());
    assert!(schema["properties"]["idle_timeout_secs"].is_object());
}

#[test]
fn backoff_doubles_caps_and_jitters() {
    let base = Duration::from_secs(1);
    assert_eq!(backoff_delay(base, 0, 0.5), Duration::from_secs(1));
    assert_eq!(backoff_delay(base, 3, 0.5), Duration::from_secs(8));
    assert_eq!(backoff_delay(base, 30, 0.5), MAX_BACKOFF);
    assert_eq!(backoff_delay(base, 0, 0.0), Duration::from_millis(800));
    assert_eq!(backoff_delay(base, 0, 1.0), Duration::from_millis(1200));
    for _ in 0..100 {
        let f = jitter_fraction();
        assert!((0.0..1.0).contains(&f), "{f}");
    }
}

#[test]
fn truncation_never_splits_a_character() {
    assert_eq!(truncate_state("abc"), "abc");
    let long = "é".repeat(300);
    let cut = truncate_state(&long);
    assert_eq!(cut.chars().count(), 255);
    assert_eq!(cut.len(), 510);
}

/// Needs the internet: publishes to the real ntfy.sh and reads the message back.
#[tokio::test]
#[ignore = "needs the internet"]
async fn publish_and_receive_live() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let topic = format!(
        "lar-p0-test-{nanos:08x}{:08x}",
        jitter_fraction().to_bits() as u32
    );
    let (ctx, backend, cancel) = fake_ctx("ntfy");
    let mut plugin = Ntfy::default();
    plugin
        .setup(
            &ctx,
            &cfg(format!("topic: {topic}\nidle_timeout_secs: 30\n")),
        )
        .await
        .unwrap();
    let plugin = Arc::new(plugin);
    let run = {
        let (plugin, ctx) = (plugin.clone(), ctx.clone());
        tokio::spawn(async move { plugin.run(ctx).await })
    };
    let deadline = Instant::now() + Duration::from_secs(20);
    while backend.health.lock().unwrap().last() != Some(&Health::Ok) {
        assert!(Instant::now() < deadline, "no open event from ntfy.sh");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    plugin
        .call(
            &ctx,
            notify(json!({"message": "live test", "title": "lar"})),
        )
        .await
        .unwrap();
    while backend.published.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "message did not come back");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(backend.published.lock().unwrap()[0].1, "live test");
    cancel.cancel();
    run.await.unwrap().unwrap();
}
