//! Card X0: the executor's sequence loop and the call step, using call steps only.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_automation::{
    ExecDeps, Executor, Flow, Scope, ScriptHost, StepError, Templates, Trace, Vars,
};
use lar_config::{Step, StepKind};
use lar_core::{ActionDispatcher, Bus, DispatchError, FakeClock, StateReader};
use lar_plugin_api::{ActionCall, PluginError, Redactor, State, StepResult, StepTrace};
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
struct FakeDispatcher {
    calls: Mutex<Vec<ActionCall>>,
    /// Actions (`domain.name`) that fail, with the error text.
    fail: Mutex<Vec<(String, String)>>,
    /// Cancelled when an action with this key runs.
    cancel_on: Mutex<Option<(String, CancellationToken)>>,
    response: Mutex<Value>,
}

impl FakeDispatcher {
    fn calls(&self) -> Vec<ActionCall> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl ActionDispatcher for FakeDispatcher {
    async fn call(&self, call: ActionCall) -> Result<Value, DispatchError> {
        let key = format!("{}.{}", call.domain, call.name);
        self.calls.lock().unwrap().push(call);
        if let Some((k, token)) = &*self.cancel_on.lock().unwrap()
            && *k == key
        {
            token.cancel();
        }
        let fail = self.fail.lock().unwrap().clone();
        if let Some((_, msg)) = fail.iter().find(|(k, _)| *k == key) {
            return Err(DispatchError::Plugin(PluginError::BadData(msg.clone())));
        }
        Ok(self.response.lock().unwrap().clone())
    }
}

type HostCall = (String, serde_json::Map<String, Value>, String);

#[derive(Default)]
struct FakeScriptHost {
    calls: Mutex<Vec<HostCall>>,
}

#[async_trait]
impl ScriptHost for FakeScriptHost {
    async fn call_script(
        &self,
        id: &str,
        fields: serde_json::Map<String, Value>,
        _parent: &Scope,
        path: &str,
    ) -> Result<Value, StepError> {
        self.calls
            .lock()
            .unwrap()
            .push((id.to_owned(), fields, path.to_owned()));
        Ok(json!({"script": id}))
    }
}

fn setup(secrets: &[&str]) -> (Arc<Executor>, Arc<FakeDispatcher>) {
    let clock = FakeClock::new(Timestamp::UNIX_EPOCH);
    let states: Arc<dyn StateReader> = Arc::new(NoStates);
    let dispatcher = Arc::new(FakeDispatcher::default());
    let ex = Executor::new(ExecDeps {
        clock: clock.clone(),
        tz: TimeZone::UTC,
        states: states.clone(),
        bus: Bus::new(),
        dispatcher: dispatcher.clone(),
        templates: Arc::new(Templates::new(clock, TimeZone::UTC, states)),
        redact: Redactor::new(secrets.iter().map(|s| (*s).to_owned()).collect()),
    });
    (ex, dispatcher)
}

fn scope() -> Scope {
    Scope {
        vars: Vars::new(),
        trace: Trace::default(),
        cancel: CancellationToken::new(),
        depth: 0,
    }
}

fn call(action: &str, target: &[&str], data: Value) -> Step {
    Step {
        alias: None,
        enabled: true,
        continue_on_error: false,
        kind: StepKind::Call {
            action: action.into(),
            target: target.iter().map(|s| (*s).to_owned()).collect(),
            data: data.as_object().cloned().unwrap_or_default(),
            response_variable: None,
        },
    }
}

fn results(t: &Trace) -> Vec<StepResult> {
    t.snapshot().into_iter().map(|s| s.result).collect()
}

#[tokio::test(start_paused = true)]
async fn steps_run_in_order_with_paths() {
    let (ex, d) = setup(&[]);
    let mut sc = scope();
    let steps = [
        call("light.turn_on", &["light.porch"], json!({})),
        call("notify.pushover", &[], json!({"message": "hi"})),
    ];
    let flow = ex.run_sequence(&steps, &mut sc, "actions").await.unwrap();
    assert_eq!(flow, Flow::Next);
    let names: Vec<_> = d
        .calls()
        .iter()
        .map(|c| format!("{}.{}", c.domain, c.name))
        .collect();
    assert_eq!(names, ["light.turn_on", "notify.pushover"]);
    let trace = sc.trace.snapshot();
    let paths: Vec<_> = trace.iter().map(|t| t.path.as_str()).collect();
    assert_eq!(paths, ["actions/0", "actions/1"]);
    assert_eq!(trace[0].summary, "light.turn_on → light.porch");
    assert_eq!(trace[1].summary, "notify.pushover");
    assert_eq!(trace[0].kind, "call");
    assert_eq!(results(&sc.trace), [StepResult::Ok, StepResult::Ok]);
}

#[tokio::test(start_paused = true)]
async fn disabled_step_is_skipped_and_not_dispatched() {
    let (ex, d) = setup(&[]);
    let mut sc = scope();
    let mut off = call("light.turn_off", &["light.porch"], json!({}));
    off.enabled = false;
    let steps = [off, call("light.turn_on", &["light.porch"], json!({}))];
    ex.run_sequence(&steps, &mut sc, "actions").await.unwrap();
    assert_eq!(d.calls().len(), 1);
    assert_eq!(d.calls()[0].name, "turn_on");
    assert_eq!(results(&sc.trace), [StepResult::Skipped, StepResult::Ok]);
}

#[tokio::test(start_paused = true)]
async fn continue_on_error_keeps_going() {
    let (ex, d) = setup(&[]);
    d.fail
        .lock()
        .unwrap()
        .push(("notify.pushover".into(), "boom".into()));
    let mut sc = scope();
    let mut bad = call("notify.pushover", &[], json!({}));
    bad.continue_on_error = true;
    let steps = [bad, call("light.turn_on", &["light.porch"], json!({}))];
    let flow = ex.run_sequence(&steps, &mut sc, "actions").await.unwrap();
    assert_eq!(flow, Flow::Next);
    assert_eq!(d.calls().len(), 2);
    let r = results(&sc.trace);
    assert!(matches!(&r[0], StepResult::ErrorContinued(e) if e.contains("boom")));
    assert_eq!(r[1], StepResult::Ok);
}

#[tokio::test(start_paused = true)]
async fn error_without_continue_stops_the_sequence() {
    let (ex, d) = setup(&[]);
    d.fail
        .lock()
        .unwrap()
        .push(("notify.pushover".into(), "boom".into()));
    let mut sc = scope();
    let steps = [
        call("notify.pushover", &[], json!({})),
        call("light.turn_on", &["light.porch"], json!({})),
    ];
    let err = ex
        .run_sequence(&steps, &mut sc, "actions")
        .await
        .unwrap_err();
    assert!(matches!(&err, StepError::Failed(e) if e.contains("boom")));
    assert_eq!(d.calls().len(), 1);
    let r = results(&sc.trace);
    assert_eq!(r.len(), 1);
    assert!(matches!(&r[0], StepResult::Failed(e) if e.contains("boom")));
}

#[tokio::test(start_paused = true)]
async fn cancelling_stops_before_the_next_step() {
    let (ex, d) = setup(&[]);
    let mut sc = scope();
    *d.cancel_on.lock().unwrap() = Some(("light.turn_on".into(), sc.cancel.clone()));
    let steps = [
        call("light.turn_on", &["light.porch"], json!({})),
        call("light.turn_off", &["light.porch"], json!({})),
    ];
    let err = ex
        .run_sequence(&steps, &mut sc, "actions")
        .await
        .unwrap_err();
    assert_eq!(err, StepError::Cancelled);
    assert_eq!(d.calls().len(), 1);
    assert_eq!(
        results(&sc.trace),
        [StepResult::Ok, StepResult::Failed("cancelled".into())]
    );
}

#[tokio::test(start_paused = true)]
async fn templates_in_data_and_target() {
    let (ex, d) = setup(&[]);
    let mut sc = scope();
    sc.vars.set("room", json!("porch"));
    sc.vars.set("level", json!(40));
    let steps = [call(
        "light.turn_on",
        &["light.{{ room }}"],
        json!({"message": "level {{ level }}", "plain": 5, "flag": true,
               "nested": {"list": ["{{ room }}", 1]}, "calc": "{{ level + 2 }}"}),
    )];
    ex.run_sequence(&steps, &mut sc, "actions").await.unwrap();
    let c = &d.calls()[0];
    assert_eq!(c.target[0].as_str(), "light.porch");
    assert_eq!(c.data["message"], "level 40");
    assert_eq!(c.data["plain"], 5);
    assert_eq!(c.data["flag"], true);
    assert_eq!(c.data["nested"], json!({"list": ["porch", 1]}));
    // Card T makes a pure expression come out as a number; until then it is the string "42".
    assert!(c.data["calc"] == json!(42) || c.data["calc"] == json!("42"));
    assert_eq!(
        sc.trace.snapshot()[0].summary,
        "light.turn_on → light.porch"
    );
}

#[tokio::test(start_paused = true)]
async fn bad_target_fails_the_step() {
    let (ex, d) = setup(&[]);
    let mut sc = scope();
    let steps = [call("light.turn_on", &["Not An Id"], json!({}))];
    let err = ex
        .run_sequence(&steps, &mut sc, "actions")
        .await
        .unwrap_err();
    assert!(matches!(err, StepError::Failed(_)));
    assert!(d.calls().is_empty());
}

#[tokio::test(start_paused = true)]
async fn response_variable_is_stored() {
    let (ex, d) = setup(&[]);
    *d.response.lock().unwrap() = json!({"answer": 42});
    let mut sc = scope();
    let mut s = call("weather.get", &[], json!({}));
    if let StepKind::Call {
        response_variable, ..
    } = &mut s.kind
    {
        *response_variable = Some("resp".into());
    }
    let next = call(
        "notify.pushover",
        &[],
        json!({"message": "{{ resp.answer }}"}),
    );
    ex.run_sequence(&[s, next], &mut sc, "actions")
        .await
        .unwrap();
    assert_eq!(sc.vars.get("resp"), Some(&json!({"answer": 42})));
    assert_eq!(d.calls()[1].data["message"], json!(42)); // native types (card T)
}

#[tokio::test(start_paused = true)]
async fn script_call_goes_to_the_host_with_rendered_fields() {
    let (ex, d) = setup(&[]);
    let host = Arc::new(FakeScriptHost::default());
    let weak: std::sync::Weak<dyn ScriptHost> = {
        let as_dyn: Arc<dyn ScriptHost> = host.clone();
        Arc::downgrade(&as_dyn)
    };
    ex.set_script_host(weak);
    let mut sc = scope();
    sc.vars.set("who", json!("Jim"));
    let mut s = call("script.greet", &[], json!({"name": "{{ who }}", "n": 3}));
    if let StepKind::Call {
        response_variable, ..
    } = &mut s.kind
    {
        *response_variable = Some("out".into());
    }
    ex.run_sequence(&[s], &mut sc, "actions").await.unwrap();
    assert!(d.calls().is_empty());
    let calls = host.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "greet");
    assert_eq!(calls[0].1["name"], "Jim");
    assert_eq!(calls[0].1["n"], 3);
    assert_eq!(calls[0].2, "actions/0");
    assert_eq!(sc.vars.get("out"), Some(&json!({"script": "greet"})));
}

