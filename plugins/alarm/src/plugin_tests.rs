//! Tests for the alarm plugin (card AP, tests 1 to 13), on `FakeBackend` and paused tokio time.

use std::sync::Arc;
use std::time::Duration;

use jiff::SignedDuration;
use lar_plugin_api::testing::{FakeBackend, fake_ctx, test_http_client};
use lar_plugin_api::{
    ActionCall, Attributes, Ctx, EntityId, Health, Integration, PluginConfig, PluginError,
};
use serde_json::{Value, json};
use tokio::task::JoinHandle;

use crate::{Alarm, Machine};

const PANEL: &str = "alarm_control_panel.security";
const SWITCH: &str = "switch.security_auto_arm";
const FRONT: &str = "binary_sensor.front_door";
const BACK: &str = "binary_sensor.back_door";

fn id(s: &str) -> EntityId {
    EntityId::new(s).expect("a valid test entity id")
}

fn config(policy: &str, with_back_door: bool) -> PluginConfig {
    let back = if with_back_door {
        "  - {entity: binary_sensor.back_door}\n"
    } else {
        ""
    };
    PluginConfig {
        path: "alarm.yaml".into(),
        text: format!(
            "modes:\n  away: {{exit_delay_secs: 60, entry_delay_secs: 60}}\n  home: {{}}\n\
             trigger_mins: 30\nopen_sensors: {policy}\nsensors:\n  \
             - {{entity: {FRONT}, tamper: binary_sensor.front_door_tamper}}\n{back}"
        ),
        redact: vec![],
    }
}

/// A running plugin on a backend.
struct Rig {
    backend: Arc<FakeBackend>,
    plugin: Arc<Alarm>,
    ctx: Ctx,
    cancel: Cancel,
    task: Option<JoinHandle<Result<(), PluginError>>>,
}

/// Cancels a context; the dev-dependencies don't name the token type, so this hides it.
type Cancel = Box<dyn Fn() + Send>;

fn ctx_for(backend: &Arc<FakeBackend>) -> (Ctx, Cancel) {
    // Only the token is wanted from `fake_ctx`; the context is built on the shared backend.
    let (_ctx, _backend, token) = fake_ctx("alarm");
    let ctx = Ctx::new("alarm", backend.clone(), test_http_client(), token.clone());
    (ctx, Box::new(move || token.cancel()))
}

/// Sets a state and keeps the entity's attributes, such as its friendly name.
fn set(backend: &FakeBackend, entity: &str, state: &str) {
    let attrs = backend
        .states
        .lock()
        .expect("lock")
        .get(entity)
        .map(|s| s.attributes.clone())
        .unwrap_or_default();
    backend.set_state(&id(entity), state, attrs);
}

/// A backend whose front door (and back door, if asked) is closed.
fn house(with_back_door: bool) -> Arc<FakeBackend> {
    let backend = Arc::new(FakeBackend::new());
    let mut attrs = Attributes::new();
    attrs.insert("friendly_name".into(), json!("Front door"));
    backend.set_state(&id(FRONT), "off", attrs);
    set(&backend, "binary_sensor.front_door_tamper", "off");
    if with_back_door {
        set(&backend, BACK, "off");
    }
    backend
}

impl Rig {
    /// A new plugin: `setup`, then `run` in a task.
    async fn boot(backend: &Arc<FakeBackend>, policy: &str, with_back_door: bool) -> Rig {
        let (ctx, cancel) = ctx_for(backend);
        let mut plugin = Alarm::default();
        plugin
            .setup(&ctx, &config(policy, with_back_door))
            .await
            .expect("setup");
        let mut rig = Rig {
            backend: backend.clone(),
            plugin: Arc::new(plugin),
            ctx,
            cancel,
            task: None,
        };
        rig.spawn();
        settle().await;
        rig
    }

    fn spawn(&mut self) {
        let plugin = self.plugin.clone();
        let ctx = self.ctx.clone();
        self.task = Some(tokio::spawn(async move { plugin.run(ctx).await }));
    }

    /// Stops `run`, as the supervisor does on shutdown.
    async fn stop(&mut self) {
        (self.cancel)();
        if let Some(task) = self.task.take() {
            task.await.expect("run joins").expect("run returns Ok");
        }
    }

    /// Starts `run` again on the same plugin, with a new context.
    async fn rerun(&mut self) {
        let (ctx, cancel) = ctx_for(&self.backend);
        self.ctx = ctx;
        self.cancel = cancel;
        self.spawn();
        settle().await;
    }

