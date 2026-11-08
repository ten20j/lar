//! The timer loop and automation runner.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::Timestamp;
use lar_config::{Automation, StepKind, Trigger};
use lar_core::{ActionDispatcher, Bus, Clock, SystemClock};
use lar_plugin_api::{ActionCall, EntityId, Event, RunOutcome, RunRecord};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::schedule::{DailyAt, next_fire};
use crate::template::{Platform, Templates};

/// The longest the timer loop sleeps before re-reading the wall clock.
pub const MAX_SLEEP: Duration = Duration::from_secs(5 * 60);
/// How long after its deadline a run may still start. Later than this it is `missed`.
pub const CATCH_UP: Duration = Duration::from_secs(30 * 60);

/// Why a manual run failed.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    /// No automation has this id.
    #[error("unknown automation {0:?}")]
    UnknownAutomation(String),
    /// The automation is already running (mode `single`).
    #[error("automation {0:?} is already running")]
    AlreadyRunning(String),
    /// A step failed; the text says which and why.
    #[error("{0}")]
    Failed(String),
}

/// What the runner needs from the rest of the program.
pub struct RunnerDeps {
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// The home time zone.
    pub tz: jiff::tz::TimeZone,
    /// Where actions go.
    pub dispatcher: Arc<dyn ActionDispatcher>,
    /// Where `AutomationRan` events go.
    pub bus: Bus,
    /// Cancelled at shutdown.
    pub cancel: CancellationToken,
}

struct Entry {
    def: Automation,
    specs: Vec<DailyAt>,
    running: AtomicBool,
    next: Mutex<Timestamp>,
}

struct Shared {
    deps: RunnerDeps,
    templates: Templates,
    entries: BTreeMap<String, Arc<Entry>>,
}

/// Clears the running flag when a run ends, however it ends.
struct RunGuard(Arc<Entry>);

impl Drop for RunGuard {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::Release);
    }
}

impl Entry {
    fn try_begin(self: &Arc<Self>) -> Option<RunGuard> {
        self.running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| RunGuard(self.clone()))
    }

    /// Earliest deadline over all triggers strictly after `after`.
    fn next_after(&self, tz: &jiff::tz::TimeZone, after: Timestamp) -> Timestamp {
        self.specs
            .iter()
            .map(|s| next_fire(s, tz, after))
            .min()
            .unwrap_or(Timestamp::MAX)
    }
}

/// Parses the automation's triggers, returning one message per problem.
fn parse_specs(a: &Automation) -> (Vec<DailyAt>, Vec<String>) {
    let mut specs = Vec::new();
    let mut problems = Vec::new();
    for t in &a.triggers {
        // Phase 0 handles daily time triggers only; card S2/S1 replace this loop.
        let Trigger::Time { at, weekday, .. } = t else {
            problems.push(format!("{}: only time triggers are supported yet", a.id));
            continue;
        };
        for at in at {
            match DailyAt::parse(at, weekday) {
                Ok(s) => specs.push(s),
                Err(e) => problems.push(format!("{}: {e}", a.id)),
            }
        }
    }
    (specs, problems)
}

fn collect_strings<'a>(v: &'a serde_json::Value, out: &mut Vec<&'a str>) {
    match v {
        serde_json::Value::String(s) => out.push(s),
        serde_json::Value::Array(a) => a.iter().for_each(|x| collect_strings(x, out)),
        serde_json::Value::Object(o) => o.values().for_each(|x| collect_strings(x, out)),
        _ => {}
    }
}

fn split_action(action: &str) -> Option<(&str, &str)> {
    action
        .split_once('.')
        .filter(|(d, n)| !d.is_empty() && !n.is_empty())
}

fn validate_one(a: &Automation, templates: &Templates) -> (Vec<DailyAt>, Vec<String>) {
    let (specs, mut problems) = parse_specs(a);
    if a.triggers.is_empty() {
        problems.push(format!("{}: no triggers", a.id));
    }
    for (i, step) in a.actions.iter().enumerate() {
        let n = i + 1;
        let StepKind::Call {
            action,
            target,
            data,
            ..
        } = &step.kind
        else {
            problems.push(format!(
                "{}: action {n}: only action calls are supported yet",
                a.id
            ));
            continue;
        };
        if split_action(action).is_none() {
            problems.push(format!(
                "{}: action {n}: {action:?} is not of the form domain.name",
                a.id
            ));
        }
        for e in target {
            if let Err(err) = EntityId::new(e.clone()) {
                problems.push(format!("{}: action {n}: target {e:?}: {err}", a.id));
            }
        }
        let mut strings = Vec::new();
        for v in data.values() {
            collect_strings(v, &mut strings);
        }
        for s in strings {
            if let Err(err) = templates.check(s) {
                problems.push(format!("{}: action {n}: template {s:?}: {err}", a.id));
            }
        }
    }
    (specs, problems)
}

