//! Timer loop and runner tests: paused tokio time, `FakeClock`, a recording dispatcher.
//!
//! These are Phase 0's tests, mechanically moved to the Phase 1 signatures by F0b and ignored
//! until card R writes the runner. Card R reworks them for the new model; the ones about the
//! timer loop itself may move to `tests/trigger_time.rs` (card S2).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp};
use lar_automation::trigger::timer::{CATCH_UP, MAX_SLEEP};
use lar_automation::{RunError, Runner, RunnerDeps};
use lar_config::{Automation, Common, Mode, Step, StepKind, Trigger};
use lar_core::{ActionDispatcher, Bus, DispatchError, FakeClock, MemoryKv, StateMachine};
use lar_plugin_api::{ActionCall, Event, Redactor, RunOutcome};
use tokio::sync::{Notify, broadcast};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeDispatcher {
    calls: Mutex<Vec<ActionCall>>,
    fail_on: Mutex<Option<String>>,
    gate: Option<Arc<Notify>>,
}

impl FakeDispatcher {
    fn calls(&self) -> Vec<ActionCall> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl ActionDispatcher for FakeDispatcher {
    async fn call(&self, call: ActionCall) -> Result<serde_json::Value, DispatchError> {
        let key = format!("{}.{}", call.domain, call.name);
        self.calls.lock().unwrap().push(call);
        if let Some(g) = &self.gate {
            g.notified().await;
        }
        if self.fail_on.lock().unwrap().as_deref() == Some(&key) {
            return Err(DispatchError::UnknownAction(key));
        }
        Ok(serde_json::Value::Null)
    }
}

fn base() -> Timestamp {
    "2026-11-07T20:00:00Z".parse().unwrap() // 12:00 in Los Angeles
}

fn step(action: &str, data: serde_json::Value) -> Step {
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

fn automation(id: &str, at: &str, actions: Vec<Step>) -> Automation {
    Automation {
        id: id.into(),
        alias: None,
        description: None,
        triggers: vec![Trigger::Time {
            at: vec![at.into()],
            weekday: vec![],
            common: Common {
                id: None,
                enabled: true,
            },
        }],
        conditions: vec![],
        actions,
        mode: Mode::Single,
        max: None,
    }
}

/// The record of the only `AutomationRan` event in `evs`.
fn only_record(evs: &[Event]) -> &lar_plugin_api::RunRecord {
    match evs {
        [Event::AutomationRan { record }] => record,
        other => panic!("unexpected events {other:?}"),
    }
}

struct Rig {
    clock: Arc<FakeClock>,
    disp: Arc<FakeDispatcher>,
    rx: broadcast::Receiver<Event>,
    cancel: CancellationToken,
    runner: Arc<Runner>,
}

async fn rig_with(autos: Vec<Automation>, disp: FakeDispatcher) -> Rig {
    let clock = FakeClock::new(base());
    let disp = Arc::new(disp);
    let bus = Bus::new();
    let rx = bus.subscribe();
    let cancel = CancellationToken::new();
    let runner = Runner::start(
        autos,
        vec![],
        RunnerDeps {
            clock: clock.clone(),
            tz: jiff::tz::TimeZone::get("America/Los_Angeles").unwrap(),
            states: Arc::new(StateMachine::new(bus.clone(), clock.clone())),
            bus,
            dispatcher: disp.clone(),
            kv: Arc::new(MemoryKv::default()),
            location: None,
            catch_up: CATCH_UP,
            redact: Redactor::default(),
            cancel: cancel.clone(),
        },
    )
    .await
    .unwrap();
    Rig {
        clock,
        disp,
        rx,
        cancel,
        runner,
    }
}

async fn rig(autos: Vec<Automation>) -> Rig {
    rig_with(autos, FakeDispatcher::default()).await
}

/// Each automation's next deadline, sorted by id.
fn next_fires(r: &Rig) -> Vec<(String, Timestamp)> {
    r.runner
        .automations()
        .into_iter()
        .map(|a| (a.id, a.next_fire.unwrap()))
        .collect()
}

/// Lets spawned tasks run.
async fn settle() {
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
}

async fn advance(d: Duration) {
    tokio::time::sleep(d).await;
    settle().await;
}

fn events(rx: &mut broadcast::Receiver<Event>) -> Vec<Event> {
    let mut v = Vec::new();
    while let Ok(e) = rx.try_recv() {
        v.push(e);
    }
    v
}

fn simple(id: &str) -> Automation {
    automation(
        id,
        "13:00",
        vec![step("light.turn_on", serde_json::json!({}))],
    )
}

const HOUR: Duration = Duration::from_secs(3600);

#[tokio::test(start_paused = true)]
#[ignore = "until card R"]
async fn fires_at_deadline_then_24h_later() {
    let mut r = rig(vec![simple("a")]).await;
    let first: Timestamp = "2026-11-07T21:00:00Z".parse().unwrap();
    assert_eq!(next_fires(&r), vec![("a".to_string(), first)]);
    advance(HOUR - Duration::from_secs(1)).await;
    assert!(r.disp.calls().is_empty());
    advance(Duration::from_secs(2)).await;
    assert_eq!(r.disp.calls().len(), 1);
    let evs = events(&mut r.rx);
    let rec = only_record(&evs);
    assert_eq!(rec.scheduled, Some(first));
    assert_eq!(rec.outcome, RunOutcome::Ok);
    advance(23 * HOUR).await;
    assert_eq!(r.disp.calls().len(), 1);
    advance(2 * HOUR).await;
    assert_eq!(r.disp.calls().len(), 2);
}

#[tokio::test(start_paused = true)]
#[ignore = "until card R"]
async fn jump_3h_past_deadline_is_missed_and_next_day_fires() {
    let mut r = rig(vec![simple("a")]).await;
    r.clock.jump(SignedDuration::from_hours(3));
    advance(MAX_SLEEP + Duration::from_secs(1)).await;
    assert!(r.disp.calls().is_empty());
    let evs = events(&mut r.rx);
    let rec = only_record(&evs);
    assert!(rec.scheduled.is_some());
    match &rec.outcome {
        RunOutcome::Missed(e) => assert!(e.starts_with("missed"), "{e}"),
        other => panic!("unexpected outcome {other:?}"),
    }
    // Wall clock is now ~15:05; the next 13:00 is about 22 h away.
    advance(21 * HOUR).await;
    assert!(r.disp.calls().is_empty());
    advance(2 * HOUR).await;
    assert_eq!(r.disp.calls().len(), 1);
    assert!(CATCH_UP > Duration::ZERO);
}

#[tokio::test(start_paused = true)]
#[ignore = "until card R"]
async fn jump_10min_past_runs_once_late() {
    let r = rig(vec![simple("a")]).await;
    r.clock.jump(SignedDuration::from_secs(60 * 70));
    advance(MAX_SLEEP + Duration::from_secs(1)).await;
    assert_eq!(r.disp.calls().len(), 1);
    advance(2 * HOUR).await;
    assert_eq!(r.disp.calls().len(), 1);
}

#[tokio::test(start_paused = true)]
#[ignore = "until card R"]
async fn backward_jump_does_not_fire_early_or_twice() {
    let r = rig(vec![simple("a")]).await;
    r.clock.jump(SignedDuration::from_hours(-1));
    advance(MAX_SLEEP + Duration::from_secs(1)).await;
    // Monotonic time is far from an hour away, wall time is two hours short.
    advance(HOUR).await;
    assert!(r.disp.calls().is_empty());
    advance(HOUR + Duration::from_secs(10 * 60)).await;
    assert_eq!(r.disp.calls().len(), 1);
    advance(3 * HOUR).await;
    assert_eq!(r.disp.calls().len(), 1);
}

#[tokio::test(start_paused = true)]
#[ignore = "until card R"]
async fn templates_render_now_and_trigger_and_undefined_fails() {
    let good = automation(
        "good",
        "13:00",
        vec![step(
            "notify.ntfy",
            serde_json::json!({
                "message": "{{ now() }} {{ trigger.platform }}",
                "nested": {"list": ["{{ trigger.platform }}", 7, true]},
            }),
        )],
    );
    let bad = automation(
        "bad",
        "13:00",
        vec![step(
            "notify.ntfy",
            serde_json::json!({"message": "{{ nope }}"}),
        )],
    );
    let r = rig(vec![good, bad]).await;
    r.runner.run_now("good").await.unwrap();
    let calls = r.disp.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].domain.as_str(), calls[0].name.as_str()),
        ("notify", "ntfy")
    );
    assert_eq!(calls[0].target[0].to_string(), "light.porch");
    assert_eq!(
        calls[0].data,
        serde_json::json!({
            "message": "2026-11-07T12:00:00-08:00 manual",
            "nested": {"list": ["manual", 7, true]},
        })
    );
    let rec = r.runner.run_now("bad").await.unwrap();
    assert!(matches!(rec.outcome, RunOutcome::Failed(_)), "{rec:?}");
    assert_eq!(r.disp.calls().len(), 1);
}

