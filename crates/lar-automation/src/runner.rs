//! The automation runner: arms triggers, applies modes and conditions, executes runs, records traces.
//!
//! One task per automation receives its triggers' events and decides, in order: too late (missed),
//! conditions, mode. Runs themselves execute in their own tasks so that a slow run never blocks
//! the next event. Phase 0's timer loop lives in `trigger/timer.rs`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use lar_config::{Automation, Condition, DurationSpec, Mode, Script, Step, StepKind, Trigger};
use lar_core::{ActionDispatcher, Bus, Clock, Kv, StateMachine, StateReader, SystemClock};
use lar_plugin_api::{
    AutomationInfo, EntityId, Event, Redactor, RunOutcome, RunRecord, RunSummary,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::condition::{self, EvalCtx};
use crate::exec::{ExecDeps, Executor, Flow, Scope, ScriptHost, StepError, Trace};
use crate::scripts::{Admission, Gate, Permit, Scripts};
use crate::template::Templates;
use crate::trigger::{self, ArmCtx, Location, NextSlot, TriggerEvent};
use crate::vars::Vars;

/// How many records of each automation are kept.
const KEEP_RUNS: usize = 10 * 2;
/// Events a trigger may have waiting for its automation.
const EVENT_QUEUE: usize = 64;
/// How long shutdown waits for runs and triggers to end.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);

/// Why a run could not be started.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    /// No automation has this id.
    #[error("unknown automation {0:?}")]
    UnknownAutomation(String),
    /// No script has this id.
    #[error("unknown script {0:?}")]
    UnknownScript(String),
    /// The automation or script is busy and its mode does not allow another run.
    #[error("{0:?} is already running")]
    AlreadyRunning(String),
}