#[tokio::test(start_paused = true)]
async fn script_call_without_a_host_fails() {
    let (ex, _d) = setup(&[]);
    let mut sc = scope();
    let err = ex
        .run_sequence(&[call("script.x", &[], json!({}))], &mut sc, "actions")
        .await
        .unwrap_err();
    assert_eq!(err, StepError::Failed("scripts are not available".into()));
}

#[tokio::test(start_paused = true)]
async fn secrets_in_errors_are_redacted() {
    let (ex, d) = setup(&["hunter2-token"]);
    d.fail.lock().unwrap().push((
        "notify.pushover".into(),
        "401 for token hunter2-token".into(),
    ));
    let mut sc = scope();
    let err = ex
        .run_sequence(&[call("notify.pushover", &[], json!({}))], &mut sc, "a")
        .await
        .unwrap_err();
    let StepError::Failed(msg) = err else {
        panic!("expected Failed");
    };
    assert!(msg.contains("<secret>") && !msg.contains("hunter2-token"));
    let StepResult::Failed(traced) = &sc.trace.snapshot()[0].result else {
        panic!("expected Failed in trace");
    };
    assert!(traced.contains("<secret>") && !traced.contains("hunter2-token"));
}

#[tokio::test(start_paused = true)]
async fn secrets_in_summaries_are_redacted() {
    let (ex, _d) = setup(&["s3cr3t"]);
    let mut sc = scope();
    let steps = [call("light.turn_on", &["light.s3cr3t"], json!({}))];
    ex.run_sequence(&steps, &mut sc, "a").await.unwrap();
    assert_eq!(
        sc.trace.snapshot()[0].summary,
        "light.turn_on → light.<secret>"
    );
}

#[tokio::test(start_paused = true)]
async fn summaries_cap_at_300_chars_and_traces_at_500_entries() {
    let (ex, _d) = setup(&[]);
    let mut sc = scope();
    let long = "a".repeat(400);
    let target = format!("light.{long}");
    ex.run_sequence(
        &[call("light.turn_on", &[&target], json!({}))],
        &mut sc,
        "a",
    )
    .await
    .unwrap();
    assert_eq!(sc.trace.snapshot()[0].summary.chars().count(), 300);

    let (ex, _d) = setup(&[]);
    let mut sc = scope();
    let steps: Vec<Step> = (0..600)
        .map(|_| call("notify.pushover", &[], json!({})))
        .collect();
    ex.run_sequence(&steps, &mut sc, "actions").await.unwrap();
    let trace: Vec<StepTrace> = sc.trace.snapshot();
    assert_eq!(trace.len(), 501);
    assert_eq!(trace[499].path, "actions/499");
    assert_eq!(trace[500].summary, "trace truncated");
}
