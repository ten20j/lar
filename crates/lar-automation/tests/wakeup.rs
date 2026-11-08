//! Golden test of Wakeup (Phase 2, card G): the real `dev/live-config/automations/wakeup.yaml`
//! runs against a simulated house (a real `StateMachine` plus a fake dispatcher that acts like
//! two Dyson heaters and ntfy), under paused time.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use lar_automation::{RunError, Runner, RunnerDeps};
use lar_config::{Automation, load_automation_file};
use lar_core::{
    ActionDispatcher, Bus, Clock, DispatchError, FakeClock, MemoryKv, StateMachine, StateReader,
};
use lar_plugin_api::{
    ActionCall, Attributes, EntityId, Redactor, RunOutcome, RunRecord, StepResult,
};
use serde_json::Value;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const EVELYN: &str = "climate.evelyn_s_room";
const OFFICE: &str = "climate.office";

fn load() -> Vec<Automation> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dev/live-config/automations/wakeup.yaml");
    vec![load_automation_file(&path).unwrap()]
}

/// How one heater answers `set_hvac_mode`.
#[derive(Clone, Copy, PartialEq)]
enum Heater {
    /// Turns off 1 s after the command.
    Obeys,
    /// Accepts the command and does nothing.
    Ignores,
    /// Errors on the first attempt, then obeys.
    ErrorsOnce,
    /// Always errors.
    AlwaysErrors,
}

#[derive(Clone)]
struct Cfg {
    evelyn_start: &'static str,
    office_start: &'static str,
    evelyn: Heater,
    office: Heater,
    refresh_fails: bool,
    notify_fails: bool,
}

impl Cfg {
    fn heating() -> Cfg {
        Cfg {
            evelyn_start: "heat",
            office_start: "heat",
            evelyn: Heater::Obeys,
            office: Heater::Obeys,
            refresh_fails: false,
            notify_fails: false,
        }
    }
}

struct House {
    sm: Arc<StateMachine>,
    cfg: Cfg,
    log: Mutex<Vec<(String, Instant)>>,
    /// Targets of every `set_hvac_mode` call, in order.
    targets: Mutex<Vec<Vec<String>>>,
    attempts: Mutex<HashMap<String, u32>>,
    /// (title, message) of every `notify.ntfy` call.
    alerts: Mutex<Vec<(String, String)>>,
}

fn id(s: &str) -> EntityId {
    EntityId::new(s).unwrap()
}

fn fail(msg: &str) -> DispatchError {
    DispatchError::Plugin(lar_plugin_api::PluginError::BadData(msg.into()))
}

impl House {
    fn new(sm: Arc<StateMachine>, cfg: Cfg) -> Arc<House> {
        let h = Arc::new(House {
            sm,
            cfg: cfg.clone(),
            log: Mutex::new(Vec::new()),
            targets: Mutex::new(Vec::new()),
            attempts: Mutex::new(HashMap::new()),
            alerts: Mutex::new(Vec::new()),
        });
        h.put(EVELYN, cfg.evelyn_start);
        h.put(OFFICE, cfg.office_start);
        h
    }

    fn put(&self, entity: &str, state: &str) {
        self.sm.set(&id(entity), state, Attributes::new()).unwrap();
    }

    fn labels(&self) -> Vec<String> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .map(|l| l.0.clone())
            .collect()
    }

    fn times_of(&self, label: &str) -> Vec<Instant> {
        let log = self.log.lock().unwrap();
        log.iter().filter(|l| l.0 == label).map(|l| l.1).collect()
    }

    fn alerts(&self) -> Vec<(String, String)> {
        self.alerts.lock().unwrap().clone()
    }

    /// Handles one target of `set_hvac_mode`; `Err` names why it failed.
    fn handle_target(self: &Arc<Self>, entity: &str) -> Result<(), String> {
        let n = {
            let mut a = self.attempts.lock().unwrap();
            let n = a.entry(entity.to_owned()).or_insert(0);
            *n += 1;
            *n
        };
        let behaviour = if entity == EVELYN {
            self.cfg.evelyn
        } else {
            self.cfg.office
        };
        let obey = |h: &Arc<House>| {
            let h = h.clone();
            let entity = entity.to_owned();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(1)).await;
                h.put(&entity, "off");
            });
        };
        match behaviour {
            Heater::Obeys => obey(self),
            Heater::Ignores => {}
            Heater::ErrorsOnce if n == 1 => return Err(format!("{entity}: connection reset")),
            Heater::ErrorsOnce => obey(self),
            Heater::AlwaysErrors => return Err(format!("{entity}: not connected")),
        }
        Ok(())
    }
}

/// Newtype so the orphan rule lets the test implement the dispatcher for the house.
struct Dispatch(Arc<House>);

