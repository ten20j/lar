//! Runner and script tests (card R): paused tokio time, `FakeClock`, a recording dispatcher,
//! `MemoryKv`. Only call steps are used, so these do not depend on the other step cards.
//! Timer-loop cases live in `tests/trigger_time.rs`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp};
use lar_automation::{RunError, Runner, RunnerDeps};
use lar_config::{Automation, Common, Condition, Field, Mode, Script, Step, StepKind, Trigger};
use lar_core::{
    ActionDispatcher, Bus, Clock, DispatchError, FakeClock, Kv, MemoryKv, StateMachine,
};
use lar_plugin_api::{ActionCall, Attributes, EntityId, Event, Redactor, RunOutcome, StepResult};
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast};
use tokio_util::sync::CancellationToken;

const CATCH_UP: Duration = Duration::from_secs(30 * 60);
const HOUR: Duration = Duration::from_secs(3600);
const MAX_SLEEP: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
struct FakeDispatcher {
    calls: Mutex<Vec<ActionCall>>,
    fail_on: Mutex<Option<String>>,
    gate: Option<Arc<Notify>>,
}

impl FakeDispatcher {
    fn names(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|c| format!("{}.{}", c.domain, c.name))
            .collect()
    }
    fn calls(&self) -> Vec<ActionCall> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl ActionDispatcher for FakeDispatcher {
    async fn call(&self, call: ActionCall) -> Result<Value, DispatchError> {
        let key = format!("{}.{}", call.domain, call.name);
        self.calls.lock().unwrap().push(call);
        if let Some(g) = &self.gate {
            g.notified().await;
        }
        if self.fail_on.lock().unwrap().as_deref() == Some(&key) {
            return Err(DispatchError::UnknownAction(key));
        }
        Ok(Value::Null)
    }
}

fn base() -> Timestamp {
    "2026-11-07T20:00:00Z".parse().unwrap() // 12:00 in Los Angeles
}

fn step(action: &str, data: Value) -> Step {
    Step {
        alias: None,
        enabled: true,
        continue_on_error: false,
        kind: StepKind::Call {
            action: action.into(),
            target: vec!["light.porch".into()],
            data: data.as_object().cloned().unwrap_or_default(),
            response_variable: None,
        },
    }
}

fn common() -> Common {
    Common {
        id: None,
        enabled: true,
    }
}

fn automation(id: &str, at: &str, actions: Vec<Step>) -> Automation {
    Automation {
        id: id.into(),
        alias: None,
        description: None,
        triggers: vec![Trigger::Time {
            at: vec![at.into()],
            weekday: vec![],
            common: common(),
        }],
        conditions: vec![],
        actions,
        mode: Mode::Single,
        max: None,
    }
}

/// An automation fired by every change of `sensor.x`.
fn on_sensor(id: &str, mode: Mode, max: Option<u32>, actions: Vec<Step>) -> Automation {
    let mut a = automation(id, "13:00", actions);
    a.triggers = vec![Trigger::State {
        entity_id: vec!["sensor.x".into()],
        attribute: None,
        from: None,
        to: None,
        not_from: vec![],
        not_to: vec![],
        for_: None,
        common: common(),
    }];
    a.mode = mode;
    a.max = max;
    a
}

fn script(id: &str, sequence: Vec<Step>) -> Script {
    Script {
        id: id.into(),
        alias: None,
        description: None,
        fields: BTreeMap::new(),
        sequence,
        mode: Mode::Single,
        max: None,
    }
}

fn simple(id: &str) -> Automation {
    automation(
        id,
        "13:00",
        vec![step("light.turn_on", serde_json::json!({}))],
    )
}

struct Rig {
    clock: Arc<FakeClock>,
    disp: Arc<FakeDispatcher>,
    kv: Arc<MemoryKv>,
    bus: Bus,
    sm: Arc<StateMachine>,
    rx: broadcast::Receiver<Event>,
    cancel: CancellationToken,
    runner: Arc<Runner>,
}