/// What the runner needs from the rest of the program.
pub struct RunnerDeps {
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// The home time zone.
    pub tz: TimeZone,
    /// Current states.
    pub states: Arc<dyn StateReader>,
    /// Where `AutomationRan` events go, and state changes come from.
    pub bus: Bus,
    /// Where actions go.
    pub dispatcher: Arc<dyn ActionDispatcher>,
    /// Run traces and last-fire deadlines are saved here.
    pub kv: Arc<dyn Kv>,
    /// The home's position, if configured.
    pub location: Option<Location>,
    /// How late a timed trigger may still run (`lar.catch_up`).
    pub catch_up: Duration,
    /// Scrubs secrets out of traces.
    pub redact: Redactor,
    /// Cancelled at shutdown.
    pub cancel: CancellationToken,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One automation's runtime parts.
struct Auto {
    def: Automation,
    gate: Arc<Gate>,
    nexts: Vec<NextSlot>,
}

/// Why and how a run starts.
struct RunMeta {
    trigger: String,
    scheduled: Option<Timestamp>,
    vars: Value,
}

/// State shared by the runner's tasks.
struct Shared {
    clock: Arc<dyn Clock>,
    tz: TimeZone,
    states: Arc<dyn StateReader>,
    bus: Bus,
    kv: Arc<dyn Kv>,
    catch_up: SignedDuration,
    redact: Redactor,
    cancel: CancellationToken,
    exec: Arc<Executor>,
    scripts: Arc<Scripts>,
    /// Newest first, at most [`KEEP_RUNS`]; keyed by automation id or `script.<id>`.
    histories: BTreeMap<String, Mutex<VecDeque<Arc<RunRecord>>>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// Runs executing now, keyed like `histories`; removed when the run is recorded.
    live: Mutex<BTreeMap<String, LiveEntry>>,
}

/// A run in progress.
struct LiveEntry {
    alias: Option<String>,
    trigger: String,
    started: Timestamp,
    trace: Trace,
}

/// A snapshot of a run in progress, for the UI.
#[derive(Clone, Debug)]
pub struct LiveRun {
    /// The automation id (or `script.<id>`).
    pub automation: String,
    /// The automation's alias.
    pub alias: Option<String>,
    /// What started it, for example `manual`.
    pub trigger: String,
    /// When it began.
    pub started: Timestamp,
    /// Steps finished so far, in order.
    pub steps: Vec<lar_plugin_api::StepTrace>,
    /// Steps executing right now.
    pub running: Vec<crate::exec::RunningStep>,
}

/// Owns every automation's triggers and runs.
pub struct Runner {
    shared: Arc<Shared>,
    autos: BTreeMap<String, Arc<Auto>>,
}

impl Runner {
    /// Used by `lar check`. Returns one message per problem, each prefixed with the automation id
    /// (or `script.<id>` for a script).
    pub fn validate(
        automations: &[Automation],
        scripts: &[Script],
        location: Option<&Location>,
    ) -> Result<(), Vec<String>> {
        // Templates are only compiled here, so the clock and states are never consulted.
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let templates = Templates::new(
            clock.clone(),
            TimeZone::UTC,
            Arc::new(StateMachine::new(Bus::new(), clock)),
        );
        let script_ids: BTreeSet<&str> = scripts.iter().map(|s| s.id.as_str()).collect();
        let mut out = Vec::new();

        let mut seen = BTreeSet::new();
        for a in automations {
            if !seen.insert(a.id.as_str()) {
                out.push(format!("{}: duplicate automation id", a.id));
            }
            let who = a.id.as_str();
            for (i, t) in a.triggers.iter().enumerate() {
                for p in trigger::validate(t, location) {
                    out.push(format!("{who}: triggers/{i}: {p}"));
                }
            }
            for (i, c) in a.conditions.iter().enumerate() {
                for p in condition::validate(c, &templates) {
                    out.push(format!("{who}: conditions/{i}: {p}"));
                }
            }
            check_steps(
                &a.actions,
                "actions",
                who,
                &templates,
                &script_ids,
                &mut out,
            );
        }
        let mut seen = BTreeSet::new();
        for s in scripts {
            let who = format!("script.{}", s.id);
            if !seen.insert(s.id.as_str()) {
                out.push(format!("{who}: duplicate script id"));
            }
            check_steps(
                &s.sequence,
                "sequence",
                &who,
                &templates,
                &script_ids,
                &mut out,
            );
        }
        if out.is_empty() { Ok(()) } else { Err(out) }
    }

