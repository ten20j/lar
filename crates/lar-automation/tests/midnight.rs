//! Golden test of the midnight tasks (card G): the three real files under `dev/config/` run
//! against a simulated house (a real `StateMachine` plus a fake dispatcher that acts like the
//! dishwasher, the dryer and Pushover), under paused time.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use lar_automation::{RunError, Runner, RunnerDeps};
use lar_config::{Automation, Script, load_automation_file, load_script_file};
use lar_core::{
    ActionDispatcher, Bus, Clock, DispatchError, FakeClock, MemoryKv, StateMachine, StateReader,
};
use lar_plugin_api::{
    ActionCall, Attributes, EntityId, Redactor, RunOutcome, RunRecord, StepResult,
};
use serde_json::Value;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const DISHWASHER_TITLE: &str = "🧼 Dishwasher Error 🫧";
const DISHWASHER_MSG: &str =
    "Midnight dishwasher start failed. ⚠️ Please check for an open door or authentication issues.";
const DRYER_TITLE: &str = "Dryer";
const DRYER_MSG: &str = "The dryer didn't start. Check that it's loaded and Remote Start is on.";

const OP: &str = "sensor.dishwasher_operation_state";
const POWER: &str = "switch.dishwasher_power";
const PROGRAM: &str = "select.dishwasher_active_program";
const REMOTE: &str = "binary_sensor.dryer_remote_start";
const DRYER_STATUS: &str = "sensor.dryer_current_status";

fn config_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dev/config")
}

fn load() -> (Vec<Automation>, Vec<Script>) {
    let dir = config_dir();
    let auto = load_automation_file(&dir.join("automations/midnight_tasks.yaml")).unwrap();
    let scripts = ["run_dishwasher", "start_dryer"]
        .iter()
        .map(|n| load_script_file(&dir.join(format!("scripts/{n}.yaml"))).unwrap())
        .collect();
    (vec![auto], scripts)
}

/// How one scenario's house behaves.
#[derive(Clone)]
struct Cfg {
    dishwasher: &'static str,
    dryer_remote: &'static str,
    refresh_fails: bool,
    power_errors: bool,
    door_open: bool,
    dryer_starts: bool,
    notify_fails: bool,
}

impl Cfg {
    fn ready() -> Cfg {
        Cfg {
            dishwasher: "ready",
            dryer_remote: "on",
            refresh_fails: false,
            power_errors: false,
            door_open: false,
            dryer_starts: true,
            notify_fails: false,
        }
    }
}

struct Logged {
    label: String,
    at: Instant,
}

struct House {
    sm: Arc<StateMachine>,
    cfg: Cfg,
    log: Mutex<Vec<Logged>>,
    /// (title, message) of every `notify.pushover` call.
    alerts: Mutex<Vec<(String, String)>>,
}

fn id(s: &str) -> EntityId {
    EntityId::new(s).unwrap()
}

impl House {
    fn new(sm: Arc<StateMachine>, cfg: Cfg) -> Arc<House> {
        let h = Arc::new(House {
            sm,
            cfg: cfg.clone(),
            log: Mutex::new(Vec::new()),
            alerts: Mutex::new(Vec::new()),
        });
        h.put(OP, cfg.dishwasher);
        h.put(POWER, "off");
        h.put(PROGRAM, "none");
        h.put(REMOTE, cfg.dryer_remote);
        h.put(DRYER_STATUS, "idle");
        h
    }

    fn put(&self, entity: &str, state: &str) {
        self.sm.set(&id(entity), state, Attributes::new()).unwrap();
    }

    /// Changes an entity after `secs`, like an appliance reporting back.
    fn later(self: &Arc<Self>, secs: u64, entity: &'static str, state: &'static str) {
        let h = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(secs)).await;
            h.put(entity, state);
        });
    }

    fn labels(&self) -> Vec<String> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .map(|l| l.label.clone())
            .collect()
    }

    fn times_of(&self, label: &str) -> Vec<Instant> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.label == label)
            .map(|l| l.at)
            .collect()
    }

    fn alerts(&self) -> Vec<(String, String)> {
        self.alerts.lock().unwrap().clone()
    }
}

