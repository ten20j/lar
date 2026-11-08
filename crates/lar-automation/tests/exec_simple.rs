//! Card XA: delay, stop, condition and if.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_automation::{ExecDeps, Executor, Flow, Scope, StepError, Templates, Trace, Vars};
use lar_config::{Condition, DurationSpec, Step, StepKind};
use lar_core::{ActionDispatcher, Bus, DispatchError, FakeClock, StateReader};
use lar_plugin_api::{ActionCall, Redactor, State, StepResult};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

struct NoStates;

impl StateReader for NoStates {
    fn get(&self, _entity_id: &str) -> Option<Arc<State>> {
        None
    }
    fn all(&self) -> Vec<Arc<State>> {
        Vec::new()
    }
}

#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<String>>,
}

#[async_trait]
impl ActionDispatcher for Recorder {
    async fn call(&self, call: ActionCall) -> Result<Value, DispatchError> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("{}.{}", call.domain, call.name));
        Ok(Value::Null)
    }
}

fn setup() -> (Arc<Executor>, Arc<Recorder>) {
    let clock = FakeClock::new(Timestamp::UNIX_EPOCH);
    let states: Arc<dyn StateReader> = Arc::new(NoStates);
    let rec = Arc::new(Recorder::default());
    let ex = Executor::new(ExecDeps {
        clock: clock.clone(),
        tz: TimeZone::UTC,
        states: states.clone(),
        bus: Bus::new(),
        dispatcher: rec.clone(),
        templates: Arc::new(Templates::new(clock, TimeZone::UTC, states)),
        redact: Redactor::new(Vec::new()),
    });
    (ex, rec)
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

fn delay(spec: DurationSpec) -> Step {
    step(StepKind::Delay(spec))
}

fn stop(reason: &str, error: bool) -> Step {
    step(StepKind::Stop {
        reason: reason.into(),
        error,
    })
}

fn if_(c: &str, then: Vec<Step>, else_: Vec<Step>) -> Step {
    step(StepKind::If {
        conditions: vec![tmpl(c)],
        then,
        else_,
    })
}

fn summaries(sc: &Scope) -> Vec<(String, String)> {
    sc.trace
        .snapshot()
        .into_iter()
        .map(|t| (t.path, t.summary))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn delay_fixed_sleeps_and_summarises() {
    let (ex, _) = setup();
    let mut sc = scope();
    let t0 = tokio::time::Instant::now();
    let steps = [delay(DurationSpec::Fixed(Duration::from_secs(5)))];
    let flow = ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(flow, Flow::Next);
    assert_eq!(t0.elapsed(), Duration::from_secs(5));
    assert_eq!(summaries(&sc), [("a/0".into(), "delay 5s".into())]);
}

#[tokio::test(start_paused = true)]
async fn delay_template_accepts_seconds_and_clock_forms() {
    let (ex, _) = setup();
    for (text, secs) in [
        ("{{ 90 }}", 90),
        ("{{ '0:01:30' }}", 90),
        ("{{ '1:30' }}", 5400),
    ] {
        let mut sc = scope();
        let t0 = tokio::time::Instant::now();
        let steps = [delay(DurationSpec::Template(text.into()))];
        ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
        assert_eq!(t0.elapsed(), Duration::from_secs(secs), "{text}");
    }
}

#[tokio::test(start_paused = true)]
async fn delay_template_uses_variables_and_rejects_garbage() {
    let (ex, _) = setup();
    let mut sc = scope();
    sc.vars.set("n", json!(7));
    let t0 = tokio::time::Instant::now();
    let steps = [delay(DurationSpec::Template("{{ n }}".into()))];
    ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(t0.elapsed(), Duration::from_secs(7));

    let steps = [delay(DurationSpec::Template("soon".into()))];
    let err = ex.run_sequence(&steps, &mut sc, "a").await.unwrap_err();
    assert!(matches!(err, StepError::Failed(e) if e.contains("not a duration")));
}

#[tokio::test(start_paused = true)]
async fn delay_cancelled_midway_returns_within_a_second() {
    let (ex, _) = setup();
    let mut sc = scope();
    let cancel = sc.cancel.clone();
    let t0 = tokio::time::Instant::now();
    let steps = [delay(DurationSpec::Fixed(Duration::from_secs(3600)))];
    let canceller = async {
        tokio::time::sleep(Duration::from_secs(10)).await;
        cancel.cancel();
    };
    let (res, ()) = tokio::join!(ex.run_sequence(&steps, &mut sc, "a"), canceller);
    assert_eq!(res.unwrap_err(), StepError::Cancelled);
    assert!(t0.elapsed() < Duration::from_secs(11));
}

#[tokio::test(start_paused = true)]
async fn stop_renders_reason_and_ends_the_sequence() {
    let (ex, rec) = setup();
    let mut sc = scope();
    sc.vars.set("who", json!("Jim"));
    let steps = [stop("bye {{ who }}", false), call("light.turn_on")];
    let flow = ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(
        flow,
        Flow::Stop {
            reason: "bye Jim".into(),
            error: false
        }
    );
    assert!(rec.calls.lock().unwrap().is_empty());
    assert_eq!(summaries(&sc), [("a/0".into(), "stop: bye Jim".into())]);
}

#[tokio::test(start_paused = true)]
async fn stop_with_error_flag() {
    let (ex, _) = setup();
    let mut sc = scope();
    let steps = [stop("bad", true)];
    let flow = ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(
        flow,
        Flow::Stop {
            reason: "bad".into(),
            error: true
        }
    );
}

#[tokio::test(start_paused = true)]
async fn condition_true_continues_false_stops_quietly() {
    let (ex, rec) = setup();
    let mut sc = scope();
    let steps = [
        step(StepKind::Condition(tmpl("{{ true }}"))),
        call("a.one"),
        step(StepKind::Condition(tmpl("{{ false }}"))),
        call("a.two"),
    ];
    let flow = ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(
        flow,
        Flow::Stop {
            reason: "condition failed".into(),
            error: false
        }
    );
    assert_eq!(*rec.calls.lock().unwrap(), ["a.one"]);
    let s = summaries(&sc);
    assert_eq!(s[0].1, "condition true");
    assert_eq!(s[2].1, "condition false");
}

#[tokio::test(start_paused = true)]
async fn condition_template_error_is_failed() {
    let (ex, _) = setup();
    let mut sc = scope();
    let steps = [step(StepKind::Condition(tmpl("{{ 1 / }}")))];
    let err = ex.run_sequence(&steps, &mut sc, "a").await.unwrap_err();
    assert!(matches!(err, StepError::Failed(_)));
}

#[tokio::test(start_paused = true)]
async fn if_runs_then_or_else_with_paths() {
    let (ex, rec) = setup();
    let mut sc = scope();
    let steps = [
        if_("{{ true }}", vec![call("a.then")], vec![call("a.else")]),
        if_("{{ false }}", vec![call("b.then")], vec![call("b.else")]),
    ];
    let flow = ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(flow, Flow::Next);
    assert_eq!(*rec.calls.lock().unwrap(), ["a.then", "b.else"]);
    let paths: Vec<_> = summaries(&sc).into_iter().map(|s| s.0).collect();
    assert_eq!(paths, ["a/0/then/0", "a/0", "a/1/else/0", "a/1"]);
    assert_eq!(summaries(&sc)[1].1, "if true → then");
}

#[tokio::test(start_paused = true)]
async fn if_false_without_else_is_next() {
    let (ex, rec) = setup();
    let mut sc = scope();
    let steps = [
        if_("{{ false }}", vec![call("a.then")], vec![]),
        call("a.after"),
    ];
    let flow = ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(flow, Flow::Next);
    assert_eq!(*rec.calls.lock().unwrap(), ["a.after"]);
}

#[tokio::test(start_paused = true)]
async fn if_conditions_list_is_and() {
    let (ex, rec) = setup();
    let mut sc = scope();
    let steps = [step(StepKind::If {
        conditions: vec![tmpl("{{ true }}"), tmpl("{{ false }}")],
        then: vec![call("a.then")],
        else_: vec![call("a.else")],
    })];
    ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(*rec.calls.lock().unwrap(), ["a.else"]);
}

#[tokio::test(start_paused = true)]
async fn stop_inside_nested_else_stops_the_whole_run() {
    let (ex, rec) = setup();
    let mut sc = scope();
    let inner = if_("{{ false }}", vec![], vec![stop("deep", false)]);
    let steps = [if_("{{ true }}", vec![inner], vec![]), call("a.never")];
    let flow = ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(
        flow,
        Flow::Stop {
            reason: "deep".into(),
            error: false
        }
    );
    assert!(rec.calls.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn continue_on_error_on_failing_if_condition() {
    let (ex, rec) = setup();
    let mut sc = scope();
    let mut bad = if_("{{ 1 / }}", vec![call("a.then")], vec![]);
    bad.continue_on_error = true;
    let steps = [bad, call("a.after")];
    let flow = ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(flow, Flow::Next);
    assert_eq!(*rec.calls.lock().unwrap(), ["a.after"]);
    assert!(matches!(
        sc.trace.snapshot()[0].result,
        StepResult::ErrorContinued(_)
    ));

    // Without the flag the failure ends the run.
    let steps = [if_("{{ 1 / }}", vec![], vec![]), call("a.after")];
    let err = ex
        .run_sequence(&steps, &mut scope(), "a")
        .await
        .unwrap_err();
    assert!(matches!(err, StepError::Failed(_)));
}

#[tokio::test(start_paused = true)]
async fn variables_set_in_a_branch_are_not_visible_after_it() {
    let (ex, _) = setup();
    let mut sc = scope();
    sc.vars.set("x", json!(1));
    let set = step(StepKind::Call {
        action: "a.b".into(),
        target: Vec::new(),
        data: serde_json::Map::new(),
        response_variable: Some("inner".into()),
    });
    let steps = [if_("{{ x == 1 }}", vec![set], vec![])];
    ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert!(sc.vars.get("inner").is_none());
    assert_eq!(sc.vars.get("x"), Some(&json!(1)));
}