    /// Validates, arms every trigger and returns once they are all armed.
    pub async fn start(
        automations: Vec<Automation>,
        scripts: Vec<Script>,
        deps: RunnerDeps,
    ) -> Result<Arc<Runner>, Vec<String>> {
        Self::validate(&automations, &scripts, deps.location.as_ref())?;
        let cancel = deps.cancel.child_token();
        let templates = Arc::new(Templates::new(
            deps.clock.clone(),
            deps.tz.clone(),
            deps.states.clone(),
        ));
        let exec = Executor::new(ExecDeps {
            clock: deps.clock.clone(),
            tz: deps.tz.clone(),
            states: deps.states.clone(),
            bus: deps.bus.clone(),
            dispatcher: deps.dispatcher.clone(),
            templates: templates.clone(),
            redact: deps.redact.clone(),
        });
        let scripts = Scripts::new(scripts, exec.clone());
        let host: Arc<dyn ScriptHost> = scripts.clone();
        exec.set_script_host(Arc::downgrade(&host));
        drop(host);

        let mut histories = BTreeMap::new();
        let keys = automations
            .iter()
            .map(|a| a.id.clone())
            .chain(scripts.ids().map(|id| format!("script.{id}")));
        for key in keys {
            let loaded = load_history(&*deps.kv, &key).await;
            histories.insert(key, Mutex::new(loaded));
        }

        let shared = Arc::new(Shared {
            clock: deps.clock.clone(),
            tz: deps.tz.clone(),
            states: deps.states.clone(),
            bus: deps.bus.clone(),
            kv: deps.kv.clone(),
            catch_up: SignedDuration::try_from(deps.catch_up).unwrap_or(SignedDuration::MAX),
            redact: deps.redact.clone(),
            cancel: cancel.clone(),
            exec,
            scripts,
            histories,
            tasks: Mutex::new(Vec::new()),
            live: Mutex::new(BTreeMap::new()),
        });

        let mut autos = BTreeMap::new();
        let mut problems = Vec::new();
        let mut starts = Vec::new();
        for def in automations {
            let (tx, rx) = mpsc::channel(EVENT_QUEUE);
            let ctx = ArmCtx {
                automation: def.id.clone(),
                clock: deps.clock.clone(),
                tz: deps.tz.clone(),
                states: deps.states.clone(),
                bus: deps.bus.clone(),
                templates: templates.clone(),
                kv: deps.kv.clone(),
                location: deps.location,
                cancel: cancel.clone(),
            };
            let mut nexts = Vec::new();
            for (idx, t) in def.triggers.iter().enumerate() {
                let slot = NextSlot::default();
                nexts.push(slot.clone());
                if let Err(e) = trigger::arm(t, idx, &ctx, tx.clone(), slot).await {
                    problems.push(format!("{}: triggers/{idx}: {e}", def.id));
                }
            }
            // Start triggers fire only after every automation is armed (see `trigger::start`).
            for (idx, t) in def.triggers.iter().enumerate() {
                if matches!(t, Trigger::Start { .. }) && trigger::common(t).enabled {
                    starts.push((tx.clone(), trigger::start::event(t, idx, deps.clock.now())));
                }
            }
            drop(tx);
            let last_fire = read_last_fire(&*deps.kv, &def.id).await;
            let auto = Arc::new(Auto {
                gate: Gate::new(def.mode, def.max),
                nexts,
                def,
            });
            autos.insert(auto.def.id.clone(), auto.clone());
            let s = shared.clone();
            shared.spawn(async move { s.automation_task(auto, rx, last_fire).await });
        }
        if !problems.is_empty() {
            cancel.cancel();
            return Err(problems);
        }
        for (tx, ev) in starts {
            // A closed channel means shutdown began; nothing to run then.
            let _ = tx.send(ev).await;
        }
        Ok(Arc::new(Runner { shared, autos }))
    }

    /// Runs one automation now, skipping its triggers and conditions (as HA's "Run" does) but not
    /// its mode, and waits for it.
    pub async fn run_now(&self, id: &str) -> Result<Arc<RunRecord>, RunError> {
        let auto = self
            .autos
            .get(id)
            .ok_or_else(|| RunError::UnknownAutomation(id.to_owned()))?;
        let busy = || RunError::AlreadyRunning(id.to_owned());
        let cancel = &self.shared.cancel;
        let permit = match auto.gate.admit(cancel) {
            Admission::Run(p) => p,
            Admission::Wait(w) => w.wait(cancel).await.ok_or_else(busy)?,
            Admission::Skip => return Err(busy()),
        };
        let meta = RunMeta {
            trigger: "manual".into(),
            scheduled: None,
            vars: json!({"platform": "manual"}),
        };
        Ok(self.shared.run_automation(auto, meta, permit).await)
    }

    /// Runs a script now with the given fields, and waits for it.
    pub async fn run_script(
        &self,
        id: &str,
        fields: serde_json::Map<String, Value>,
    ) -> Result<Arc<RunRecord>, RunError> {
        let sh = &self.shared;
        let entry = sh
            .scripts
            .entry(id)
            .ok_or_else(|| RunError::UnknownScript(id.to_owned()))?;
        let busy = || RunError::AlreadyRunning(format!("script.{id}"));
        let permit = match entry.gate.admit(&sh.cancel) {
            Admission::Run(p) => p,
            Admission::Wait(w) => w.wait(&sh.cancel).await.ok_or_else(busy)?,
            Admission::Skip => return Err(busy()),
        };
        let started = sh.clock.now();
        let trace = Trace::default();
        sh.set_live(
            &format!("script.{id}"),
            entry.def.alias.clone(),
            "manual",
            started,
            &trace,
        );
        // Depth 1: a script run on its own is already one script deep.
        let res = sh
            .scripts
            .run_body(
                entry,
                fields,
                trace.clone(),
                permit.ctl.cancel.clone(),
                1,
                "sequence",
            )
            .await;
        let outcome = sh.outcome_of(res, &permit);
        drop(permit);
        let key = format!("script.{id}");
        Ok(sh.record(
            &key,
            entry.def.alias.clone(),
            "manual".into(),
            None,
            started,
            outcome,
            trace.snapshot(),
        ))
    }