fn fail(msg: &str) -> DispatchError {
    DispatchError::Plugin(lar_plugin_api::PluginError::BadData(msg.into()))
}

/// Newtype so the orphan rule lets the test implement the dispatcher for the house.
struct Dispatch(Arc<House>);

#[async_trait]
impl ActionDispatcher for Dispatch {
    async fn call(&self, call: ActionCall) -> Result<Value, DispatchError> {
        let this = &self.0;
        let target = call.target.first().map(|t| t.as_str().to_owned());
        let action = format!("{}.{}", call.domain, call.name);
        let label = match (action.as_str(), target.as_deref()) {
            ("home_connect.refresh", _) => "refresh",
            ("switch.turn_on", _) => "turn_on",
            ("select.select_option", Some(PROGRAM)) => "select Auto 2",
            ("select.select_option", Some("select.dryer_operation")) => "dryer start",
            ("button.press", _) => "button.press",
            ("lg_thinq.refresh", _) => "lg refresh",
            ("notify.pushover", _) => "notify",
            _ => return Err(DispatchError::UnknownAction(action)),
        };
        this.log.lock().unwrap().push(Logged {
            label: label.into(),
            at: Instant::now(),
        });
        let cfg = &this.cfg;
        match label {
            "refresh" if cfg.refresh_fails => {
                this.sm.mark_unavailable(&[id(OP), id(POWER), id(PROGRAM)]);
                Err(fail("Home Connect: refresh failed"))
            }
            "turn_on" => {
                this.later(3, POWER, "on");
                if cfg.power_errors {
                    Err(fail("HomeAppliance did not respond in time"))
                } else {
                    Ok(Value::Null)
                }
            }
            "select Auto 2" => {
                if cfg.door_open {
                    Err(fail("SDK.Error.WrongDoorState: door is open"))
                } else {
                    this.later(2, OP, "run");
                    Ok(Value::Null)
                }
            }
            "button.press" => {
                if this.sm.get(OP).is_some_and(|s| s.state == "pause") {
                    this.later(1, OP, "run");
                }
                Ok(Value::Null)
            }
            "dryer start" => {
                if cfg.dryer_starts {
                    this.later(10, DRYER_STATUS, "running");
                }
                Ok(Value::Null)
            }
            "notify" => {
                let d = &call.data;
                let text = |k: &str| d[k].as_str().unwrap_or_default().to_owned();
                this.alerts
                    .lock()
                    .unwrap()
                    .push((text("title"), text("message")));
                assert_eq!(d["priority"], 1);
                if cfg.notify_fails {
                    Err(fail("Pushover is down"))
                } else {
                    Ok(Value::Null)
                }
            }
            _ => Ok(Value::Null),
        }
    }
}

struct Rig {
    clock: Arc<FakeClock>,
    house: Arc<House>,
    runner: Arc<Runner>,
}

async fn rig_at(base: Timestamp, cfg: Cfg) -> Rig {
    let clock = FakeClock::new(base);
    let bus = Bus::new();
    let sm = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
    let house = House::new(sm.clone(), cfg);
    let (autos, scripts) = load();
    let runner = Runner::start(
        autos,
        scripts,
        RunnerDeps {
            clock: clock.clone(),
            tz: jiff::tz::TimeZone::get("America/Los_Angeles").unwrap(),
            states: sm,
            bus,
            dispatcher: Arc::new(Dispatch(house.clone())),
            kv: Arc::new(MemoryKv::default()),
            location: None,
            catch_up: Duration::from_secs(30 * 60),
            redact: Redactor::default(),
            cancel: CancellationToken::new(),
        },
    )
    .await
    .unwrap();
    Rig {
        clock,
        house,
        runner,
    }
}