fn to_std(d: jiff::SignedDuration) -> Duration {
    Duration::try_from(d).unwrap_or(Duration::ZERO)
}

impl Shared {
    fn emit(
        &self,
        entry: &Entry,
        scheduled: Option<Timestamp>,
        started: Timestamp,
        outcome: RunOutcome,
        platform: Platform,
    ) {
        let record = RunRecord {
            id: format!("{}@{}", entry.def.id, started.as_millisecond()),
            automation: entry.def.id.clone(),
            alias: entry.def.alias.clone(),
            trigger: match platform {
                Platform::Time => "time".to_string(),
                Platform::Manual => "manual".to_string(),
            },
            scheduled,
            started,
            finished: self.deps.clock.now(),
            outcome,
            steps: Vec::new(),
        };
        self.deps.bus.send(Event::AutomationRan {
            record: Arc::new(record),
        });
    }

    async fn run_steps(&self, a: &Automation, platform: Platform) -> Result<(), String> {
        for (i, step) in a.actions.iter().enumerate() {
            let n = i + 1;
            let StepKind::Call {
                action,
                target: targets,
                data,
                ..
            } = &step.kind
            else {
                return Err(format!("action {n}: only action calls are supported yet"));
            };
            let fail = |e: String| format!("action {n} ({action}): {e}");
            let (domain, name) =
                split_action(action).ok_or_else(|| fail("not domain.name".into()))?;
            let mut target = Vec::new();
            for e in targets {
                target.push(EntityId::new(e.clone()).map_err(|e| fail(e.to_string()))?);
            }
            let data = self
                .templates
                .render_value(&serde_json::Value::Object(data.clone()), platform)
                .map_err(fail)?;
            let call = ActionCall {
                domain: domain.to_string(),
                name: name.to_string(),
                target,
                data,
            };
            self.deps
                .dispatcher
                .call(call)
                .await
                .map_err(|e| fail(e.to_string()))?;
        }
        Ok(())
    }

    /// Runs the steps, then emits the event.
    async fn execute(
        &self,
        entry: &Entry,
        scheduled: Option<Timestamp>,
        platform: Platform,
    ) -> Result<(), String> {
        let started = self.deps.clock.now();
        let result = self.run_steps(&entry.def, platform).await;
        match &result {
            Ok(()) => tracing::info!(automation = %entry.def.id, "automation ran"),
            Err(e) => tracing::warn!(automation = %entry.def.id, error = %e, "automation failed"),
        }
        let outcome = match &result {
            Ok(()) => RunOutcome::Ok,
            Err(e) => RunOutcome::Failed(e.clone()),
        };
        self.emit(entry, scheduled, started, outcome, platform);
        result
    }

    async fn timer_loop(self: Arc<Self>, entry: Arc<Entry>, mut deadline: Timestamp) {
        let cancel = self.deps.cancel.clone();
        let clock = self.deps.clock.clone();
        loop {
            // Wait for the deadline, re-reading the wall clock at least every MAX_SLEEP.
            loop {
                let now = clock.now();
                if now >= deadline {
                    break;
                }
                let wait = to_std(deadline.duration_since(now)).min(MAX_SLEEP);
                tokio::select! {
                    () = cancel.cancelled() => return,
                    () = clock.sleep(wait) => {}
                }
            }
            let now = clock.now();
            let late = to_std(now.duration_since(deadline));
            if late > CATCH_UP {
                tracing::warn!(automation = %entry.def.id, %deadline, ?late, "missed trigger");
                let outcome =
                    RunOutcome::Missed(format!("missed: due at {deadline}, woke {late:?} late"));
                self.emit(&entry, Some(deadline), now, outcome, Platform::Time);
            } else {
                if !late.is_zero() {
                    tracing::info!(automation = %entry.def.id, ?late, "running late");
                }
                match entry.try_begin() {
                    Some(guard) => {
                        let me = self.clone();
                        let e = entry.clone();
                        tokio::spawn(async move {
                            let _guard = guard;
                            let _ = me.execute(&e, Some(deadline), Platform::Time).await;
                        });
                    }
                    None => tracing::warn!(
                        automation = %entry.def.id, %deadline,
                        "previous run still going; skipping (mode single)"
                    ),
                }
            }
            // Strictly after both now and this deadline: never twice for one deadline.
            let after = clock.now().max(deadline);
            deadline = entry.next_after(&self.deps.tz, after);
            *entry.next.lock().unwrap_or_else(PoisonError::into_inner) = deadline;
        }
    }
}

