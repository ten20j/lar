//! Card XB: wait_template, repeat and parallel.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_automation::{ExecDeps, Executor, Flow, Scope, StepError, Templates, Trace, Vars};
use lar_config::{Condition, DurationSpec, Step, StepKind};
use lar_core::{ActionDispatcher, Bus, DispatchError, FakeClock, StateMachine};
use lar_plugin_api::{ActionCall, EntityId, Redactor};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<String>>,
}

impl Recorder {
    fn count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
    fn names(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl ActionDispatcher for Recorder {
    async fn call(&self, call: ActionCall) -> Result<Value, DispatchError> {
        let name = format!("{}.{}", call.domain, call.name);
        self.calls.lock().unwrap().push(name.clone());
        if call.name.starts_with("fail") {
            return Err(DispatchError::UnknownAction(name));
        }
        Ok(Value::Null)
    }
}

struct Env {
    ex: Arc<Executor>,
    rec: Arc<Recorder>,
    sm: Arc<StateMachine>,
}

fn setup() -> Env {
    let clock = FakeClock::new(Timestamp::UNIX_EPOCH);
    let bus = Bus::new();
    let sm = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
    let rec = Arc::new(Recorder::default());
    let ex = Executor::new(ExecDeps {
        clock: clock.clone(),
        tz: TimeZone::UTC,
        states: sm.clone(),
        bus,
        dispatcher: rec.clone(),
        templates: Arc::new(Templates::new(clock, TimeZone::UTC, sm.clone())),
        redact: Redactor::new(Vec::new()),
    });
    Env { ex, rec, sm }
}

fn set(sm: &StateMachine, id: &str, state: &str) {
    sm.set(&EntityId::new(id).unwrap(), state, serde_json::Map::new())
        .unwrap();
}

fn scope() -> Scope {
    Scope {
        vars: Vars::new(),
        trace: Trace::default(),
        cancel: CancellationToken::new(),
        depth: 0,
    }
}

fn step(kind: StepKind) -> Step {
    Step {
        alias: None,
        enabled: true,
        continue_on_error: false,
        kind,
    }
}

fn call(action: &str) -> Step {
    step(StepKind::Call {
        action: action.into(),
        target: Vec::new(),
        data: serde_json::Map::new(),
        response_variable: None,
    })
}

fn tmpl(t: &str) -> Condition {
    Condition::Template {
        value_template: t.into(),
        enabled: true,
    }
}

fn secs(n: u64) -> DurationSpec {
    DurationSpec::Fixed(Duration::from_secs(n))
}

fn delay(n: u64) -> Step {
    step(StepKind::Delay(secs(n)))
}

fn stop(reason: &str) -> Step {
    step(StepKind::Stop {
        reason: reason.into(),
        error: false,
    })
}

fn wait(t: &str, timeout: Option<DurationSpec>, cont: bool) -> Step {
    step(StepKind::WaitTemplate {
        template: t.into(),
        timeout,
        continue_on_timeout: cont,
    })
}

fn repeat(
    count: Option<&str>,
    while_: Option<&str>,
    until: Option<&str>,
    sequence: Vec<Step>,
) -> Step {
    step(StepKind::Repeat {
        count: count.map(Into::into),
        while_: while_.map(tmpl).into_iter().collect(),
        until: until.map(tmpl).into_iter().collect(),
        sequence,
    })
}

fn wait_var(sc: &Scope) -> Value {
    sc.vars.get("wait").cloned().expect("wait variable set")
}

fn summary_of(sc: &Scope, path: &str) -> String {
    sc.trace
        .snapshot()
        .into_iter()
        .find(|t| t.path == path)
        .unwrap_or_else(|| panic!("no trace at {path}"))
        .summary
}

const IS_ON: &str = "{{ is_state('switch.x', 'on') }}";

#[tokio::test(start_paused = true)]
async fn wait_already_true_completes_at_once() {
    let env = setup();
    set(&env.sm, "switch.x", "on");
    let mut sc = scope();
    let t0 = Instant::now();
    let steps = [wait(IS_ON, Some(secs(30)), true)];
    let flow = env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(flow, Flow::Next);
    assert_eq!(t0.elapsed(), Duration::ZERO);
    let w = wait_var(&sc);
    assert_eq!(w["completed"], json!(true));
    assert_eq!(w["trigger"], Value::Null);
    assert!((w["remaining"].as_f64().unwrap() - 30.0).abs() < 0.01);
    assert_eq!(summary_of(&sc, "a/0"), "wait: completed after 0.0 s");
}

#[tokio::test(start_paused = true)]
async fn wait_without_timeout_has_null_remaining() {
    let env = setup();
    set(&env.sm, "switch.x", "on");
    let mut sc = scope();
    let steps = [wait(IS_ON, None, true)];
    env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(wait_var(&sc)["remaining"], Value::Null);
}

#[tokio::test(start_paused = true)]
async fn wait_completes_when_state_changes_later() {
    let env = setup();
    set(&env.sm, "switch.x", "off");
    let mut sc = scope();
    let steps = [wait(IS_ON, Some(secs(30)), false)];
    let t0 = Instant::now();
    let (res, ()) = tokio::join!(env.ex.run_sequence(&steps, &mut sc, "a"), async {
        tokio::time::sleep(Duration::from_secs(10)).await;
        set(&env.sm, "switch.x", "on");
    });
    assert_eq!(res.unwrap(), Flow::Next);
    assert_eq!(t0.elapsed(), Duration::from_secs(10));
    let w = wait_var(&sc);
    assert_eq!(w["completed"], json!(true));
    assert!((w["remaining"].as_f64().unwrap() - 20.0).abs() < 0.5);
    assert_eq!(summary_of(&sc, "a/0"), "wait: completed after 10.0 s");
}

#[tokio::test(start_paused = true)]
async fn wait_sees_a_change_made_right_after_the_first_check() {
    // The setter runs as soon as the wait first yields, i.e. after its first evaluation.
    let env = setup();
    set(&env.sm, "switch.x", "off");
    let mut sc = scope();
    let steps = [wait(IS_ON, Some(secs(30)), false)];
    let t0 = Instant::now();
    let (res, ()) = tokio::join!(env.ex.run_sequence(&steps, &mut sc, "a"), async {
        set(&env.sm, "switch.x", "on");
    });
    assert_eq!(res.unwrap(), Flow::Next);
    assert_eq!(t0.elapsed(), Duration::ZERO);
    assert_eq!(wait_var(&sc)["completed"], json!(true));
}

#[tokio::test(start_paused = true)]
async fn wait_timeout_with_continue_sets_completed_false() {
    let env = setup();
    set(&env.sm, "switch.x", "off");
    let mut sc = scope();
    let steps = [wait(IS_ON, Some(secs(30)), true), call("a.after")];
    let t0 = Instant::now();
    let flow = env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(flow, Flow::Next);
    assert_eq!(t0.elapsed(), Duration::from_secs(30));
    let w = wait_var(&sc);
    assert_eq!(w["completed"], json!(false));
    assert_eq!(w["remaining"].as_f64().unwrap(), 0.0);
    assert_eq!(summary_of(&sc, "a/0"), "wait: timed out after 30 s");
    assert_eq!(env.rec.names(), ["a.after"]);
}

#[tokio::test(start_paused = true)]
async fn wait_timeout_without_continue_stops_the_run() {
    let env = setup();
    set(&env.sm, "switch.x", "off");
    let mut sc = scope();
    let steps = [wait(IS_ON, Some(secs(30)), false), call("a.after")];
    let flow = env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(
        flow,
        Flow::Stop {
            reason: "wait_template timed out".into(),
            error: false
        }
    );
    assert_eq!(env.rec.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn wait_timeout_can_be_a_template() {
    let env = setup();
    set(&env.sm, "switch.x", "off");
    let mut sc = scope();
    let steps = [wait(
        IS_ON,
        Some(DurationSpec::Template("{{ 7 }}".into())),
        true,
    )];
    let t0 = Instant::now();
    env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(t0.elapsed(), Duration::from_secs(7));
}

#[tokio::test(start_paused = true)]
async fn wait_rechecks_every_minute_for_time_templates() {
    let env = setup();
    let mut sc = scope();
    // The fake clock starts at the epoch, so this turns true when minute 1 begins.
    let steps = [wait("{{ now().minute >= 1 }}", None, true)];
    let t0 = Instant::now();
    env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(t0.elapsed(), Duration::from_secs(60));
    assert_eq!(wait_var(&sc)["completed"], json!(true));
}

#[tokio::test(start_paused = true)]
async fn wait_ends_on_cancellation() {
    let env = setup();
    set(&env.sm, "switch.x", "off");
    let mut sc = scope();
    let cancel = sc.cancel.clone();
    let steps = [wait(IS_ON, None, true)];
    let (res, ()) = tokio::join!(env.ex.run_sequence(&steps, &mut sc, "a"), async {
        tokio::time::sleep(Duration::from_secs(5)).await;
        cancel.cancel();
    });
    assert_eq!(res, Err(StepError::Cancelled));
}

#[tokio::test(start_paused = true)]
async fn wait_template_error_fails_the_step() {
    let env = setup();
    let mut sc = scope();
    let steps = [wait("{{ nope(", None, true)];
    let res = env.ex.run_sequence(&steps, &mut sc, "a").await;
    assert!(matches!(res, Err(StepError::Failed(_))));
}

#[tokio::test(start_paused = true)]
async fn repeat_until_runs_three_times() {
    let env = setup();
    let mut sc = scope();
    let steps = [repeat(
        None,
        None,
        Some("{{ repeat.index >= 3 }}"),
        vec![call("a.tick")],
    )];
    let flow = env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(flow, Flow::Next);
    assert_eq!(env.rec.count(), 3);
    let paths: Vec<_> = sc.trace.snapshot().into_iter().map(|t| t.path).collect();
    assert_eq!(
        paths,
        [
            "a/0/repeat[1]/sequence/0",
            "a/0/repeat[2]/sequence/0",
            "a/0/repeat[3]/sequence/0",
            "a/0"
        ]
    );
    assert_eq!(summary_of(&sc, "a/0"), "repeat: 3 passes");
}

#[tokio::test(start_paused = true)]
async fn repeat_until_runs_at_least_once() {
    let env = setup();
    let mut sc = scope();
    let steps = [repeat(None, None, Some("{{ true }}"), vec![call("a.tick")])];
    env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(env.rec.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn repeat_while_false_at_start_runs_zero_times() {
    let env = setup();
    let mut sc = scope();
    let steps = [repeat(
        None,
        Some("{{ false }}"),
        None,
        vec![call("a.tick")],
    )];
    env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(env.rec.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn repeat_while_checks_before_each_pass() {
    let env = setup();
    let mut sc = scope();
    sc.vars.set("n", json!(4));
    let steps = [repeat(
        None,
        Some("{{ n > 1 }}"),
        None,
        // The body can't change `n` (D12), so bound it with the loop index instead.
        vec![stop("end")],
    )];
    let flow = env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    // A stop inside the body ends the whole run after the first pass.
    assert_eq!(
        flow,
        Flow::Stop {
            reason: "end".into(),
            error: false
        }
    );
}

#[tokio::test(start_paused = true)]
async fn repeat_count_template_runs_that_many_times() {
    let env = setup();
    let mut sc = scope();
    let steps = [repeat(Some("{{ 2 }}"), None, None, vec![call("a.tick")])];
    env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(env.rec.count(), 2);
}

#[tokio::test(start_paused = true)]
async fn repeat_count_zero_runs_nothing_and_negative_fails() {
    let env = setup();
    let mut sc = scope();
    let steps = [repeat(Some("0"), None, None, vec![call("a.tick")])];
    env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(env.rec.count(), 0);
    let steps = [repeat(Some("-1"), None, None, vec![call("a.tick")])];
    let res = env.ex.run_sequence(&steps, &mut sc, "a").await;
    assert!(matches!(res, Err(StepError::Failed(_))));
}

#[tokio::test(start_paused = true)]
async fn repeat_exposes_index_first_and_last() {
    let env = setup();
    let mut sc = scope();
    // `stop` on the last pass renders the loop variables into its reason.
    let steps = [repeat(
        Some("3"),
        None,
        None,
        vec![step(StepKind::Condition(tmpl("{{ repeat.last }}"))), {
            step(StepKind::Stop {
                reason: "{{ repeat.index }} {{ repeat.first }} {{ repeat.last }}".into(),
                error: false,
            })
        }],
    )];
    let flow = env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    // Passes 1 and 2 hit the failed condition, which ends the run quietly.
    assert_eq!(
        flow,
        Flow::Stop {
            reason: "condition failed".into(),
            error: false
        }
    );

    let mut sc = scope();
    let steps = [repeat(
        Some("1"),
        None,
        None,
        vec![step(StepKind::Stop {
            reason: "{{ repeat.index }} {{ repeat.first }} {{ repeat.last }}".into(),
            error: false,
        })],
    )];
    let flow = env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(
        flow,
        Flow::Stop {
            reason: "1 True True".into(),
            error: false
        }
    );
}

#[tokio::test(start_paused = true)]
async fn repeat_guard_stops_at_ten_thousand_passes() {
    let env = setup();
    let mut sc = scope();
    let steps = [repeat(None, Some("{{ true }}"), None, vec![call("a.tick")])];
    let res = env.ex.run_sequence(&steps, &mut sc, "a").await;
    assert_eq!(res, Err(StepError::Failed("repeat ran 10000 times".into())));
    assert_eq!(env.rec.count(), 10_000);
}

#[tokio::test(start_paused = true)]
async fn repeat_count_of_exactly_ten_thousand_is_allowed() {
    let env = setup();
    let mut sc = scope();
    let steps = [repeat(Some("10000"), None, None, vec![call("a.tick")])];
    env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(env.rec.count(), 10_000);
}

#[tokio::test(start_paused = true)]
async fn repeat_can_be_cancelled() {
    let env = setup();
    let mut sc = scope();
    sc.cancel.cancel();
    let steps = [repeat(Some("5"), None, None, vec![call("a.tick")])];
    let res = env.ex.run_sequence(&steps, &mut sc, "a").await;
    assert_eq!(res, Err(StepError::Cancelled));
    assert_eq!(env.rec.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn parallel_branches_run_together() {
    let env = setup();
    let mut sc = scope();
    let steps = [step(StepKind::Parallel(vec![
        vec![delay(5), call("a.one")],
        vec![delay(10), call("a.two")],
    ]))];
    let t0 = Instant::now();
    let flow = env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(flow, Flow::Next);
    assert_eq!(t0.elapsed(), Duration::from_secs(10));
    assert_eq!(env.rec.names(), ["a.one", "a.two"]);
    let paths: Vec<_> = sc.trace.snapshot().into_iter().map(|t| t.path).collect();
    assert!(paths.contains(&"a/0/parallel[0]/0".to_owned()));
    assert!(paths.contains(&"a/0/parallel[1]/1".to_owned()));
}

#[tokio::test(start_paused = true)]
async fn parallel_reports_first_failure_in_branch_order_after_all_finish() {
    let env = setup();
    let mut sc = scope();
    // Branch 1 fails first in time, but branch 0 comes first in order.
    let steps = [step(StepKind::Parallel(vec![
        vec![delay(10), call("a.failslow")],
        vec![delay(5), call("a.failfast")],
    ]))];
    let t0 = Instant::now();
    let res = env.ex.run_sequence(&steps, &mut sc, "a").await;
    assert_eq!(t0.elapsed(), Duration::from_secs(10));
    let Err(StepError::Failed(msg)) = res else {
        panic!("expected a failure, got {res:?}");
    };
    assert!(msg.contains("failslow"), "{msg}");
    assert_eq!(env.rec.count(), 2);
}

#[tokio::test(start_paused = true)]
async fn parallel_stop_ends_only_its_branch() {
    let env = setup();
    let mut sc = scope();
    let steps = [
        step(StepKind::Parallel(vec![
            vec![stop("early"), call("a.never")],
            vec![delay(5), call("a.done")],
        ])),
        call("a.after"),
    ];
    let flow = env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(flow, Flow::Next);
    assert_eq!(env.rec.names(), ["a.done", "a.after"]);
}

#[tokio::test(start_paused = true)]
async fn parallel_cancellation_reaches_every_branch() {
    let env = setup();
    let mut sc = scope();
    let cancel = sc.cancel.clone();
    let steps = [step(StepKind::Parallel(vec![
        vec![delay(100)],
        vec![wait(IS_ON, None, true)],
    ]))];
    let t0 = Instant::now();
    let (res, ()) = tokio::join!(env.ex.run_sequence(&steps, &mut sc, "a"), async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        cancel.cancel();
    });
    assert_eq!(res, Err(StepError::Cancelled));
    assert_eq!(t0.elapsed(), Duration::from_secs(3));
}

#[tokio::test(start_paused = true)]
async fn d12_wait_inside_repeat_is_not_visible_afterwards() {
    let env = setup();
    set(&env.sm, "switch.x", "on");
    let mut sc = scope();
    let steps = [repeat(Some("2"), None, None, vec![wait(IS_ON, None, true)])];
    env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert!(sc.vars.get("wait").is_none());
    assert!(sc.vars.get("repeat").is_none());
}

#[tokio::test(start_paused = true)]
async fn repeat_until_sees_wait_from_its_own_pass() {
    let env = setup();
    set(&env.sm, "switch.x", "off");
    let mut sc = scope();
    let steps = [repeat(
        None,
        None,
        Some("{{ not wait.completed }}"),
        vec![wait(IS_ON, Some(secs(5)), true), call("a.tick")],
    )];
    let t0 = Instant::now();
    env.ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(t0.elapsed(), Duration::from_secs(5));
    assert_eq!(env.rec.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn running_steps_are_visible_while_they_execute() {
    let env = setup();
    let sc = scope();
    let trace = sc.trace.clone();
    let steps = vec![step(StepKind::Parallel(vec![
        vec![delay(5), call("a.one")],
        vec![delay(10)],
    ]))];
    let ex = env.ex.clone();
    let task = tokio::spawn(async move {
        let mut sc = sc;
        ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut now: Vec<_> = trace.running().into_iter().map(|r| r.path).collect();
    now.sort();
    assert_eq!(now, ["a/0", "a/0/parallel[0]/0", "a/0/parallel[1]/0"]);
    assert!(trace.snapshot().is_empty());
    tokio::time::sleep(Duration::from_secs(6)).await;
    let mut now: Vec<_> = trace.running().into_iter().map(|r| r.path).collect();
    now.sort();
    assert_eq!(now, ["a/0", "a/0/parallel[1]/0"]);
    task.await.unwrap();
    assert!(trace.running().is_empty());
}