impl Rig {
    async fn new(autos: Vec<Automation>, scripts: Vec<Script>, disp: FakeDispatcher) -> Rig {
        let clock = FakeClock::new(base());
        let bus = Bus::new();
        let rx = bus.subscribe();
        let sm = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
        let disp = Arc::new(disp);
        let kv = Arc::new(MemoryKv::default());
        let (runner, cancel) = Self::start(&clock, &bus, &sm, &disp, &kv, autos, scripts).await;
        Rig {
            clock,
            disp,
            kv,
            bus,
            sm,
            rx,
            cancel,
            runner,
        }
    }

    async fn start(
        clock: &Arc<FakeClock>,
        bus: &Bus,
        sm: &Arc<StateMachine>,
        disp: &Arc<FakeDispatcher>,
        kv: &Arc<MemoryKv>,
        autos: Vec<Automation>,
        scripts: Vec<Script>,
    ) -> (Arc<Runner>, CancellationToken) {
        let cancel = CancellationToken::new();
        let runner = Runner::start(
            autos,
            scripts,
            RunnerDeps {
                clock: clock.clone(),
                tz: jiff::tz::TimeZone::get("America/Los_Angeles").unwrap(),
                states: sm.clone(),
                bus: bus.clone(),
                dispatcher: disp.clone(),
                kv: kv.clone(),
                location: None,
                catch_up: CATCH_UP,
                redact: Redactor::default(),
                cancel: cancel.clone(),
            },
        )
        .await
        .unwrap();
        (runner, cancel)
    }

    /// Starts a fresh runner on the same clock, storage, states and dispatcher (a restart).
    async fn restart(&mut self, autos: Vec<Automation>, scripts: Vec<Script>) {
        let (r, c) = Self::start(
            &self.clock,
            &self.bus,
            &self.sm,
            &self.disp,
            &self.kv,
            autos,
            scripts,
        )
        .await;
        self.runner = r;
        self.cancel = c;
    }

    async fn set_sensor(&self, v: &str) {
        self.sm
            .set(&EntityId::new("sensor.x").unwrap(), v, Attributes::new())
            .unwrap();
        settle().await;
    }

    fn events(&mut self) -> Vec<Event> {
        let mut v = Vec::new();
        while let Ok(e) = self.rx.try_recv() {
            v.push(e);
        }
        v
    }

    /// Outcomes of every `AutomationRan` event so far.
    fn outcomes(&mut self) -> Vec<RunOutcome> {
        self.events()
            .into_iter()
            .filter_map(|e| match e {
                Event::AutomationRan { record } => Some(record.outcome.clone()),
                _ => None,
            })
            .collect()
    }
}

fn gated() -> (FakeDispatcher, Arc<Notify>) {
    let gate = Arc::new(Notify::new());
    (
        FakeDispatcher {
            gate: Some(gate.clone()),
            ..Default::default()
        },
        gate,
    )
}

/// Lets spawned tasks run.
async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

async fn advance(d: Duration) {
    tokio::time::sleep(d).await;
    settle().await;
}

#[tokio::test(start_paused = true)]
async fn timer_fires_a_run_with_the_trigger_summary() {
    let mut r = Rig::new(vec![simple("a")], vec![], FakeDispatcher::default()).await;
    let first: Timestamp = "2026-11-07T21:00:00Z".parse().unwrap();
    assert_eq!(r.runner.automations()[0].next_fire, Some(first));
    advance(HOUR - Duration::from_secs(1)).await;
    assert!(r.disp.names().is_empty());
    advance(Duration::from_secs(2)).await;
    assert_eq!(r.disp.names(), ["light.turn_on"]);
    let evs = r.events();
    let [Event::AutomationRan { record }] = evs.as_slice() else {
        panic!("unexpected events {evs:?}");
    };
    assert_eq!(record.trigger, "time 13:00:00");
    assert_eq!(record.scheduled, Some(first));
    assert_eq!(record.outcome, RunOutcome::Ok);
    assert_eq!(record.steps.len(), 1);
    assert_eq!(record.steps[0].path, "actions/0");
    assert_eq!(record.steps[0].result, StepResult::Ok);
    let info = &r.runner.automations()[0];
    assert_eq!(info.running, 0);
    assert_eq!(info.last_run.as_ref().unwrap().outcome, RunOutcome::Ok);
    // The next fire is a day later.
    assert_eq!(
        info.next_fire,
        Some("2026-11-08T21:00:00Z".parse().unwrap())
    );
}