/// Owns one timer task per automation.
pub struct Runner {
    shared: Arc<Shared>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl Runner {
    /// Used by `lar check`. Returns one message per problem, each prefixed with the automation id.
    pub fn validate(automations: &[Automation]) -> Result<(), Vec<String>> {
        let templates = Templates::new(Arc::new(SystemClock), jiff::tz::TimeZone::UTC);
        Self::validate_with(automations, &templates).map(|_| ())
    }

    fn validate_with(
        automations: &[Automation],
        templates: &Templates,
    ) -> Result<Vec<Vec<DailyAt>>, Vec<String>> {
        let mut problems = Vec::new();
        let mut all = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for a in automations {
            if !seen.insert(a.id.as_str()) {
                problems.push(format!("{}: duplicate automation id", a.id));
            }
            let (specs, p) = validate_one(a, templates);
            problems.extend(p);
            all.push(specs);
        }
        if problems.is_empty() {
            Ok(all)
        } else {
            Err(problems)
        }
    }

    /// Validates, computes every first deadline and spawns one timer task per automation.
    /// Every timer is armed when this returns. Must be called inside a tokio runtime.
    pub fn start(automations: Vec<Automation>, deps: RunnerDeps) -> Result<Runner, Vec<String>> {
        let templates = Templates::new(deps.clock.clone(), deps.tz.clone());
        let specs = Self::validate_with(&automations, &templates)?;
        let now = deps.clock.now();
        let mut entries = BTreeMap::new();
        for (def, specs) in automations.into_iter().zip(specs) {
            let id = def.id.clone();
            let entry = Entry {
                def,
                specs,
                running: AtomicBool::new(false),
                next: Mutex::new(Timestamp::MAX),
            };
            let first = entry.next_after(&deps.tz, now);
            *entry.next.lock().unwrap_or_else(PoisonError::into_inner) = first;
            entries.insert(id, Arc::new(entry));
        }
        let shared = Arc::new(Shared {
            deps,
            templates,
            entries,
        });
        let tasks = shared
            .entries
            .values()
            .map(|e| {
                let first = *e.next.lock().unwrap_or_else(PoisonError::into_inner);
                tokio::spawn(shared.clone().timer_loop(e.clone(), first))
            })
            .collect();
        Ok(Runner {
            shared,
            tasks: Mutex::new(tasks),
        })
    }

    /// Runs one automation immediately without touching its schedule.
    /// The event it emits has `scheduled: None`.
    pub async fn run_now(&self, id: &str) -> Result<(), RunError> {
        let entry = self
            .shared
            .entries
            .get(id)
            .ok_or_else(|| RunError::UnknownAutomation(id.to_string()))?;
        let _guard = entry
            .try_begin()
            .ok_or_else(|| RunError::AlreadyRunning(id.to_string()))?;
        self.shared
            .execute(entry, None, Platform::Manual)
            .await
            .map_err(RunError::Failed)
    }

    /// Each automation's next deadline, sorted by id.
    pub fn next_fires(&self) -> Vec<(String, Timestamp)> {
        self.shared
            .entries
            .iter()
            .map(|(id, e)| {
                (
                    id.clone(),
                    *e.next.lock().unwrap_or_else(PoisonError::into_inner),
                )
            })
            .collect()
    }

    /// Waits for every timer task to finish (they end when `deps.cancel` is cancelled).
    pub async fn join(&self) {
        let tasks = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(PoisonError::into_inner));
        for t in tasks {
            let _ = t.await;
        }
    }
}