    async fn call(
        &self,
        domain: &str,
        name: &str,
        target: &str,
        data: Value,
    ) -> Result<Value, PluginError> {
        self.plugin
            .call(
                &self.ctx,
                ActionCall {
                    domain: domain.into(),
                    name: name.into(),
                    target: vec![id(target)],
                    data,
                },
            )
            .await
    }

    async fn panel(&self, name: &str, data: Value) -> Result<Value, PluginError> {
        self.call("alarm_control_panel", name, PANEL, data).await
    }

    fn state(&self, entity: &str) -> String {
        self.ctx
            .state(entity)
            .expect("entity has a state")
            .state
            .clone()
    }

    fn attr(&self, name: &str) -> Value {
        self.ctx
            .state(PANEL)
            .expect("the panel has a state")
            .attributes[name]
            .clone()
    }

    fn published(&self) -> usize {
        self.backend.published.lock().expect("lock").len()
    }
}

/// Lets spawned tasks run until they wait again.
async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

/// Moves the fake wall clock and tokio's paused clock together.
async fn advance(backend: &FakeBackend, secs: u64) {
    let now = lar_plugin_api::CtxBackend::now(backend);
    backend.set_now(now + SignedDuration::from_secs(secs as i64));
    tokio::time::advance(Duration::from_secs(secs)).await;
    settle().await;
}

fn saved_machine(backend: &FakeBackend) -> Machine {
    let kv = backend.kv.lock().expect("lock");
    serde_json::from_slice(kv.get("machine").expect("machine saved")).expect("machine parses")
}

#[tokio::test(start_paused = true)]
async fn setup_declares_and_run_publishes_first() {
    let backend = house(false);
    let (ctx, _cancel) = ctx_for(&backend);
    let mut plugin = Alarm::default();
    let setup = plugin
        .setup(&ctx, &config("bypass", false))
        .await
        .expect("setup");
    let ids: Vec<&str> = setup.entities.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, vec![PANEL, SWITCH]);
    assert_eq!(setup.actions.len(), 7);
    assert!(
        backend.published.lock().expect("lock").is_empty(),
        "setup must not publish"
    );

    let rig = Rig::boot(&backend, "bypass", false).await;
    let published = backend.published.lock().expect("lock").clone();
    assert_eq!(published[0].0.as_str(), PANEL);
    assert_eq!(published[0].1, "disarmed");
    assert_eq!(published[1].0.as_str(), SWITCH);
    assert_eq!(published[1].1, "on");
    for key in [
        "mode",
        "modes",
        "until",
        "changed_by",
        "triggered_by",
        "triggered_by_name",
        "open_sensors",
        "bypassed",
        "unavailable_sensors",
        "last_arm_failure",
        "last_arm_failure_at",
        "last_event",
        "last_event_at",
        "open_sensor_policy",
        "auto_arm_switch",
        "code_arm_required",
        "code_format",
        "supported_features",
    ] {
        assert!(published[0].2.contains_key(key), "missing attribute {key}");
    }
    assert_eq!(rig.attr("supported_features"), json!(11));
    assert_eq!(rig.attr("auto_arm_switch"), json!(SWITCH));
}

#[tokio::test(start_paused = true)]
async fn arm_away_runs_the_exit_delay() {
    let backend = house(false);
    let rig = Rig::boot(&backend, "bypass", false).await;
    let reply = rig
        .panel("alarm_arm_away", json!({"changed_by": "web UI"}))
        .await
        .expect("arm");
    assert_eq!(reply["state"], "arming");
    assert!(reply["until"].is_string());
    assert_eq!(rig.state(PANEL), "arming");
    assert_eq!(saved_machine(&backend).state(), "arming");
    advance(&backend, 59).await;
    assert_eq!(rig.state(PANEL), "arming");
    advance(&backend, 1).await;
    assert_eq!(rig.state(PANEL), "armed_away");
    assert_eq!(saved_machine(&backend).state(), "armed_away");
    assert_eq!(rig.attr("changed_by"), json!("web UI"));
}

#[tokio::test(start_paused = true)]
async fn an_opened_door_goes_pending_then_triggered_then_back() {
    let backend = house(false);
    let rig = Rig::boot(&backend, "bypass", false).await;
    rig.panel("alarm_arm_away", json!({})).await.expect("arm");
    advance(&backend, 60).await;
    assert_eq!(rig.state(PANEL), "armed_away");

    set(&backend, FRONT, "on");
    settle().await;
    assert_eq!(rig.state(PANEL), "pending");
    advance(&backend, 60).await;
    assert_eq!(rig.state(PANEL), "triggered");
    assert_eq!(rig.attr("triggered_by"), json!(FRONT));
    advance(&backend, 30 * 60).await;
    // The door is still open, so it is bypassed after the trigger time (D101).
    assert_eq!(rig.state(PANEL), "armed_away");
    assert_eq!(rig.attr("bypassed"), json!(["Front door"]));
}