#[tokio::test(start_paused = true)]
#[ignore = "until card R"]
async fn dispatcher_error_stops_remaining_steps() {
    let a = automation(
        "a",
        "13:00",
        vec![
            step("light.turn_on", serde_json::json!({})),
            step("notify.ntfy", serde_json::json!({})),
        ],
    );
    let disp = FakeDispatcher::default();
    *disp.fail_on.lock().unwrap() = Some("light.turn_on".into());
    let mut r = rig_with(vec![a], disp).await;
    let rec = r.runner.run_now("a").await.unwrap();
    assert!(
        matches!(&rec.outcome, RunOutcome::Failed(e) if e.contains("light.turn_on")),
        "{rec:?}"
    );
    assert_eq!(r.disp.calls().len(), 1);
    let evs = events(&mut r.rx);
    let rec = only_record(&evs);
    assert_eq!(rec.scheduled, None);
    assert!(matches!(rec.outcome, RunOutcome::Failed(_)));
}

#[tokio::test(start_paused = true)]
#[ignore = "until card R"]
async fn single_mode_skips_overlapping_run() {
    let gate = Arc::new(Notify::new());
    let disp = FakeDispatcher {
        gate: Some(gate.clone()),
        ..Default::default()
    };
    let r = rig_with(vec![simple("a")], disp).await;
    let runner = r.runner.clone();
    let manual = tokio::spawn(async move { runner.run_now("a").await });
    settle().await;
    assert_eq!(r.disp.calls().len(), 1);
    assert!(matches!(
        r.runner.run_now("a").await,
        Err(RunError::AlreadyRunning(_))
    ));
    // The 13:00 timer fires while the manual run is still blocked: skipped.
    advance(HOUR + Duration::from_secs(5)).await;
    assert_eq!(r.disp.calls().len(), 1);
    gate.notify_one();
    manual.await.unwrap().unwrap();
    advance(Duration::from_secs(1)).await;
    assert_eq!(r.disp.calls().len(), 1);
}