    /// Every automation with its next fire and last run, sorted by id.
    pub fn automations(&self) -> Vec<AutomationInfo> {
        self.autos
            .values()
            .map(|a| AutomationInfo {
                id: a.def.id.clone(),
                alias: a.def.alias.clone(),
                mode: mode_name(a.def.mode).to_owned(),
                next_fire: a.nexts.iter().filter_map(NextSlot::get).min(),
                running: a.gate.running(),
                last_run: self.shared.history(&a.def.id).first().map(|r| RunSummary {
                    started: r.started,
                    finished: r.finished,
                    outcome: r.outcome.clone(),
                }),
            })
            .collect()
    }

    /// The run of `id` (an automation, or `script.<id>`) executing now, if any.
    pub fn live_run(&self, id: &str) -> Option<LiveRun> {
        let live = lock(&self.shared.live);
        let e = live.get(id)?;
        Some(LiveRun {
            automation: id.to_owned(),
            alias: e.alias.clone(),
            trigger: e.trigger.clone(),
            started: e.started,
            steps: e.trace.snapshot(),
            running: e.trace.running(),
        })
    }

    /// The saved runs of one automation (or `script.<id>`), newest first. They are loaded from
    /// storage at start, so they survive a restart.
    pub async fn recent_runs(&self, id: &str) -> Vec<RunRecord> {
        self.shared
            .history(id)
            .iter()
            .map(|r| RunRecord::clone(r))
            .collect()
    }

    /// Cancels everything and waits up to 5 s for runs and triggers to end.
    pub async fn shutdown(&self) {
        self.shared.cancel.cancel();
        let handles: Vec<_> = std::mem::take(&mut *lock(&self.shared.tasks));
        let wait = async {
            for h in handles {
                // A panicked task has nothing more to wait for.
                drop(h.await);
            }
        };
        if tokio::time::timeout(SHUTDOWN_WAIT, wait).await.is_err() {
            tracing::warn!("runner shutdown timed out; abandoning tasks");
        }
    }
}

impl Shared {
    fn spawn(&self, fut: impl Future<Output = ()> + Send + 'static) {
        let h = tokio::spawn(fut);
        let mut tasks = lock(&self.tasks);
        tasks.retain(|h| !h.is_finished());
        tasks.push(h);
    }

