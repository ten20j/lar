//! `lar alarm` against `lar_api::router` with `FakeHub`, on a real loopback port. Nothing here
//! touches a live hub, arms a real alarm or plays a sound.

use std::process::{Command, Stdio};
use std::sync::Arc;

use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, HubError, router, serve};
use lar_core::MemoryKv;
use lar_plugin_api::{ActionCall, EntityId, State};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "test-token-abc123";
const PANEL: &str = "alarm_control_panel.security";
const SWITCH: &str = "switch.security_auto_arm";

struct Env {
    dir: tempfile::TempDir,
    cancel: CancellationToken,
    hub: Arc<FakeHub>,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn state(id: &str, value: &str, attrs: Value) -> Arc<State> {
    let when: jiff::Timestamp = "2026-01-02T03:04:05Z".parse().unwrap();
    Arc::new(State {
        entity_id: EntityId::new(id).unwrap(),
        state: value.into(),
        attributes: attrs.as_object().unwrap().clone(),
        last_changed: when,
        last_updated: when,
    })
}

/// A panel in `arming` with one open, one bypassed and one unavailable door, and the switch on.
fn alarm_states() -> Vec<Arc<State>> {
    vec![
        state(
            PANEL,
            "arming",
            json!({
                "friendly_name": "Security",
                "mode": "away",
                "until": "2026-01-02T06:04:05Z",
                "open_sensors": ["Front door", "Garage door"],
                "bypassed": ["Patio door"],
                "unavailable_sensors": ["Back door"],
                "auto_arm_switch": SWITCH,
            }),
        ),
        state(SWITCH, "on", json!({"friendly_name": "Security auto-arm"})),
        state("sensor.office_temperature", "21.5", json!({})),
    ]
}

async fn env_with(states: Vec<Arc<State>>) -> Env {
    let hub = Arc::new(FakeHub::new());
    hub.set_states(states);
    let auth = Auth::new(Arc::new(MemoryKv::default()), TOKEN.into());
    let app = router(ApiState {
        hub: hub.clone(),
        auth,
    });
    let cancel = CancellationToken::new();
    let server = serve("127.0.0.1:0".parse().unwrap(), app, cancel.clone())
        .await
        .unwrap();
    let port = server.local_addr.port();
    tokio::spawn(server.wait());
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("lar.yaml"),
        format!("api:\n  listen: 127.0.0.1:{port}\n"),
    )
    .unwrap();
    std::fs::write(dir.path().join("api-token"), format!("{TOKEN}\n")).unwrap();
    Env { dir, cancel, hub }
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

async fn lar(env: &Env, args: &[&str]) -> Out {
    let mut all: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    all.push("--config".into());
    all.push(env.dir.path().to_str().unwrap().into());
    tokio::task::spawn_blocking(move || {
        let out = Command::new(env!("CARGO_BIN_EXE_lar"))
            .args(&all)
            .env_remove("LAR_CONFIG")
            // The times shown are in the machine's zone, so pin it.
            .env("TZ", "America/Los_Angeles")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        Out {
            code: out.status.code().unwrap(),
            stdout: String::from_utf8(out.stdout).unwrap(),
            stderr: String::from_utf8(out.stderr).unwrap(),
        }
    })
    .await
    .unwrap()
}

fn only_call(env: &Env) -> ActionCall {
    let calls = env.hub.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    calls.into_iter().next().unwrap()
}

#[tokio::test]
async fn status_lists_state_mode_until_doors_and_auto_arm() {
    let env = env_with(alarm_states()).await;
    for args in [&["alarm"][..], &["alarm", "status"]] {
        let out = lar(&env, args).await;
        assert_eq!(out.code, 0, "{}", out.stderr);
        let lines: Vec<&str> = out.stdout.lines().collect();
        // 06:04:05 UTC on 2 January is 22:04:05 on 1 January in Los Angeles.
        assert_eq!(
            lines,
            [
                "State: arming",
                "Mode: away",
                "Until: 2026-01-01 22:04:05",
                "Open: Front door",
                "Open: Garage door",
                "Bypassed: Patio door",
                "Unavailable: Back door",
                "Auto-arm: on",
            ],
            "{}",
            out.stdout
        );
    }
    assert!(env.hub.calls().is_empty());
}

#[tokio::test]
async fn arm_sends_force_and_changed_by_and_bad_mode_is_usage() {
    let env = env_with(alarm_states()).await;
    env.hub.script_call(
        "alarm_control_panel",
        "alarm_arm_away",
        Ok(json!({"state": "arming", "until": null, "bypassed": ["Garage door"]})),
    );
    let out = lar(&env, &["alarm", "arm", "away", "--force"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout, "State: arming\nBypassed: Garage door\n");
    let call = only_call(&env);
    assert_eq!(call.name, "alarm_arm_away");
    assert_eq!(call.domain, "alarm_control_panel");
    assert_eq!(call.target[0].as_str(), PANEL);
    assert_eq!(call.data["force"], json!(true));
    assert_eq!(call.data["changed_by"], "lar CLI");

    let out = lar(&env, &["alarm", "arm", "sideways"]).await;
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(env.hub.calls().len(), 1);
}

#[tokio::test]
async fn arm_without_force_sends_false() {
    let env = env_with(alarm_states()).await;
    let out = lar(&env, &["alarm", "arm", "night"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let call = only_call(&env);
    assert_eq!(call.name, "alarm_arm_night");
    assert_eq!(call.data["force"], json!(false));
}

#[tokio::test]
async fn a_refusal_exits_1_with_the_reason() {
    let env = env_with(alarm_states()).await;
    env.hub.script_call(
        "alarm_control_panel",
        "alarm_arm_home",
        Err(HubError::BadRequest("Front door is open".into())),
    );
    let out = lar(&env, &["alarm", "arm", "home"]).await;
    assert_eq!(out.code, 1, "{}", out.stderr);
    assert!(out.stderr.contains("Front door is open"), "{}", out.stderr);
}

#[tokio::test]
async fn trigger_needs_yes() {
    let env = env_with(alarm_states()).await;
    let out = lar(&env, &["alarm", "trigger"]).await;
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert!(out.stderr.contains("--yes"), "{}", out.stderr);
    assert!(env.hub.calls().is_empty());

    let out = lar(&env, &["alarm", "trigger", "--yes"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let call = only_call(&env);
    assert_eq!(call.name, "alarm_trigger");
    assert_eq!(call.data["changed_by"], "lar CLI");
}

#[tokio::test]
async fn disarm_calls_alarm_disarm() {
    let env = env_with(alarm_states()).await;
    env.hub.script_call(
        "alarm_control_panel",
        "alarm_disarm",
        Ok(json!({"state": "disarmed", "until": null, "bypassed": []})),
    );
    let out = lar(&env, &["alarm", "disarm"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout, "State: disarmed\n");
    let call = only_call(&env);
    assert_eq!(call.name, "alarm_disarm");
    assert_eq!(call.target[0].as_str(), PANEL);
    assert_eq!(call.data["changed_by"], "lar CLI");
}

#[tokio::test]
async fn auto_arm_aims_at_the_switch_and_rejects_other_words() {
    let env = env_with(alarm_states()).await;
    env.hub
        .script_call("switch", "turn_off", Ok(json!({"state": "off"})));
    let out = lar(&env, &["alarm", "auto-arm", "off"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout, "Auto-arm: off\n");
    let call = only_call(&env);
    assert_eq!(
        (call.domain.as_str(), call.name.as_str()),
        ("switch", "turn_off")
    );
    assert_eq!(call.target[0].as_str(), SWITCH);

    let out = lar(&env, &["alarm", "auto-arm", "maybe"]).await;
    assert_eq!(out.code, 2, "{}", out.stderr);
    assert_eq!(env.hub.calls().len(), 1);
}

#[tokio::test]
async fn no_panel_exits_1() {
    let env = env_with(vec![state("sensor.x", "1", json!({}))]).await;
    for args in [&["alarm"][..], &["alarm", "disarm"]] {
        let out = lar(&env, args).await;
        assert_eq!(out.code, 1, "{}", out.stderr);
        assert!(out.stderr.contains("No alarm configured"), "{}", out.stderr);
    }
    assert!(env.hub.calls().is_empty());
}

#[tokio::test]
async fn help_lists_alarm() {
    let env = env_with(vec![]).await;
    let out = lar(&env, &["--help"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout
            .lines()
            .any(|l| l.trim_start().starts_with("alarm ")),
        "{}",
        out.stdout
    );
}