#[tokio::test(start_paused = true)]
#[ignore = "until card R"]
async fn run_now_runs_at_once_and_keeps_schedule() {
    let mut r = rig(vec![simple("a")]).await;
    let before = next_fires(&r);
    r.runner.run_now("a").await.unwrap();
    assert_eq!(r.disp.calls().len(), 1);
    assert_eq!(next_fires(&r), before);
    let evs = events(&mut r.rx);
    let rec = only_record(&evs);
    assert_eq!(rec.scheduled, None);
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert!(matches!(
        r.runner.run_now("zzz").await,
        Err(RunError::UnknownAutomation(_))
    ));
    advance(HOUR + Duration::from_secs(1)).await;
    assert_eq!(r.disp.calls().len(), 2);
}

#[tokio::test(start_paused = true)]
#[ignore = "until card R"]
async fn cancellation_stops_every_timer() {
    let r = rig(vec![simple("a"), simple("b")]).await;
    r.cancel.cancel();
    r.runner.shutdown().await;
    advance(48 * HOUR).await;
    assert!(r.disp.calls().is_empty());
}

#[test]
#[ignore = "until card R"]
fn validate_reports_every_problem_with_the_id() {
    let mut a = automation(
        "bad",
        "25:00",
        vec![
            step("nodot", serde_json::json!({})),
            step("light.on", serde_json::json!({"x": "{{ unclosed"})),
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