#[async_trait]
impl ActionDispatcher for Dispatch {
    async fn call(&self, call: ActionCall) -> Result<Value, DispatchError> {
        let this = &self.0;
        let action = format!("{}.{}", call.domain, call.name);
        let label = match action.as_str() {
            "dyson.refresh" => "refresh",
            "climate.set_hvac_mode" => "set_hvac_mode",
            "notify.ntfy" => "notify",
            _ => return Err(DispatchError::UnknownAction(action)),
        };
        this.log
            .lock()
            .unwrap()
            .push((label.into(), Instant::now()));
        match label {
            "refresh" if this.cfg.refresh_fails => Err(fail("Dyson: refresh failed")),
            "set_hvac_mode" => {
                assert_eq!(call.data["hvac_mode"], "off");
                let targets: Vec<String> =
                    call.target.iter().map(|t| t.as_str().to_owned()).collect();
                this.targets.lock().unwrap().push(targets.clone());
                // D19: handle every target, then report each failure.
                let errors: Vec<String> = targets
                    .iter()
                    .filter_map(|t| this.handle_target(t).err())
                    .collect();
                if errors.is_empty() {
                    Ok(Value::Null)
                } else {
                    Err(fail(&errors.join("; ")))
                }
            }
            "notify" => {
                let text = |k: &str| call.data[k].as_str().unwrap_or_default().to_owned();
                this.alerts
                    .lock()
                    .unwrap()
                    .push((text("title"), text("message")));
                assert_eq!(call.data["priority"], 4);
                if this.cfg.notify_fails {
                    Err(fail("ntfy is down"))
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
    let runner = Runner::start(
        load(),
        Vec::new(),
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

/// 14:00 in Los Angeles on 2026-11-07, so the 06:45 trigger is hours away.
fn afternoon() -> Timestamp {
    "2026-11-07T22:00:00Z".parse().unwrap()
}

async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

/// Runs Wakeup once by hand; also returns how long the run took on the paused clock.
async fn run(cfg: Cfg) -> (Rig, Arc<RunRecord>, Duration) {
    let rig = rig_at(afternoon(), cfg).await;
    let t0 = Instant::now();
    let rec = rig.runner.run_now("wakeup").await.unwrap();
    let took = t0.elapsed();
    settle().await;
    (rig, rec, took)
}

fn expect(calls: &[&str]) -> Vec<String> {
    calls.iter().map(|s| (*s).to_owned()).collect()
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

/// Every `set_hvac_mode` call must carry both heaters in one call.
fn assert_both_targets(house: &House) {
    for t in house.targets.lock().unwrap().iter() {
        assert_eq!(t, &[EVELYN.to_owned(), OFFICE.to_owned()]);
    }
}

#[tokio::test(start_paused = true)]
async fn s1_both_heating_and_obeying() {
    let (rig, rec, took) = run(Cfg::heating()).await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(rig.house.labels(), expect(&["refresh", "set_hvac_mode"]));
    assert_both_targets(&rig.house);
    assert!(rig.house.alerts().is_empty());
    assert!(took <= Duration::from_secs(5), "{took:?}");
}

#[tokio::test(start_paused = true)]
async fn s2_already_off_is_set_once() {
    let (rig, rec, _) = run(Cfg {
        evelyn_start: "off",
        office_start: "off",
        ..Cfg::heating()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(rig.house.labels(), expect(&["refresh", "set_hvac_mode"]));
    assert!(rig.house.alerts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn s3_cool_counts_as_off() {
    let (rig, rec, _) = run(Cfg {
        evelyn_start: "cool",
        office_start: "cool",
        evelyn: Heater::Ignores,
        office: Heater::Ignores,
        ..Cfg::heating()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(rig.house.labels(), expect(&["refresh", "set_hvac_mode"]));
    assert!(rig.house.alerts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn s4_office_ignores_every_command() {
    let (rig, rec, _) = run(Cfg {
        office: Heater::Ignores,
        ..Cfg::heating()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "set_hvac_mode",
            "set_hvac_mode",
            "set_hvac_mode",
            "notify"
        ])
    );
    assert_both_targets(&rig.house);
    let alerts = rig.house.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert_eq!(alerts[0].0, "🔥 Heater still on");
    assert!(alerts[0].1.contains("office: heat"), "{}", alerts[0].1);
    assert!(
        alerts[0].1.contains("Evelyn's room: off"),
        "{}",
        alerts[0].1
    );
    let first_set = rig.house.times_of("set_hvac_mode")[0];
    assert!(rig.house.times_of("notify")[0] - first_set >= Duration::from_secs(90));
}

#[tokio::test(start_paused = true)]
async fn s5_office_errors_once_then_obeys() {
    let (rig, rec, _) = run(Cfg {
        office: Heater::ErrorsOnce,
        ..Cfg::heating()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&["refresh", "set_hvac_mode", "set_hvac_mode"])
    );
    assert!(rig.house.alerts().is_empty());
    let first = step(&rec, "actions/1/repeat[1]/sequence/0");
    assert!(
        matches!(first.result, StepResult::ErrorContinued(_)),
        "{first:?}"
    );
    let second = step(&rec, "actions/1/repeat[2]/sequence/0");
    assert_eq!(second.result, StepResult::Ok);
}

#[tokio::test(start_paused = true)]
async fn s6_unavailable_office_is_not_success() {
    let (rig, rec, _) = run(Cfg {
        office_start: "unavailable",
        office: Heater::AlwaysErrors,
        ..Cfg::heating()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "set_hvac_mode",
            "set_hvac_mode",
            "set_hvac_mode",
            "notify"
        ])
    );
    let alerts = rig.house.alerts();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].1.contains("office: unavailable"),
        "{}",
        alerts[0].1
    );
    // Evelyn's heater was still handled on every call despite office's error (D19).
    assert_eq!(rig.house.sm.get(EVELYN).unwrap().state, "off");
}

#[tokio::test(start_paused = true)]
async fn s7_refresh_failure_is_continued() {
    let (rig, rec, _) = run(Cfg {
        refresh_fails: true,
        ..Cfg::heating()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(rig.house.labels(), expect(&["refresh", "set_hvac_mode"]));
    assert!(rig.house.alerts().is_empty());
    assert!(matches!(
        step(&rec, "actions/0").result,
        StepResult::ErrorContinued(_)
    ));
}

#[tokio::test(start_paused = true)]
async fn s8_ntfy_failure_still_finishes() {
    let (rig, rec, _) = run(Cfg {
        office: Heater::Ignores,
        notify_fails: true,
        ..Cfg::heating()
    })
    .await;
    assert_eq!(rec.outcome, RunOutcome::Ok);
    assert_eq!(
        rig.house.labels(),
        expect(&[
            "refresh",
            "set_hvac_mode",
            "set_hvac_mode",
            "set_hvac_mode",
            "notify"
        ])
    );
    assert_eq!(rig.house.alerts().len(), 1);
    assert!(matches!(
        step(&rec, "actions/2/then/0").result,
        StepResult::ErrorContinued(_)
    ));
}

#[tokio::test(start_paused = true)]
async fn s9_second_run_while_running_is_refused() {
    let rig = rig_at(
        afternoon(),
        Cfg {
            office: Heater::Ignores,
            ..Cfg::heating()
        },
    )
    .await;
    let first = {
        let runner = rig.runner.clone();
        tokio::spawn(async move { runner.run_now("wakeup").await })
    };
    tokio::time::sleep(Duration::from_secs(5)).await;
    settle().await;
    let second = rig.runner.run_now("wakeup").await;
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
            "set_hvac_mode",
            "set_hvac_mode",
            "set_hvac_mode",
            "notify"
        ])
    );
}

#[tokio::test(start_paused = true)]
async fn s10_time_trigger_follows_local_time_across_dst() {
    // 05:00 PDT on 2026-10-31; 06:45 PDT is 13:45Z.
    let base: Timestamp = "2026-10-31T12:00:00Z".parse().unwrap();
    let rig = rig_at(base, Cfg::heating()).await;
    let first: Timestamp = "2026-10-31T13:45:00Z".parse().unwrap();
    let second: Timestamp = "2026-11-01T14:45:00Z".parse().unwrap();
    assert_eq!(rig.runner.automations()[0].next_fire, Some(first));

    // Sleep to just past 13:45Z, then past 14:45Z the next day (DST ended that morning).
    tokio::time::sleep(Duration::from_secs(105 * 60 + 1)).await;
    settle().await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    settle().await;
    assert_eq!(rig.runner.recent_runs("wakeup").await.len(), 1);
    assert_eq!(rig.runner.automations()[0].next_fire, Some(second));

    let to_second = second.duration_since(rig.clock.now());
    tokio::time::sleep(Duration::try_from(to_second).unwrap() + Duration::from_secs(60)).await;
    settle().await;

    let mut runs = rig.runner.recent_runs("wakeup").await;
    runs.sort_by_key(|r| r.started);
    assert_eq!(runs.len(), 2, "{runs:#?}");
    assert_eq!(runs[0].scheduled, Some(first));
    assert_eq!(runs[1].scheduled, Some(second));
    assert!(runs.iter().all(|r| r.outcome == RunOutcome::Ok));
    assert_eq!(runs[0].trigger, "time 06:45:00");
}
