//! Tests run against the Pushover mock in `mock-cloud`, with real sockets and short delays.

use std::time::Duration;

use lar_plugin_api::testing::{FakeBackend, fake_ctx};
use lar_plugin_api::{ActionCall, Ctx, Health, Integration, PluginConfig, PluginError};
use mock_cloud::MockCloud;
use serde_json::{Value, json};
use std::sync::Arc;

use super::*;

const TOKEN: &str = "tok-SECRET-123";
const USER: &str = "usr-SECRET-456";

fn cfg(text: String) -> PluginConfig {
    PluginConfig {
        path: "pushover.yaml".into(),
        text,
        redact: vec![TOKEN.into(), USER.into()],
    }
}

fn yaml(base: &str, extra: &str) -> PluginConfig {
    cfg(format!(
        "token: {TOKEN}\nuser: {USER}\napi_base: {base}\n{extra}"
    ))
}

fn notify(data: Value) -> ActionCall {
    ActionCall {
        domain: "notify".into(),
        name: "pushover".into(),
        target: vec![],
        data,
    }
}

struct Rig {
    mock: MockCloud,
    plugin: Pushover,
    ctx: Ctx,
    backend: Arc<FakeBackend>,
}

impl Rig {
    async fn new(extra: &str) -> Self {
        let mock = mock_cloud::start("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        mock.pushover.set_credentials(TOKEN, USER);
        let (ctx, backend, _cancel) = fake_ctx("pushover");
        let mut plugin = Pushover {
            retry_delay: Duration::from_millis(20),
            request_timeout: Duration::from_secs(2),
            ..Pushover::default()
        };
        plugin
            .setup(&ctx, &yaml(&mock.base("pushover"), extra))
            .await
            .unwrap();
        Rig {
            mock,
            plugin,
            ctx,
            backend,
        }
    }

    async fn send(&self, data: Value) -> Result<Value, PluginError> {
        self.plugin.call(&self.ctx, notify(data)).await
    }

    fn health(&self) -> Option<Health> {
        self.backend.health.lock().unwrap().last().cloned()
    }
}

#[tokio::test]
async fn sends_the_right_form_fields() {
    let rig = Rig::new("").await;
    let reply = rig
        .send(json!({
            "message": "Dryer is done", "title": "Laundry", "priority": 1,
            "sound": "magic", "url": "https://example.com", "url_title": "Open",
            "ttl": 600, "device": "phone", "html": true
        }))
        .await
        .unwrap();
    assert!(reply["request"].as_str().is_some());
    assert!(reply.get("receipt").is_none());
    let sent = rig.mock.pushover.messages();
    assert_eq!(sent.len(), 1);
    let m = &sent[0];
    let want = [
        ("token", TOKEN),
        ("user", USER),
        ("message", "Dryer is done"),
        ("title", "Laundry"),
        ("priority", "1"),
        ("sound", "magic"),
        ("url", "https://example.com"),
        ("url_title", "Open"),
        ("ttl", "600"),
        ("device", "phone"),
        ("html", "1"),
    ];
    for (k, v) in want {
        assert_eq!(m.get(k).map(String::as_str), Some(v), "field {k}");
    }
    assert_eq!(m.len(), want.len(), "no extra fields: {m:?}");
    assert!(matches!(rig.health(), Some(Health::Ok)));
}

#[tokio::test]
async fn config_device_and_sound_apply_unless_overridden() {
    let rig = Rig::new("device: kitchen\nsound: pushover\n").await;
    rig.send(json!({"message": "a"})).await.unwrap();
    rig.send(json!({"message": "b", "device": "den", "sound": "siren"}))
        .await
        .unwrap();
    let sent = rig.mock.pushover.messages();
    assert_eq!(sent[0]["device"], "kitchen");
    assert_eq!(sent[0]["sound"], "pushover");
    assert_eq!(sent[1]["device"], "den");
    assert_eq!(sent[1]["sound"], "siren");
}

#[tokio::test]
async fn multibyte_text_is_truncated_on_character_boundaries() {
    let rig = Rig::new("").await;
    // Three bytes per character, so a byte-based cut at 1024 would split one.
    let message = "\u{3042}".repeat(1500);
    let title = "\u{1F600}".repeat(300);
    rig.send(json!({"message": message, "title": title}))
        .await
        .unwrap();
    let m = &rig.mock.pushover.messages()[0];
    assert_eq!(m["message"].chars().count(), 1024);
    assert_eq!(m["title"].chars().count(), 250);
    assert!(m["message"].chars().all(|c| c == '\u{3042}'));
}

#[tokio::test]
async fn priority_two_defaults_and_clamps() {
    let rig = Rig::new("").await;
    let reply = rig
        .send(json!({"message": "fire", "priority": 2}))
        .await
        .unwrap();
    assert!(reply["receipt"].as_str().is_some(), "{reply}");
    rig.send(json!({"message": "x", "priority": 2, "retry": 5, "expire": 99999}))
        .await
        .unwrap();
    rig.send(json!({"message": "y", "priority": 2, "retry": 120, "expire": 600}))
        .await
        .unwrap();
    let sent = rig.mock.pushover.messages();
    let pair = |i: usize| (sent[i]["retry"].as_str(), sent[i]["expire"].as_str());
    assert_eq!(pair(0), ("60", "3600"));
    assert_eq!(pair(1), ("30", "10800"));
    assert_eq!(pair(2), ("120", "600"));
}

#[tokio::test]
async fn retry_and_expire_are_not_sent_below_priority_two() {
    let rig = Rig::new("").await;
    rig.send(json!({"message": "x", "priority": 1, "retry": 60, "expire": 60}))
        .await
        .unwrap();
    let m = &rig.mock.pushover.messages()[0];
    assert!(!m.contains_key("retry") && !m.contains_key("expire"));
}

#[tokio::test]
async fn a_500_is_retried_and_then_succeeds() {
    let rig = Rig::new("").await;
    rig.mock.pushover.fail_next(2, 500);
    rig.send(json!({"message": "hi"})).await.unwrap();
    assert_eq!(rig.mock.pushover.attempts(), 3);
    assert_eq!(rig.mock.pushover.messages().len(), 1);
    assert!(matches!(rig.health(), Some(Health::Ok)));
}

#[tokio::test]
async fn persistent_5xx_gives_up_after_three_attempts() {
    let rig = Rig::new("").await;
    rig.mock.pushover.fail_next(10, 503);
    let err = rig.send(json!({"message": "hi"})).await.unwrap_err();
    assert!(err.to_string().contains("3 attempts"), "{err}");
    assert_eq!(rig.mock.pushover.attempts(), 3);
    assert!(matches!(rig.health(), Some(Health::Degraded(_))));
}

#[tokio::test]
async fn a_400_is_not_retried_and_shows_pushovers_errors() {
    let rig = Rig::new("").await;
    rig.mock.pushover.set_credentials("other", "other");
    let err = rig
        .send(json!({"message": "hi"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("HTTP 400"), "{err}");
    assert!(err.contains("application token is invalid"), "{err}");
    assert_eq!(rig.mock.pushover.attempts(), 1, "a 4xx must not be retried");
    assert!(matches!(rig.health(), Some(Health::Degraded(_))));
}

#[tokio::test]
async fn quota_errors_are_not_retried() {
    let rig = Rig::new("").await;
    rig.mock.pushover.set_quota_exceeded(true);
    let err = rig
        .send(json!({"message": "hi"}))
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("429") && err.contains("monthly"), "{err}");
    assert_eq!(rig.mock.pushover.attempts(), 1);
}

#[tokio::test]
async fn secrets_do_not_appear_in_errors_or_debug_output() {
    let rig = Rig::new("").await;
    rig.mock.pushover.set_credentials("other", "other");
    let rejected = rig
        .send(json!({"message": "hi"}))
        .await
        .unwrap_err()
        .to_string();
    rig.mock.pushover.fail_next(5, 500);
    let failed = rig
        .send(json!({"message": "hi"}))
        .await
        .unwrap_err()
        .to_string();
    let bad_data = rig.send(json!({"nope": 1})).await.unwrap_err().to_string();
    let health = format!("{:?}", rig.backend.health.lock().unwrap());
    let debug = format!("{:?}", rig.plugin.config);
    for text in [rejected, failed, bad_data, health, debug] {
        assert!(
            !text.contains(TOKEN) && !text.contains(USER),
            "leaked: {text}"
        );
    }
    // A config typo must not quote the secrets either.
    let mut p = Pushover::default();
    let bad = cfg(format!("token: {TOKEN}\nuser: {USER}\nbogus: 1\n"));
    let err = p.setup(&rig.ctx, &bad).await.unwrap_err().to_string();
    assert!(!err.contains(TOKEN) && !err.contains(USER), "{err}");
}

#[tokio::test]
async fn bad_action_data_is_rejected_before_sending() {
    let rig = Rig::new("").await;
    for data in [
        json!({}),
        json!({"message": ""}),
        json!({"message": "x", "priority": 3}),
        json!({"message": "x", "priority": -3}),
        json!({"message": "x", "colour": "red"}),
    ] {
        let err = rig.send(data).await.unwrap_err();
        assert!(matches!(err, PluginError::BadData(_)), "{err}");
    }
    assert_eq!(rig.mock.pushover.attempts(), 0);
    let wrong = ActionCall {
        name: "other".into(),
        ..notify(json!({"message": "x"}))
    };
    assert!(matches!(
        rig.plugin.call(&rig.ctx, wrong).await,
        Err(PluginError::UnknownAction(_))
    ));
}

#[tokio::test]
async fn setup_declares_the_action_and_validates_config() {
    let (ctx, _b, _c) = fake_ctx("pushover");
    let mut p = Pushover::default();
    let setup = p
        .setup(
            &ctx,
            &yaml("http://127.0.0.1:9/pushover/", "device: \"\"\n"),
        )
        .await
        .unwrap();
    assert!(setup.entities.is_empty());
    assert_eq!(setup.actions.len(), 1);
    assert_eq!(setup.actions[0].domain, "notify");
    assert_eq!(setup.actions[0].name, "pushover");
    let c = p.config.as_ref().unwrap();
    assert_eq!(c.api_base, "http://127.0.0.1:9/pushover");
    assert_eq!(c.device, None);
    for text in [
        "token: \"\"\nuser: u\n".to_string(),
        "token: t\nuser: \"\"\n".to_string(),
        "token: t\nuser: u\napi_base: ftp://x\n".to_string(),
    ] {
        let err = Pushover::default().setup(&ctx, &cfg(text)).await;
        assert!(matches!(err, Err(PluginError::Config(_))));
    }
}

#[tokio::test]
async fn cancellation_interrupts_the_retry_wait() {
    let rig = Rig::new("").await;
    let (ctx, _b, cancel) = fake_ctx("pushover");
    let mut plugin = Pushover {
        retry_delay: Duration::from_secs(60),
        ..Pushover::default()
    };
    plugin
        .setup(&ctx, &yaml(&rig.mock.base("pushover"), ""))
        .await
        .unwrap();
    rig.mock.pushover.fail_next(5, 500);
    let call = plugin.call(&ctx, notify(json!({"message": "hi"})));
    let stop = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();
    };
    let (res, ()) =
        tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(call, stop) })
            .await
            .unwrap();
    assert!(res.unwrap_err().to_string().contains("cancelled"));
}

/// Sends a real notification. Needs `PUSHOVER_TOKEN` and `PUSHOVER_USER` in the environment.
#[tokio::test]
#[ignore = "talks to the real Pushover API"]
async fn pushover_live() {
    let token = std::env::var("PUSHOVER_TOKEN").unwrap();
    let user = std::env::var("PUSHOVER_USER").unwrap();
    let (ctx, _b, _c) = fake_ctx("pushover");
    let mut p = Pushover::default();
    let text = format!("token: {token}\nuser: {user}\n");
    let config = PluginConfig {
        path: "pushover.yaml".into(),
        text,
        redact: vec![token, user],
    };
    p.setup(&ctx, &config).await.unwrap();
    let reply = p
        .call(
            &ctx,
            notify(json!({"message": "Lar live test", "priority": -1})),
        )
        .await
        .unwrap();
    assert!(reply["request"].as_str().is_some());
}
