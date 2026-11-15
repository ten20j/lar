//! Start trigger tests (phase 7, card AT): paused tokio time, `FakeClock`, a recording dispatcher.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use lar_automation::{Runner, RunnerDeps};
use lar_config::{Automation, Common, Condition, Mode, Step, StepKind, Trigger};
use lar_core::{ActionDispatcher, Bus, DispatchError, FakeClock, MemoryKv, StateMachine};
use lar_plugin_api::{ActionCall, Attributes, EntityId, Redactor};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<ActionCall>>,
}

impl Recorder {
    /// The `tag` of every call so far, in order.
    fn tags(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.data["tag"].as_str().unwrap_or_default().to_string())
            .collect()
    }
}

#[async_trait]
impl ActionDispatcher for Recorder {
    async fn call(&self, call: ActionCall) -> Result<Value, DispatchError> {
        self.calls.lock().unwrap().push(call);
        Ok(Value::Null)
    }
}

struct Rig {
    sm: Arc<StateMachine>,
    rec: Arc<Recorder>,
    cancel: CancellationToken,
}

impl Rig {
    /// Sets `states` first (as restored states are), then starts the runner.
    async fn start(autos: Vec<Automation>, states: &[(&str, &str)]) -> Rig {
        let clock = FakeClock::new("2026-11-07T20:00:00Z".parse::<Timestamp>().unwrap());
        let bus = Bus::new();
        let sm = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
        for (id, v) in states {
            sm.set(&EntityId::new(*id).unwrap(), *v, Attributes::new())
                .unwrap();
        }
        let rec = Arc::new(Recorder::default());
        let cancel = CancellationToken::new();
        Runner::start(
            autos,
            vec![],
            RunnerDeps {
                clock,
                tz: jiff::tz::TimeZone::get("America/Los_Angeles").unwrap(),
                states: sm.clone(),
                bus,
                dispatcher: rec.clone(),
                kv: Arc::new(MemoryKv::default()),
                location: None,
                catch_up: Duration::from_secs(1800),
                redact: Redactor::default(),
                cancel: cancel.clone(),
            },
        )
        .await
        .unwrap();
        let r = Rig { sm, rec, cancel };
        settle().await;
        r
    }

    async fn set(&self, id: &str, v: &str) {
        self.sm
            .set(&EntityId::new(id).unwrap(), v, Attributes::new())
            .unwrap();
        settle().await;
    }
}

async fn settle() {
    for _ in 0..40 {
        tokio::task::yield_now().await;
    }
}

fn common() -> Common {
    Common {
        id: None,
        enabled: true,
    }
}

fn start() -> Trigger {
    Trigger::Start { common: common() }
}

fn state_trigger() -> Trigger {
    Trigger::State {
        entity_id: vec!["sensor.x".into()],
        attribute: None,
        from: None,
        to: None,
        not_from: vec![],
        not_to: vec![],
        for_: None,
        common: common(),
    }
}

/// An automation whose one step records `tag`, plus the trigger's platform and event.
fn auto(id: &str, triggers: Vec<Trigger>) -> Automation {
    Automation {
        id: id.into(),
        alias: None,
        description: None,
        triggers,
        conditions: vec![],
        actions: vec![Step {
            alias: None,
            enabled: true,
            continue_on_error: false,
            kind: StepKind::Call {
                action: "test.record".into(),
                target: vec![],
                data: json!({
                    "tag": format!("{id}:{{{{ trigger.platform }}}}:{{{{ trigger.event | default('-') }}}}"),
                })
                .as_object()
                .cloned()
                .unwrap_or_default(),
                response_variable: None,
            },
        }],
        mode: Mode::Parallel,
        max: Some(10),
    }
}

#[tokio::test(start_paused = true)]
async fn a_start_trigger_runs_once_with_platform_and_event_variables() {
    let r = Rig::start(vec![auto("a", vec![start()])], &[]).await;
    assert_eq!(r.rec.tags(), ["a:homeassistant:start"]);
    // Nothing fires it again.
    tokio::time::sleep(Duration::from_secs(3600)).await;
    settle().await;
    assert_eq!(r.rec.tags().len(), 1);
    r.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn the_condition_sees_a_state_restored_before_start() {
    let cond = |state: &str| Condition::State {
        entity_id: vec!["input.mode".into()],
        state: vec![state.into()],
        attribute: None,
        for_: None,
        enabled: true,
    };
    let mut yes = auto("yes", vec![start()]);
    yes.conditions = vec![cond("home")];
    let mut no = auto("no", vec![start()]);
    no.conditions = vec![cond("away")];
    let r = Rig::start(vec![yes, no], &[("input.mode", "home")]).await;
    assert_eq!(r.rec.tags(), ["yes:homeassistant:start"]);
    r.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn a_disabled_start_trigger_does_not_run() {
    let off = Trigger::Start {
        common: Common {
            id: None,
            enabled: false,
        },
    };
    let r = Rig::start(vec![auto("a", vec![off])], &[]).await;
    assert!(r.rec.tags().is_empty());
    r.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn two_automations_with_start_triggers_both_run_once() {
    let r = Rig::start(
        vec![auto("a", vec![start()]), auto("b", vec![start()])],
        &[],
    )
    .await;
    let mut tags = r.rec.tags();
    tags.sort();
    assert_eq!(tags, ["a:homeassistant:start", "b:homeassistant:start"]);
    r.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn a_start_and_a_state_trigger_run_the_start_then_each_change() {
    let r = Rig::start(vec![auto("a", vec![start(), state_trigger()])], &[]).await;
    assert_eq!(r.rec.tags(), ["a:homeassistant:start"]);
    r.set("sensor.x", "1").await;
    r.set("sensor.x", "2").await;
    assert_eq!(
        r.rec.tags(),
        ["a:homeassistant:start", "a:state:-", "a:state:-",]
    );
    r.cancel.cancel();
}