/// 14:00 in Los Angeles on 2026-11-07, so the 00:00 trigger is hours away.
fn afternoon() -> Timestamp {
    "2026-11-07T22:00:00Z".parse().unwrap()
}

async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

/// Runs the automation once by hand and waits for it.
async fn run(cfg: Cfg) -> (Rig, Arc<RunRecord>) {
    let rig = rig_at(afternoon(), cfg).await;
    let rec = rig.runner.run_now("midnight_tasks").await.unwrap();
    settle().await;
    (rig, rec)
}

fn expect(calls: &[&str]) -> Vec<String> {
    calls.iter().map(|s| (*s).to_owned()).collect()
}

fn dishwasher_alert() -> (String, String) {
    (DISHWASHER_TITLE.into(), DISHWASHER_MSG.into())
}

fn dryer_alert() -> (String, String) {
    (DRYER_TITLE.into(), DRYER_MSG.into())
}

fn step<'a>(rec: &'a RunRecord, path: &str) -> &'a lar_plugin_api::StepTrace {
    rec.steps
        .iter()
        .find(|s| s.path == path)
        .unwrap_or_else(|| {
            let paths: Vec<_> = rec.steps.iter().map(|s| s.path.as_str()).collect();
            panic!("no step {path}; have {paths:#?}")
        })
}