#[tokio::test(start_paused = true)]
async fn a_refused_arm_is_bad_data_and_records_the_failure() {
    let backend = house(false);
    set(&backend, FRONT, "on");
    let rig = Rig::boot(&backend, "refuse", false).await;
    // Home mode has no exit delay, so the open door is checked at once.
    let err = rig
        .panel("alarm_arm_home", json!({}))
        .await
        .expect_err("refused");
    match err {
        PluginError::BadData(reason) => assert!(reason.contains("Front door"), "{reason}"),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(rig.state(PANEL), "disarmed");
    // The machine changed (the failure was recorded), so it was saved and published.
    assert!(rig.attr("last_arm_failure").is_string());
    assert!(saved_machine(&backend).last_arm_failure.is_some());
    // `force` overrides the policy.
    rig.panel("alarm_arm_home", json!({"force": true}))
        .await
        .expect("forced");
    assert_eq!(rig.state(PANEL), "armed_home");
}

#[tokio::test(start_paused = true)]
async fn bad_action_data_is_refused_and_code_is_ignored() {
    let backend = house(false);
    let rig = Rig::boot(&backend, "bypass", false).await;
    let before = rig.published();
    let long = "x".repeat(65);
    for data in [
        json!({"force": "yes"}),
        json!({"changed_by": long}),
        json!({"changed_by": 5}),
        json!("text"),
    ] {
        let err = rig
            .panel("alarm_arm_home", data)
            .await
            .expect_err("bad data");
        assert!(matches!(err, PluginError::BadData(_)), "{err:?}");
    }
    assert_eq!(rig.state(PANEL), "disarmed");
    assert_eq!(rig.published(), before);
    rig.panel("alarm_arm_home", json!({"code": "1234"}))
        .await
        .expect("code ignored");
    assert_eq!(rig.state(PANEL), "armed_home");
    // A wrong target and an unknown action are refused too.
    let wrong = rig
        .call("alarm_control_panel", "alarm_disarm", SWITCH, json!({}))
        .await;
    assert!(matches!(wrong, Err(PluginError::BadData(_))));
    let night = rig.panel("alarm_arm_night", json!({})).await;
    assert!(matches!(night, Err(PluginError::BadData(m)) if m.contains("night")));
    let unknown = rig
        .call("alarm_control_panel", "alarm_explode", PANEL, json!({}))
        .await;
    assert!(matches!(unknown, Err(PluginError::UnknownAction(_))));
}

#[tokio::test(start_paused = true)]
async fn a_restart_in_the_exit_delay_keeps_the_deadline() {
    let backend = house(false);
    let mut rig = Rig::boot(&backend, "bypass", false).await;
    rig.panel("alarm_arm_away", json!({})).await.expect("arm");
    let until = rig.attr("until");
    rig.stop().await;
    advance(&backend, 30).await;

    let rig = Rig::boot(&backend, "bypass", false).await;
    assert_eq!(rig.state(PANEL), "arming");
    assert_eq!(rig.attr("until"), until);
    advance(&backend, 30).await;
    assert_eq!(rig.state(PANEL), "armed_away");
}

/// Arms away, opens the door, stops the plugin, waits `overdue` seconds past the end of the entry
/// delay, then starts a new plugin.
async fn restart_after_entry_delay(overdue: u64) -> Rig {
    let backend = house(false);
    let mut rig = Rig::boot(&backend, "bypass", false).await;
    rig.panel("alarm_arm_away", json!({})).await.expect("arm");
    advance(&backend, 60).await;
    set(&backend, FRONT, "on");
    settle().await;
    assert_eq!(rig.state(PANEL), "pending");
    rig.stop().await;
    advance(&backend, 60 + overdue).await;
    Rig::boot(&backend, "bypass", false).await
}

#[tokio::test(start_paused = true)]
async fn a_restart_after_the_entry_delay_triggers_or_records_a_missed_entry() {
    let rig = restart_after_entry_delay(10 * 60).await;
    assert_eq!(rig.state(PANEL), "triggered");
    assert_eq!(rig.attr("triggered_by"), json!(FRONT));

    let rig = restart_after_entry_delay(40 * 60).await;
    assert_eq!(rig.state(PANEL), "armed_away");
    assert_eq!(rig.attr("last_event"), json!("missed_entry"));
}

#[tokio::test(start_paused = true)]
async fn a_door_that_opened_between_two_runs_is_seen() {
    let backend = house(false);
    let mut rig = Rig::boot(&backend, "bypass", false).await;
    rig.panel("alarm_arm_away", json!({})).await.expect("arm");
    advance(&backend, 60).await;
    rig.stop().await;
    set(&backend, FRONT, "on");
    rig.rerun().await;
    assert_eq!(rig.state(PANEL), "pending");
}

#[tokio::test(start_paused = true)]
async fn a_lagged_receiver_still_sees_the_door() {
    let backend = house(false);
    let rig = Rig::boot(&backend, "bypass", false).await;
    rig.panel("alarm_arm_away", json!({})).await.expect("arm");
    advance(&backend, 60).await;
    // No await between these sends, so `run` reads none of them: the receiver overflows.
    set(&backend, FRONT, "on");
    for i in 0..1100 {
        set(&backend, "sensor.noise", if i % 2 == 0 { "a" } else { "b" });
    }
    settle().await;
    assert_eq!(rig.state(PANEL), "pending");
}

#[tokio::test(start_paused = true)]
async fn a_missing_door_degrades_health() {
    let backend = house(false);
    let rig = Rig::boot(&backend, "bypass", true).await;
    let health = backend.health.lock().expect("lock").last().cloned();
    match health {
        Some(Health::Degraded(why)) => assert!(why.contains(BACK), "{why}"),
        other => panic!("unexpected health {other:?}"),
    }
    assert_eq!(rig.attr("unavailable_sensors"), json!([BACK]));
    // The door appears: health recovers.
    set(&backend, BACK, "off");
    settle().await;
    assert_eq!(
        backend.health.lock().expect("lock").last(),
        Some(&Health::Ok)
    );
}

#[tokio::test(start_paused = true)]
async fn its_own_events_do_not_loop_back() {
    let backend = house(false);
    let rig = Rig::boot(&backend, "bypass", false).await;
    let after_start = rig.published();
    assert_eq!(after_start, 2);
    advance(&backend, 5).await;
    assert_eq!(rig.published(), after_start);
    rig.call("switch", "turn_off", SWITCH, json!({}))
        .await
        .expect("turn off");
    settle().await;
    assert_eq!(rig.published(), after_start + 1);
    rig.panel("alarm_arm_home", json!({})).await.expect("arm");
    settle().await;
    assert_eq!(rig.published(), after_start + 2);
}

#[tokio::test(start_paused = true)]
async fn the_auto_arm_switch_is_stored_and_idempotent() {
    let backend = house(false);
    let mut rig = Rig::boot(&backend, "bypass", false).await;
    let reply = rig
        .call("switch", "turn_off", SWITCH, json!({}))
        .await
        .expect("off");
    assert_eq!(reply, json!({"state": "off"}));
    assert_eq!(rig.state(SWITCH), "off");
    assert_eq!(
        backend.kv.lock().expect("lock").get("auto_arm"),
        Some(&b"false".to_vec())
    );

    let count = rig.published();
    rig.call("switch", "turn_off", SWITCH, json!({}))
        .await
        .expect("off again");
    assert_eq!(rig.published(), count);

    let wrong = rig.call("switch", "turn_on", PANEL, json!({})).await;
    assert!(matches!(wrong, Err(PluginError::BadData(_))));

    rig.stop().await;
    let rig = Rig::boot(&backend, "bypass", false).await;
    assert_eq!(rig.state(SWITCH), "off");
    let reply = rig
        .call("switch", "turn_on", SWITCH, json!({}))
        .await
        .expect("on");
    assert_eq!(reply, json!({"state": "on"}));
    assert_eq!(rig.state(SWITCH), "on");
}

#[tokio::test(start_paused = true)]
async fn cancellation_stops_run_within_a_second() {
    let backend = house(false);
    let mut rig = Rig::boot(&backend, "bypass", false).await;
    rig.panel("alarm_arm_away", json!({})).await.expect("arm");
    (rig.cancel)();
    let task = rig.task.take().expect("a running task");
    let joined = tokio::time::timeout(Duration::from_secs(1), task).await;
    assert!(
        joined
            .expect("run stops within 1 s")
            .expect("joins")
            .is_ok()
    );
}
