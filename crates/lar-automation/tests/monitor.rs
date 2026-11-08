//! Monitor tests (card M): paused tokio time, `FakeClock`, a recording dispatcher.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_automation::monitor::{self, MonitorDeps};
use lar_config::{MonitorConfig, OneOrMany};
use lar_core::{ActionDispatcher, Bus, DispatchError, FakeClock};
use lar_plugin_api::{ActionCall, Event, Health, RunOutcome, RunRecord, StepResult, StepTrace};
use serde_json::{Map, Value, json};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct FakeDispatcher {
    calls: Mutex<Vec<ActionCall>>,
    failing: Mutex<Vec<String>>,
}

impl FakeDispatcher {
    fn calls(&self) -> Vec<ActionCall> {
        self.calls.lock().unwrap().clone()
    }
    fn titles(&self) -> Vec<String> {
        self.calls()
            .iter()
            .map(|c| c.data["title"].as_str().unwrap().to_string())
            .collect()
    }
}

#[async_trait]
impl ActionDispatcher for FakeDispatcher {
    async fn call(&self, call: ActionCall) -> Result<Value, DispatchError> {
        let key = format!("{}.{}", call.domain, call.name);
        self.calls.lock().unwrap().push(call);
        if self.failing.lock().unwrap().contains(&key) {
            return Err(DispatchError::UnknownAction(key));
        }
        Ok(Value::Null)
    }
}

struct Rig {
    bus: Bus,
    disp: Arc<FakeDispatcher>,
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn config(notify: &[&str]) -> MonitorConfig {
    MonitorConfig {
        notify: OneOrMany::Many(notify.iter().map(|s| s.to_string()).collect()),
        data: Map::new(),
        report_data: Map::new(),
        report_every_run_until: None,
        plugin_down_after: Duration::from_secs(10 * 60),
    }
}

fn start(config: MonitorConfig, now: &str, failing: &[&str]) -> Rig {
    let bus = Bus::new();
    let disp = Arc::new(FakeDispatcher::default());
    *disp.failing.lock().unwrap() = failing.iter().map(|s| s.to_string()).collect();
    let cancel = CancellationToken::new();
    let task = monitor::spawn(
        config,
        MonitorDeps {
            bus: bus.clone(),
            dispatcher: disp.clone(),
            clock: FakeClock::new(ts(now)),
            tz: TimeZone::get("America/Los_Angeles").unwrap(),
            cancel: cancel.clone(),
        },
    );
    Rig {
        bus,
        disp,
        cancel,
        task,
    }
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(10)).await;
}

async fn pass(secs: u64) {
    tokio::time::sleep(Duration::from_secs(secs)).await;
}

fn record(automation: &str, alias: Option<&str>, outcome: RunOutcome) -> RunRecord {
    RunRecord {
        id: format!("{automation}@1"),
        automation: automation.into(),
        alias: alias.map(Into::into),
        trigger: "manual".into(),
        scheduled: None,
        started: ts("2026-11-08T08:00:00Z"),
        finished: ts("2026-11-08T08:00:07Z"),
        outcome,
        steps: Vec::new(),
    }
}

fn step(path: &str, result: StepResult) -> StepTrace {
    StepTrace {
        path: path.into(),
        kind: "call".into(),
        summary: String::new(),
        started: ts("2026-11-08T08:00:00Z"),
        duration_ms: 1,
        result,
    }
}

fn ran(rig: &Rig, rec: RunRecord) {
    rig.bus.send(Event::AutomationRan {
        record: Arc::new(rec),
    });
}

const NOW: &str = "2026-11-08T08:00:00Z";