#[tokio::test(start_paused = true)]
async fn s1_ready_dishwasher_and_dryer_start() {
    let (rig, rec) = run(Cfg::ready()).await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "turn_on",
            "select Auto 2",
            "lg refresh",
            "dryer start"
        ])
    );
    assert!(rig.house.alerts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn s2_already_running_skips_the_dishwasher() {
    let (rig, rec) = run(Cfg {
        dishwasher: "run",
        ..Cfg::ready()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&["refresh", "lg refresh", "dryer start"])
    );
    assert!(rig.house.alerts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn s3_paused_dishwasher_is_resumed() {
    let (rig, rec) = run(Cfg {
        dishwasher: "pause",
        ..Cfg::ready()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "turn_on",
            "button.press",
            "lg refresh",
            "dryer start"
        ])
    );
    assert!(rig.house.alerts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn s4_door_open_alerts_after_three_tries() {
    let (rig, rec) = run(Cfg {
        door_open: true,
        ..Cfg::ready()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "turn_on",
            "select Auto 2",
            "turn_on",
            "select Auto 2",
            "turn_on",
            "select Auto 2",
            "notify",
            "lg refresh",
            "dryer start",
        ])
    );
    assert_eq!(rig.house.alerts(), [dishwasher_alert()]);

    // The alert came at least 120 s after the script's last 30 s wait began, and the
    // automation's own wait lasted its full timeout.
    let last_select = *rig.house.times_of("select Auto 2").last().unwrap();
    let notify = rig.house.times_of("notify")[0];
    assert!(notify - last_select >= Duration::from_secs(30 + 120));
    assert!(step(&rec, "actions/1").duration_ms >= 120_000);

    // Trace: three repeat passes, then the alert.
    let pass3 = "actions/0/script.run_dishwasher/sequence/2/repeat[3]/sequence/";
    assert!(
        rec.steps.iter().any(|s| s.path.starts_with(pass3)),
        "{rec:#?}"
    );
    assert_eq!(step(&rec, "actions/2/then/0").result, StepResult::Ok);
}

#[tokio::test(start_paused = true)]
async fn s5_power_on_error_is_continued() {
    let (rig, rec) = run(Cfg {
        power_errors: true,
        ..Cfg::ready()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "turn_on",
            "select Auto 2",
            "lg refresh",
            "dryer start"
        ])
    );
    assert!(rig.house.alerts().is_empty());
    let turn_on = step(
        &rec,
        "actions/0/script.run_dishwasher/sequence/2/repeat[1]/sequence/0",
    );
    assert!(
        matches!(turn_on.result, StepResult::ErrorContinued(_)),
        "{turn_on:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn s6_refresh_failure_alerts_and_the_dryer_still_starts() {
    let (rig, rec) = run(Cfg {
        refresh_fails: true,
        ..Cfg::ready()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&["refresh", "notify", "lg refresh", "dryer start"])
    );
    assert_eq!(rig.house.alerts(), [dishwasher_alert()]);
    assert!(matches!(
        step(&rec, "actions/0").result,
        StepResult::ErrorContinued(_)
    ));
}

#[tokio::test(start_paused = true)]
async fn s7_dryer_remote_start_off_does_nothing_to_the_dryer() {
    let (rig, rec) = run(Cfg {
        dryer_remote: "off",
        ..Cfg::ready()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&["refresh", "turn_on", "select Auto 2", "lg refresh"])
    );
    assert!(rig.house.alerts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn s8_dryer_that_never_starts_alerts_after_two_minutes() {
    let (rig, rec) = run(Cfg {
        dryer_starts: false,
        ..Cfg::ready()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "turn_on",
            "select Auto 2",
            "lg refresh",
            "dryer start",
            "notify",
        ])
    );
    assert_eq!(rig.house.alerts(), [dryer_alert()]);
    let start = rig.house.times_of("dryer start")[0];
    let notify = rig.house.times_of("notify")[0];
    assert!(notify - start >= Duration::from_secs(120));
}

#[tokio::test(start_paused = true)]
async fn s9_door_open_and_pushover_down_still_finishes() {
    let (rig, rec) = run(Cfg {
        door_open: true,
        notify_fails: true,
        ..Cfg::ready()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "turn_on",
            "select Auto 2",
            "turn_on",
            "select Auto 2",
            "turn_on",
            "select Auto 2",
            "notify",
            "lg refresh",
            "dryer start",
        ])
    );
    assert_eq!(rig.house.alerts(), [dishwasher_alert()]);
    assert!(matches!(
        step(&rec, "actions/2/then/0").result,
        StepResult::ErrorContinued(_)
    ));
}

#[tokio::test(start_paused = true)]
async fn s10_second_run_while_running_is_refused() {
    let rig = rig_at(afternoon(), Cfg::ready()).await;
    let first = {
        let runner = rig.runner.clone();
        tokio::spawn(async move { runner.run_now("midnight_tasks").await })
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    settle().await;
    let second = rig.runner.run_now("midnight_tasks").await;
    assert!(
        matches!(second, Err(RunError::AlreadyRunning(_))),
        "{second:?}"
    );

    let rec = first.await.unwrap().unwrap();
    assert_eq!(rec.outcome, RunOutcome::Ok);
    // Only the first run touched the house.
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "turn_on",
            "select Auto 2",
            "lg refresh",
            "dryer start"
        ])
    );
    assert!(rig.house.alerts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn s11_time_trigger_fires_at_local_midnight() {
    // 23:55 PST on Nov 7 (DST ended on Nov 1); midnight is 08:00Z.
    let base: Timestamp = "2026-11-08T07:55:00Z".parse().unwrap();
    let rig = rig_at(base, Cfg::ready()).await;
    let midnight: Timestamp = "2026-11-08T08:00:00Z".parse().unwrap();
    assert_eq!(rig.runner.automations()[0].next_fire, Some(midnight));

    tokio::time::sleep(Duration::from_secs(5 * 60 + 1)).await;
    settle().await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    settle().await;

    let runs = rig.runner.recent_runs("midnight_tasks").await;
    assert_eq!(runs.len(), 1, "{runs:#?}");
    let rec = &runs[0];
    assert_eq!(rec.scheduled, Some(midnight));
    assert_eq!(rec.trigger, "time 00:00:00");
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert!(rec.started >= midnight && rec.started <= rig.clock.now());
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "turn_on",
            "select Auto 2",
            "lg refresh",
            "dryer start"
        ])
    );
}