#[tokio::test(start_paused = true)]
async fn missed_beyond_catch_up_does_not_dispatch() {
    let mut r = Rig::new(vec![simple("a")], vec![], FakeDispatcher::default()).await;
    r.clock.jump(SignedDuration::from_hours(3));
    advance(MAX_SLEEP + Duration::from_secs(1)).await;
    assert!(r.disp.names().is_empty());
    let outcomes = r.outcomes();
    match outcomes.as_slice() {
        [RunOutcome::Missed(m)] => {
            assert!(m.starts_with("due at 13:00:00, 2h"), "{m}");
            assert!(m.ends_with("late"), "{m}");
        }
        other => panic!("unexpected outcomes {other:?}"),
    }
    assert!(outcomes[0].is_failure());
    // Wall clock is ~15:05 now; the next 13:00 is about 22 h away.
    advance(21 * HOUR).await;
    assert!(r.disp.names().is_empty());
    advance(2 * HOUR).await;
    assert_eq!(r.disp.names().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn late_within_catch_up_still_runs() {
    let mut r = Rig::new(vec![simple("a")], vec![], FakeDispatcher::default()).await;
    r.clock.jump(SignedDuration::from_secs(60 * 70)); // 13:10
    advance(MAX_SLEEP + Duration::from_secs(1)).await;
    assert_eq!(r.disp.names().len(), 1);
    assert_eq!(r.outcomes(), [RunOutcome::Ok]);
}

/// Runs the 13:00 fire, stops the runner, moves the clock to `later` after the next 13:00 and
/// restarts on the same storage.
async fn restart_after_downtime(late_by: Duration) -> Rig {
    let mut r = Rig::new(vec![simple("a")], vec![], FakeDispatcher::default()).await;
    advance(HOUR + Duration::from_secs(5)).await;
    assert_eq!(r.disp.names().len(), 1);
    r.runner.shutdown().await;
    let target: Timestamp = "2026-11-08T21:00:00Z".parse().unwrap();
    let target = target + SignedDuration::try_from(late_by).unwrap();
    let jump = target.duration_since(r.clock.now());
    r.clock.jump(jump);
    let _ = r.events();
    r.restart(vec![simple("a")], vec![]).await;
    settle().await;
    r
}

#[tokio::test(start_paused = true)]
async fn catch_up_across_restart_runs_when_20_minutes_late() {
    let mut r = restart_after_downtime(Duration::from_secs(20 * 60)).await;
    assert_eq!(r.disp.names().len(), 2, "one late run");
    assert_eq!(r.outcomes(), [RunOutcome::Ok]);
    // And only once.
    advance(HOUR).await;
    assert_eq!(r.disp.names().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn catch_up_across_restart_is_missed_when_40_minutes_late() {
    let mut r = restart_after_downtime(Duration::from_secs(40 * 60)).await;
    assert_eq!(r.disp.names().len(), 1);
    assert!(matches!(r.outcomes().as_slice(), [RunOutcome::Missed(_)]));
    // The missed deadline is recorded, so another restart does not replay it.
    r.runner.shutdown().await;
    r.restart(vec![simple("a")], vec![]).await;
    settle().await;
    assert!(r.outcomes().is_empty());
    let stored = r.kv.get("lar/last_fire/a").await.unwrap().unwrap();
    assert_eq!(
        std::str::from_utf8(&stored).unwrap(),
        "2026-11-08T21:00:00Z"
    );
}

#[tokio::test(start_paused = true)]
async fn conditions_false_records_and_does_not_run() {
    let mut a = simple("a");
    a.conditions = vec![Condition::Template {
        value_template: "{{ false }}".into(),
        enabled: true,
    }];
    let mut r = Rig::new(vec![a], vec![], FakeDispatcher::default()).await;
    advance(HOUR + Duration::from_secs(5)).await;
    assert!(r.disp.names().is_empty());
    assert_eq!(r.outcomes(), [RunOutcome::ConditionsFalse]);
    // run_now skips conditions.
    let rec = r.runner.run_now("a").await.unwrap();
    assert_eq!(rec.outcome, RunOutcome::Ok);
}

#[tokio::test(start_paused = true)]
async fn single_mode_skips_overlapping_trigger_without_a_record() {
    let (disp, gate) = gated();
    let a = on_sensor(
        "a",
        Mode::Single,
        None,
        vec![step("light.turn_on", json!({}))],
    );
    let mut r = Rig::new(vec![a], vec![], disp).await;
    r.set_sensor("1").await;
    r.set_sensor("2").await;
    assert_eq!(r.disp.names().len(), 1);
    assert_eq!(r.runner.automations()[0].running, 1);
    gate.notify_one();
    settle().await;
    assert_eq!(
        r.outcomes(),
        [RunOutcome::Ok],
        "the skipped one has no record"
    );
    r.set_sensor("3").await;
    assert_eq!(r.disp.names().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn restart_mode_cancels_the_running_run() {
    let (disp, gate) = gated();
    let a = on_sensor(
        "a",
        Mode::Restart,
        None,
        vec![
            step("light.turn_on", json!({})),
            step("notify.ntfy", json!({})),
        ],
    );
    let mut r = Rig::new(vec![a], vec![], disp).await;
    r.set_sensor("1").await;
    r.set_sensor("2").await;
    assert_eq!(r.disp.names(), ["light.turn_on", "light.turn_on"]);
    gate.notify_one();
    gate.notify_one();
    settle().await;
    gate.notify_one();
    settle().await;
    let outcomes = r.outcomes();
    assert_eq!(outcomes.len(), 2, "{outcomes:?}");
    assert!(outcomes.contains(&RunOutcome::Cancelled("restarted".into())));
    assert!(outcomes.contains(&RunOutcome::Ok));
    assert_eq!(
        r.disp
            .names()
            .iter()
            .filter(|n| *n == "notify.ntfy")
            .count(),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn queued_mode_runs_in_order_and_drops_beyond_max() {
    let (disp, gate) = gated();
    // One running plus one waiting; the third trigger is dropped.
    let a = on_sensor(
        "a",
        Mode::Queued,
        Some(1),
        vec![step("light.turn_on", json!({}))],
    );
    let mut r = Rig::new(vec![a], vec![], disp).await;
    r.set_sensor("1").await;
    r.set_sensor("2").await;
    r.set_sensor("3").await;
    assert_eq!(r.disp.names().len(), 1, "second waits its turn");
    gate.notify_one();
    settle().await;
    assert_eq!(r.disp.names().len(), 2);
    gate.notify_one();
    settle().await;
    assert_eq!(r.disp.names().len(), 2, "the third was dropped");
    assert_eq!(r.outcomes(), [RunOutcome::Ok, RunOutcome::Ok]);
    assert_eq!(r.runner.automations()[0].running, 0);
}

#[tokio::test(start_paused = true)]
async fn parallel_mode_runs_side_by_side_up_to_max() {
    let (disp, gate) = gated();
    let a = on_sensor(
        "a",
        Mode::Parallel,
        Some(2),
        vec![step("light.turn_on", json!({}))],
    );
    let mut r = Rig::new(vec![a], vec![], disp).await;
    r.set_sensor("1").await;
    r.set_sensor("2").await;
    r.set_sensor("3").await;
    assert_eq!(r.disp.names().len(), 2, "two at once, the third is skipped");
    assert_eq!(r.runner.automations()[0].running, 2);
    gate.notify_one();
    gate.notify_one();
    settle().await;
    assert_eq!(r.outcomes(), [RunOutcome::Ok, RunOutcome::Ok]);
    assert_eq!(r.disp.names().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn run_now_while_running_is_already_running() {
    let (disp, gate) = gated();
    let r = Rig::new(vec![simple("a")], vec![], disp).await;
    let before = r.runner.automations()[0].next_fire;
    let runner = r.runner.clone();
    let manual = tokio::spawn(async move { runner.run_now("a").await });
    settle().await;
    assert_eq!(r.disp.names().len(), 1);
    assert!(matches!(
        r.runner.run_now("a").await,
        Err(RunError::AlreadyRunning(_))
    ));
    // The 13:00 timer fires while the manual run is still blocked: skipped.
    advance(HOUR + Duration::from_secs(5)).await;
    assert_eq!(r.disp.names().len(), 1);
    gate.notify_one();
    let rec = manual.await.unwrap().unwrap();
    assert_eq!(rec.trigger, "manual");
    assert_eq!(rec.scheduled, None);
    assert!(before.is_some());
    assert!(matches!(
        r.runner.run_now("zzz").await,
        Err(RunError::UnknownAutomation(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn templates_render_and_undefined_fails() {
    let good = automation(
        "good",
        "13:00",
        vec![step(
            "notify.ntfy",
            json!({
                "message": "{{ now() }} {{ trigger.platform }}",
                "nested": {"list": ["{{ trigger.platform }}", 7, true]},
            }),
        )],
    );
    let bad = automation(
        "bad",
        "13:00",
        vec![step("notify.ntfy", json!({"message": "{{ nope }}"}))],
    );
    let r = Rig::new(vec![good, bad], vec![], FakeDispatcher::default()).await;
    r.runner.run_now("good").await.unwrap();
    let calls = r.disp.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].data,
        json!({
            "message": "2026-11-07T12:00:00-08:00 manual",
            "nested": {"list": ["manual", 7, true]},
        })
    );
    let rec = r.runner.run_now("bad").await.unwrap();
    assert!(matches!(rec.outcome, RunOutcome::Failed(_)), "{rec:?}");
    assert_eq!(r.disp.calls().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn dispatcher_error_fails_the_run_and_stops_remaining_steps() {
    let a = automation(
        "a",
        "13:00",
        vec![
            step("light.turn_on", json!({})),
            step("notify.ntfy", json!({})),
        ],
    );
    let disp = FakeDispatcher::default();
    *disp.fail_on.lock().unwrap() = Some("light.turn_on".into());
    let mut r = Rig::new(vec![a], vec![], disp).await;
    let rec = r.runner.run_now("a").await.unwrap();
    assert!(
        matches!(&rec.outcome, RunOutcome::Failed(e) if e.contains("light.turn_on")),
        "{rec:?}"
    );
    assert_eq!(r.disp.names().len(), 1);
    assert!(matches!(r.outcomes().as_slice(), [RunOutcome::Failed(_)]));
}

// ---- scripts ----

fn call_script(id: &str, data: Value) -> Step {
    let mut s = step(&format!("script.{id}"), data);
    if let StepKind::Call { target, .. } = &mut s.kind {
        target.clear();
    }
    s
}

#[tokio::test(start_paused = true)]
async fn script_fields_required_defaults_and_passthrough() {
    let mut s = script(
        "s",
        vec![step(
            "notify.ntfy",
            json!({"m": "{{ msg }}/{{ prio }}/{{ extra }}"}),
        )],
    );
    s.fields.insert(
        "msg".into(),
        Field {
            description: None,
            required: true,
            default: None,
        },
    );
    s.fields.insert(
        "prio".into(),
        Field {
            description: None,
            required: false,
            default: Some(json!(3)),
        },
    );
    let r = Rig::new(vec![], vec![s], FakeDispatcher::default()).await;
    let missing = r.runner.run_script("s", Default::default()).await.unwrap();
    assert!(
        matches!(&missing.outcome, RunOutcome::Failed(e) if e.contains("msg")),
        "{missing:?}"
    );
    assert_eq!(missing.automation, "script.s");
    assert!(r.disp.calls().is_empty());
    let fields = json!({"msg": "hi", "extra": "x"})
        .as_object()
        .cloned()
        .unwrap();
    let rec = r.runner.run_script("s", fields).await.unwrap();
    assert_eq!(rec.outcome, RunOutcome::Ok, "{rec:?}");
    assert_eq!(r.disp.calls()[0].data, json!({"m": "hi/3/x"}));
    assert!(matches!(
        r.runner.run_script("nope", Default::default()).await,
        Err(RunError::UnknownScript(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn script_call_traces_under_the_callers_path() {
    let s = script("s", vec![step("notify.ntfy", json!({}))]);
    let a = automation(
        "a",
        "13:00",
        vec![
            call_script("s", json!({})),
            step("light.turn_on", json!({})),
        ],
    );
    let r = Rig::new(vec![a], vec![s], FakeDispatcher::default()).await;
    let rec = r.runner.run_now("a").await.unwrap();
    assert_eq!(rec.outcome, RunOutcome::Ok);
    let paths: Vec<_> = rec.steps.iter().map(|t| t.path.as_str()).collect();
    assert_eq!(
        paths,
        ["actions/0/script.s/sequence/0", "actions/0", "actions/1"]
    );
}

#[tokio::test(start_paused = true)]
#[ignore = "needs card XA's stop step; remove the ignore once it merges"]
async fn script_stop_lets_the_caller_continue() {
    let stop = Step {
        alias: None,
        enabled: true,
        continue_on_error: false,
        kind: StepKind::Stop {
            reason: "enough".into(),
            error: false,
        },
    };
    let s = script("s", vec![stop, step("notify.ntfy", json!({}))]);
    let a = automation(
        "a",
        "13:00",
        vec![
            call_script("s", json!({})),
            step("light.turn_on", json!({})),
        ],
    );
    let r = Rig::new(vec![a], vec![s], FakeDispatcher::default()).await;
    let rec = r.runner.run_now("a").await.unwrap();
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(r.disp.names(), ["light.turn_on"]);
}

#[tokio::test(start_paused = true)]
async fn script_failure_fails_the_caller_unless_continue_on_error() {
    let s = script("s", vec![step("light.turn_on", json!({}))]);
    let mut tolerant = call_script("s", json!({}));
    tolerant.continue_on_error = true;
    let a = automation(
        "tolerant",
        "13:00",
        vec![tolerant, step("notify.ntfy", json!({}))],
    );
    let b = automation(
        "strict",
        "13:00",
        vec![call_script("s", json!({})), step("notify.ntfy", json!({}))],
    );
    let disp = FakeDispatcher::default();
    *disp.fail_on.lock().unwrap() = Some("light.turn_on".into());
    let r = Rig::new(vec![a, b], vec![s], disp).await;
    let rec = r.runner.run_now("tolerant").await.unwrap();
    assert_eq!(rec.outcome, RunOutcome::Ok, "{rec:?}");
    assert!(matches!(
        rec.steps
            .iter()
            .find(|t| t.path == "actions/0")
            .unwrap()
            .result,
        StepResult::ErrorContinued(_)
    ));
    assert_eq!(r.disp.names(), ["light.turn_on", "notify.ntfy"]);
    let rec = r.runner.run_now("strict").await.unwrap();
    assert!(matches!(rec.outcome, RunOutcome::Failed(_)), "{rec:?}");
    assert_eq!(r.disp.names().len(), 3, "strict stopped after the script");
}

#[tokio::test(start_paused = true)]
async fn nesting_deeper_than_ten_fails() {
    // s0 -> s1 -> ... -> s11; s0 is depth 1, so s10 is the first one over the limit.
    let scripts: Vec<Script> = (0..12)
        .map(|i| {
            let body = if i == 11 {
                step("notify.ntfy", json!({}))
            } else {
                call_script(&format!("s{}", i + 1), json!({}))
            };
            script(&format!("s{i}"), vec![body])
        })
        .collect();
    let a = automation("a", "13:00", vec![call_script("s0", json!({}))]);
    let r = Rig::new(vec![a], scripts, FakeDispatcher::default()).await;
    let rec = r.runner.run_now("a").await.unwrap();
    assert!(
        matches!(&rec.outcome, RunOutcome::Failed(e) if e.contains("nested too deeply")),
        "{rec:?}"
    );
    assert!(r.disp.calls().is_empty());
    // Run on its own a script is depth 1, so s2 reaches s11 at exactly depth 10: allowed.
    let ok = r.runner.run_script("s2", Default::default()).await.unwrap();
    assert_eq!(ok.outcome, RunOutcome::Ok, "{ok:?}");
    let bad = r.runner.run_script("s1", Default::default()).await.unwrap();
    assert!(matches!(bad.outcome, RunOutcome::Failed(_)), "{bad:?}");
}

#[tokio::test(start_paused = true)]
async fn single_script_called_twice_at_once_skips_the_second() {
    let (disp, gate) = gated();
    let s = script("s", vec![step("notify.ntfy", json!({}))]);
    let a = automation("a", "13:00", vec![call_script("s", json!({}))]);
    let r = Rig::new(vec![a], vec![s], disp).await;
    let runner = r.runner.clone();
    let first = tokio::spawn(async move { runner.run_script("s", Default::default()).await });
    settle().await;
    assert_eq!(r.disp.names().len(), 1);
    // Standalone: refused. From an automation: HA's behaviour, a warning and carry on.
    assert!(matches!(
        r.runner.run_script("s", Default::default()).await,
        Err(RunError::AlreadyRunning(_))
    ));
    let rec = r.runner.run_now("a").await.unwrap();
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(r.disp.names().len(), 1, "the second call did nothing");
    gate.notify_one();
    assert_eq!(first.await.unwrap().unwrap().outcome, RunOutcome::Ok);
}

// ---- persistence, shutdown, validation ----

#[tokio::test(start_paused = true)]
async fn records_persist_and_come_back_after_a_restart() {
    let mut r = Rig::new(vec![simple("a")], vec![], FakeDispatcher::default()).await;
    for _ in 0..22 {
        r.runner.run_now("a").await.unwrap();
        advance(Duration::from_millis(5)).await;
    }
    let runs = r.runner.recent_runs("a").await;
    assert_eq!(runs.len(), 20, "newest 20 only");
    assert!(runs[0].started >= runs[19].started);
    r.runner.shutdown().await;
    r.restart(vec![simple("a")], vec![]).await;
    let back = r.runner.recent_runs("a").await;
    assert_eq!(back, runs);
    let info = &r.runner.automations()[0];
    assert_eq!(info.last_run.as_ref().unwrap().started, runs[0].started);
    assert!(r.runner.recent_runs("zzz").await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn shutdown_returns_within_five_seconds_even_with_a_stuck_run() {
    let (disp, _gate) = gated();
    let r = Rig::new(vec![simple("a")], vec![], disp).await;
    let runner = r.runner.clone();
    let _stuck = tokio::spawn(async move { runner.run_now("a").await });
    settle().await;
    let t0 = tokio::time::Instant::now();
    r.runner.shutdown().await;
    assert!(t0.elapsed() <= Duration::from_secs(5), "{:?}", t0.elapsed());
}

#[tokio::test(start_paused = true)]
async fn cancellation_stops_every_timer() {
    let r = Rig::new(
        vec![simple("a"), simple("b")],
        vec![],
        FakeDispatcher::default(),
    )
    .await;
    r.cancel.cancel();
    r.runner.shutdown().await;
    advance(48 * HOUR).await;
    assert!(r.disp.names().is_empty());
}

#[test]
fn validate_reports_every_problem_with_the_id() {
    let mut a = automation(
        "bad",
        "25:00",
        vec![
            step("nodot", json!({})),
            step("light.on", json!({"x": "{{ unclosed"})),
        ],
    );
    if let StepKind::Call { target, .. } = &mut a.actions[0].kind {
        *target = vec!["not an id".into()];
    }
    let errs = Runner::validate(&[a, simple("ok")], &[], None).unwrap_err();
    assert!(errs.len() >= 4, "{errs:?}");
    assert!(errs.iter().all(|e| e.starts_with("bad: ")), "{errs:?}");
    assert!(Runner::validate(&[simple("ok")], &[], None).is_ok());
}

#[test]
fn validate_reports_a_missing_script_and_duplicates() {
    let a = automation("a", "13:00", vec![call_script("ghost", json!({}))]);
    let inner = script("s", vec![call_script("also_ghost", json!({}))]);
    let errs = Runner::validate(&[a.clone(), a], &[inner.clone(), inner], None).unwrap_err();
    assert!(
        errs.iter()
            .any(|e| e.starts_with("a: ") && e.contains("ghost")),
        "{errs:?}"
    );
    assert!(
        errs.iter()
            .any(|e| e.starts_with("script.s: ") && e.contains("also_ghost")),
        "{errs:?}"
    );
    assert!(
        errs.iter().any(|e| e.contains("duplicate automation")),
        "{errs:?}"
    );
    assert!(
        errs.iter().any(|e| e.contains("duplicate script")),
        "{errs:?}"
    );
}