#[tokio::test(start_paused = true)]
async fn failure_alert_names_the_step() {
    let mut cfg = config(&["notify.pushover"]);
    cfg.data.insert("priority".into(), json!(1));
    let rig = start(cfg, NOW, &[]);
    let mut rec = record(
        "midnight",
        Some("Midnight tasks"),
        RunOutcome::Failed("door open".into()),
    );
    rec.steps = vec![
        step("actions/0", StepResult::ErrorContinued("early".into())),
        step("actions/2/then/0", StepResult::Failed("door open".into())),
    ];
    ran(&rig, rec);
    settle().await;
    let calls = rig.disp.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].domain.as_str(), calls[0].name.as_str()),
        ("notify", "pushover")
    );
    assert_eq!(calls[0].data["title"], "Lar: Midnight tasks failed");
    assert_eq!(calls[0].data["message"], "door open (at actions/2/then/0)");
    assert_eq!(calls[0].data["priority"], 1);
    rig.cancel.cancel();
    rig.task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn throttle_and_count() {
    let rig = start(config(&["notify.pushover"]), NOW, &[]);
    let fail = || record("a", None, RunOutcome::Failed("x".into()));
    ran(&rig, fail());
    settle().await;
    pass(60).await;
    ran(&rig, fail());
    pass(60).await;
    ran(&rig, fail());
    settle().await;
    assert_eq!(rig.disp.calls().len(), 1, "throttled");
    // Another automation is not throttled by "a".
    ran(&rig, record("b", None, RunOutcome::Failed("y".into())));
    settle().await;
    assert_eq!(rig.disp.calls().len(), 2);
    pass(15 * 60).await;
    ran(&rig, fail());
    settle().await;
    let calls = rig.disp.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[2].data["title"], "Lar: a failed");
    assert_eq!(
        calls[2].data["message"],
        "x (2 more failures since the last alert)"
    );
    // And the count starts over.
    pass(15 * 60).await;
    ran(&rig, fail());
    settle().await;
    assert_eq!(rig.disp.calls()[3].data["message"], "x");
    rig.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn success_reports_through_the_last_day_in_los_angeles() {
    let mut cfg = config(&["notify.pushover"]);
    cfg.report_every_run_until = Some("2026-11-14".parse().unwrap());
    cfg.report_data.insert("priority".into(), json!(-1));
    // 23:59 local on the 14th.
    let rig = start(cfg, "2026-11-15T07:59:00Z", &[]);
    ran(&rig, record("m", Some("Midnight"), RunOutcome::Ok));
    ran(
        &rig,
        record(
            "m",
            Some("Midnight"),
            RunOutcome::Stopped("not needed".into()),
        ),
    );
    ran(
        &rig,
        record("m", Some("Midnight"), RunOutcome::ConditionsFalse),
    );
    settle().await;
    let calls = rig.disp.calls();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0].data["title"], "Lar: Midnight \u{2713}");
    assert_eq!(calls[0].data["message"], "Finished in 7 s.");
    assert_eq!(calls[0].data["priority"], -1);
    assert_eq!(calls[1].data["message"], "Stopped: not needed.");
    // Now 00:01 local on the 15th.
    pass(120).await;
    ran(&rig, record("m", Some("Midnight"), RunOutcome::Ok));
    settle().await;
    assert_eq!(rig.disp.calls().len(), 3);
    // Failures are still alerted after the report period.
    ran(&rig, record("m", None, RunOutcome::Failed("late".into())));
    settle().await;
    assert_eq!(rig.disp.titles()[3], "Lar: m failed");
    rig.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn no_reports_without_a_report_date() {
    let rig = start(config(&["notify.pushover"]), NOW, &[]);
    ran(&rig, record("m", None, RunOutcome::Ok));
    settle().await;
    assert!(rig.disp.calls().is_empty());
    rig.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn missed_is_a_failure() {
    let rig = start(config(&["notify.pushover"]), NOW, &[]);
    ran(
        &rig,
        record("m", None, RunOutcome::Missed("Mac was asleep".into())),
    );
    settle().await;
    let calls = rig.disp.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].data["title"], "Lar: m failed");
    assert_eq!(calls[0].data["message"], "Mac was asleep");
    rig.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn plugin_down_nine_minutes_then_up_is_silent() {
    let rig = start(config(&["notify.pushover"]), NOW, &[]);
    rig.bus.send(Event::PluginHealth {
        domain: "lg_thinq",
        health: Health::Down("auth".into()),
    });
    pass(9 * 60).await;
    rig.bus.send(Event::PluginHealth {
        domain: "lg_thinq",
        health: Health::Ok,
    });
    pass(30 * 60).await;
    assert!(rig.disp.calls().is_empty());
    rig.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn plugin_down_eleven_minutes_alerts_once_then_recovers() {
    let rig = start(config(&["notify.pushover"]), NOW, &[]);
    rig.bus.send(Event::PluginHealth {
        domain: "lg_thinq",
        health: Health::Down("auth failed".into()),
    });
    pass(11 * 60 + 5).await;
    assert_eq!(rig.disp.titles(), ["Lar: lg_thinq is down"]);
    assert_eq!(rig.disp.calls()[0].data["message"], "auth failed");
    // Still down: no second alert.
    pass(30 * 60).await;
    assert_eq!(rig.disp.calls().len(), 1);
    rig.bus.send(Event::PluginHealth {
        domain: "lg_thinq",
        health: Health::Ok,
    });
    settle().await;
    assert_eq!(
        rig.disp.titles(),
        ["Lar: lg_thinq is down", "Lar: lg_thinq recovered"]
    );
    rig.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn falls_through_to_the_next_notify_action() {
    let rig = start(
        config(&["notify.pushover", "notify.ntfy"]),
        NOW,
        &["notify.pushover"],
    );
    ran(&rig, record("m", None, RunOutcome::Failed("x".into())));
    settle().await;
    let names: Vec<_> = rig.disp.calls().iter().map(|c| c.name.clone()).collect();
    assert_eq!(names, ["pushover", "ntfy"]);
    rig.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn all_failing_gives_up_without_looping() {
    let rig = start(
        config(&["notify.pushover", "notify.ntfy"]),
        NOW,
        &["notify.pushover", "notify.ntfy"],
    );
    ran(&rig, record("m", None, RunOutcome::Failed("x".into())));
    pass(60 * 60).await;
    assert_eq!(rig.disp.calls().len(), 2);
    rig.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn a_down_pushover_is_skipped() {
    let rig = start(config(&["notify.pushover", "notify.ntfy"]), NOW, &[]);
    rig.bus.send(Event::PluginHealth {
        domain: "pushover",
        health: Health::Down("api down".into()),
    });
    settle().await;
    ran(&rig, record("m", None, RunOutcome::Failed("x".into())));
    settle().await;
    let names: Vec<_> = rig.disp.calls().iter().map(|c| c.name.clone()).collect();
    assert_eq!(names, ["ntfy"]);
    // Its own outage alert also avoids it.
    pass(11 * 60 + 5).await;
    let names: Vec<_> = rig.disp.calls().iter().map(|c| c.name.clone()).collect();
    assert_eq!(names, ["ntfy", "ntfy"]);
    rig.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn script_runs_are_ignored() {
    let mut cfg = config(&["notify.pushover"]);
    cfg.report_every_run_until = Some("2026-12-31".parse().unwrap());
    let rig = start(cfg, NOW, &[]);
    ran(
        &rig,
        record("script.dryer", None, RunOutcome::Failed("x".into())),
    );
    ran(&rig, record("script.dryer", None, RunOutcome::Ok));
    settle().await;
    assert!(rig.disp.calls().is_empty());
    rig.cancel.cancel();
}

#[tokio::test(start_paused = true)]
async fn cancel_stops_the_task() {
    let rig = start(config(&["notify.pushover"]), NOW, &[]);
    rig.cancel.cancel();
    tokio::time::timeout(Duration::from_secs(1), rig.task)
        .await
        .unwrap()
        .unwrap();
}