    fn history(&self, key: &str) -> Vec<Arc<RunRecord>> {
        self.histories
            .get(key)
            .map(|h| lock(h).iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Builds, stores and announces one record.
    #[allow(clippy::too_many_arguments)]
    fn record(
        &self,
        key: &str,
        alias: Option<String>,
        trigger: String,
        scheduled: Option<Timestamp>,
        started: Timestamp,
        outcome: RunOutcome,
        steps: Vec<lar_plugin_api::StepTrace>,
    ) -> Arc<RunRecord> {
        lock(&self.live).remove(key);
        let rec = Arc::new(RunRecord {
            id: format!("{key}@{}", started.as_millisecond()),
            automation: key.to_owned(),
            alias,
            trigger: self.redact.apply(&trigger),
            scheduled,
            started,
            finished: self.clock.now(),
            outcome: self.redact_outcome(outcome),
            steps,
        });
        if let Some(h) = self.histories.get(key) {
            let mut q = lock(h);
            q.push_front(rec.clone());
            q.truncate(KEEP_RUNS);
            let all: Vec<&RunRecord> = q.iter().map(|r| &**r).collect();
            match serde_json::to_vec(&all) {
                Ok(bytes) => self.kv.put(&format!("lar/runs/{key}"), bytes),
                Err(e) => tracing::warn!(automation = key, "cannot save runs: {e}"),
            }
        }
        self.bus.send(Event::AutomationRan {
            record: rec.clone(),
        });
        rec
    }

    fn set_live(
        &self,
        key: &str,
        alias: Option<String>,
        trigger: &str,
        started: Timestamp,
        trace: &Trace,
    ) {
        lock(&self.live).insert(
            key.to_owned(),
            LiveEntry {
                alias,
                trigger: self.redact.apply(trigger),
                started,
                trace: trace.clone(),
            },
        );
    }

    fn redact_outcome(&self, o: RunOutcome) -> RunOutcome {
        let r = |s: String| self.redact.apply(&s);
        match o {
            RunOutcome::Stopped(s) => RunOutcome::Stopped(r(s)),
            RunOutcome::Failed(s) => RunOutcome::Failed(r(s)),
            RunOutcome::Missed(s) => RunOutcome::Missed(r(s)),
            RunOutcome::Cancelled(s) => RunOutcome::Cancelled(r(s)),
            other => other,
        }
    }

    fn outcome_of(&self, res: Result<Flow, StepError>, permit: &Permit) -> RunOutcome {
        match res {
            Ok(Flow::Next) => RunOutcome::Ok,
            Ok(Flow::Stop {
                reason,
                error: false,
            }) => RunOutcome::Stopped(reason),
            Ok(Flow::Stop {
                reason,
                error: true,
            })
            | Err(StepError::Failed(reason)) => RunOutcome::Failed(reason),
            Err(StepError::Cancelled) => {
                let why = if permit
                    .ctl
                    .restarted
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    "restarted"
                } else if self.cancel.is_cancelled() {
                    "shutdown"
                } else {
                    "cancelled"
                };
                RunOutcome::Cancelled(why.into())
            }
        }
    }

    /// Executes the actions and records the result. Holds `permit` until the record is saved.
    async fn run_automation(&self, auto: &Auto, meta: RunMeta, permit: Permit) -> Arc<RunRecord> {
        let started = self.clock.now();
        let trace = Trace::default();
        self.set_live(
            &auto.def.id,
            auto.def.alias.clone(),
            &meta.trigger,
            started,
            &trace,
        );
        let mut vars = Vars::new();
        vars.set("trigger", meta.vars);
        let mut scope = Scope {
            vars,
            trace: trace.clone(),
            cancel: permit.ctl.cancel.clone(),
            depth: 0,
        };
        let res = self
            .exec
            .run_sequence(&auto.def.actions, &mut scope, "actions")
            .await;
        let outcome = self.outcome_of(res, &permit);
        drop(permit);
        self.record(
            &auto.def.id,
            auto.def.alias.clone(),
            meta.trigger,
            meta.scheduled,
            started,
            outcome,
            trace.snapshot(),
        )
    }

    /// Records a run that never started (missed, or conditions false).
    fn record_unrun(&self, auto: &Auto, ev: &TriggerEvent, outcome: RunOutcome) {
        self.record(
            &auto.def.id,
            auto.def.alias.clone(),
            ev.summary.clone(),
            ev.scheduled,
            self.clock.now(),
            outcome,
            Vec::new(),
        );
    }

    async fn automation_task(
        self: Arc<Self>,
        auto: Arc<Auto>,
        mut rx: mpsc::Receiver<TriggerEvent>,
        mut last_fire: Option<Timestamp>,
    ) {
        loop {
            let ev = tokio::select! {
                () = self.cancel.cancelled() => return,
                ev = rx.recv() => match ev { Some(ev) => ev, None => return },
            };
            self.handle_event(&auto, ev, &mut last_fire);
        }
    }

    fn handle_event(
        self: &Arc<Self>,
        auto: &Arc<Auto>,
        ev: TriggerEvent,
        last_fire: &mut Option<Timestamp>,
    ) {
        // Saved before anything else, so a crash mid-run never replays the same deadline.
        if let Some(s) = ev.scheduled
            && last_fire.is_none_or(|l| s > l)
        {
            *last_fire = Some(s);
            self.kv.put(
                &format!("lar/last_fire/{}", auto.def.id),
                s.to_string().into_bytes(),
            );
        }

        // 1. Lateness.
        if let Some(s) = ev.scheduled {
            let late = ev.fired_at.duration_since(s);
            if late > self.catch_up {
                let due = self.tz.to_datetime(s).strftime("%H:%M:%S").to_string();
                self.record_unrun(
                    auto,
                    &ev,
                    RunOutcome::Missed(format!("due at {due}, {} late", human(late))),
                );
                return;
            }
        }

        // 2. Conditions.
        let mut vars = Vars::new();
        vars.set("trigger", ev.vars.clone());
        let ctx = EvalCtx {
            states: &*self.states,
            templates: &self.exec.deps.templates,
            vars: &vars,
            now: self.clock.now(),
            tz: &self.tz,
        };
        match condition::evaluate_all(&auto.def.conditions, &ctx) {
            Ok(true) => {}
            Ok(false) => {
                self.record_unrun(auto, &ev, RunOutcome::ConditionsFalse);
                return;
            }
            Err(e) => {
                self.record_unrun(auto, &ev, RunOutcome::Failed(format!("condition: {e}")));
                return;
            }
        }

        // 3. Mode.
        let meta = RunMeta {
            trigger: ev.summary,
            scheduled: ev.scheduled,
            vars: ev.vars,
        };
        match auto.gate.admit(&self.cancel) {
            Admission::Run(permit) => {
                let (s, a) = (self.clone(), auto.clone());
                self.spawn(async move {
                    s.run_automation(&a, meta, permit).await;
                });
            }
            Admission::Wait(waiter) => {
                let (s, a) = (self.clone(), auto.clone());
                self.spawn(async move {
                    if let Some(permit) = waiter.wait(&s.cancel).await {
                        s.run_automation(&a, meta, permit).await;
                    }
                });
            }
            Admission::Skip => {
                tracing::warn!(
                    automation = %auto.def.id,
                    "already running (mode {}); trigger skipped",
                    mode_name(auto.def.mode)
                );
            }
        }
    }
}

fn mode_name(m: Mode) -> &'static str {
    match m {
        Mode::Single => "single",
        Mode::Restart => "restart",
        Mode::Queued => "queued",
        Mode::Parallel => "parallel",
    }
}

/// `3h05m10s`, `4m02s` or `9s`.
fn human(d: SignedDuration) -> String {
    let s = d.as_secs().max(0);
    let (h, m, s) = (s / 3600, s % 3600 / 60, s % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m{s:02}s"),
        _ => format!("{h}h{m:02}m{s:02}s"),
    }
}

async fn load_history(kv: &dyn Kv, key: &str) -> VecDeque<Arc<RunRecord>> {
    let path = format!("lar/runs/{key}");
    match kv.get(&path).await {
        Ok(Some(bytes)) => match serde_json::from_slice::<Vec<RunRecord>>(&bytes) {
            Ok(v) => v.into_iter().take(KEEP_RUNS).map(Arc::new).collect(),
            Err(e) => {
                tracing::warn!("ignoring bad {path}: {e}");
                VecDeque::new()
            }
        },
        Ok(None) => VecDeque::new(),
        Err(e) => {
            tracing::warn!("cannot read {path}: {e}");
            VecDeque::new()
        }
    }
}

async fn read_last_fire(kv: &dyn Kv, id: &str) -> Option<Timestamp> {
    let bytes = kv
        .get(&format!("lar/last_fire/{id}"))
        .await
        .ok()
        .flatten()?;
    std::str::from_utf8(&bytes).ok()?.trim().parse().ok()
}

// ---- validation helpers ----

fn check_template(
    out: &mut Vec<String>,
    t: &Templates,
    who: &str,
    path: &str,
    what: &str,
    s: &str,
) {
    if Templates::is_template(s)
        && let Err(e) = t.check(s)
    {
        out.push(format!("{who}: {path}: {what}: {e}"));
    }
}

fn check_value(out: &mut Vec<String>, t: &Templates, who: &str, path: &str, v: &Value) {
    match v {
        Value::String(s) => check_template(out, t, who, path, "data", s),
        Value::Array(a) => a.iter().for_each(|v| check_value(out, t, who, path, v)),
        Value::Object(o) => o.values().for_each(|v| check_value(out, t, who, path, v)),
        _ => {}
    }
}

fn check_duration(out: &mut Vec<String>, t: &Templates, who: &str, path: &str, d: &DurationSpec) {
    if let DurationSpec::Template(s) = d {
        check_template(out, t, who, path, "duration", s);
    }
}

fn check_conditions(
    out: &mut Vec<String>,
    t: &Templates,
    who: &str,
    path: &str,
    conds: &[Condition],
) {
    for c in conds {
        for p in condition::validate(c, t) {
            out.push(format!("{who}: {path}: {p}"));
        }
    }
}

/// Collects every static problem in `steps`: bad actions and targets, template syntax, and
/// calls to scripts that do not exist.
fn check_steps(
    steps: &[Step],
    prefix: &str,
    who: &str,
    t: &Templates,
    scripts: &BTreeSet<&str>,
    out: &mut Vec<String>,
) {
    for (i, step) in steps.iter().enumerate() {
        let path = format!("{prefix}/{i}");
        match &step.kind {
            StepKind::Call {
                action,
                target,
                data,
                ..
            } => {
                if let Some(id) = action.strip_prefix("script.") {
                    if !scripts.contains(id) {
                        out.push(format!("{who}: {path}: no script named {id:?}"));
                    }
                } else if action
                    .split_once('.')
                    .is_none_or(|(d, n)| d.is_empty() || n.is_empty())
                {
                    out.push(format!(
                        "{who}: {path}: action {action:?} must look like domain.name"
                    ));
                }
                for tg in target {
                    if Templates::is_template(tg) {
                        check_template(out, t, who, &path, "target", tg);
                    } else if let Err(e) = EntityId::new(tg) {
                        out.push(format!("{who}: {path}: invalid target {tg:?}: {e}"));
                    }
                }
                for v in data.values() {
                    check_value(out, t, who, &path, v);
                }
            }
            StepKind::Delay(d) => check_duration(out, t, who, &path, d),
            StepKind::WaitTemplate {
                template, timeout, ..
            } => {
                if let Err(e) = t.check(template) {
                    out.push(format!("{who}: {path}: wait template: {e}"));
                }
                if let Some(d) = timeout {
                    check_duration(out, t, who, &path, d);
                }
            }
            StepKind::Repeat {
                count,
                while_,
                until,
                sequence,
            } => {
                if let Some(c) = count {
                    check_template(out, t, who, &path, "count", c);
                }
                check_conditions(out, t, who, &path, while_);
                check_conditions(out, t, who, &path, until);
                check_steps(sequence, &format!("{path}/sequence"), who, t, scripts, out);
            }
            StepKind::If {
                conditions,
                then,
                else_,
            } => {
                check_conditions(out, t, who, &path, conditions);
                check_steps(then, &format!("{path}/then"), who, t, scripts, out);
                check_steps(else_, &format!("{path}/else"), who, t, scripts, out);
            }
            StepKind::Parallel(branches) => {
                for (j, b) in branches.iter().enumerate() {
                    check_steps(b, &format!("{path}/parallel/{j}"), who, t, scripts, out);
                }
            }
            StepKind::Stop { .. } => {}
            StepKind::Condition(c) => check_conditions(out, t, who, &path, std::slice::from_ref(c)),
        }
    }
}
