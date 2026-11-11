//! The step executor. F0b wrote the types; card X0 writes `Executor::run_sequence` and
//! `call.rs`, card XA the simple steps, card XB the waits and loops.

pub mod call;
pub mod condition;
pub mod delay;
pub mod if_;
pub mod parallel;
pub mod repeat;
pub mod stop;
pub mod wait;

use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use async_trait::async_trait;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use lar_config::{Step, StepKind};
use lar_core::{ActionDispatcher, Bus, Clock, StateReader};
use lar_plugin_api::{BoxFuture, Redactor, StepResult, StepTrace};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::template::Templates;
use crate::vars::Vars;

/// What the executor needs from the rest of the program.
pub struct ExecDeps {
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// The home time zone.
    pub tz: TimeZone,
    /// Current states.
    pub states: Arc<dyn StateReader>,
    /// For `wait_template`, which re-checks on every state change.
    pub bus: Bus,
    /// Where action calls go.
    pub dispatcher: Arc<dyn ActionDispatcher>,
    /// For rendering step data and evaluating conditions.
    pub templates: Arc<Templates>,
    /// Scrubs secrets out of trace summaries and errors.
    pub redact: Redactor,
}

/// Runs steps. Shared by every run of every automation and script.
pub struct Executor {
    /// The shared dependencies.
    pub deps: ExecDeps,
    // Set once at startup, after the runner exists; weak so the runner and executor can't leak each other.
    scripts: OnceLock<Weak<dyn ScriptHost>>,
}

impl Executor {
    /// An executor with no script host yet.
    pub fn new(deps: ExecDeps) -> Arc<Self> {
        Arc::new(Self {
            deps,
            scripts: OnceLock::new(),
        })
    }

    /// Tells the executor who runs `script.<id>` calls. Only the first call has an effect.
    pub fn set_script_host(&self, host: Weak<dyn ScriptHost>) {
        // A second host would mean two runners in one process; keeping the first is the safe choice.
        drop(self.scripts.set(host));
    }

    /// Runs `steps` in order inside `scope`. `path` prefixes each step's trace path.
    pub fn run_sequence<'a>(
        self: &'a Arc<Self>,
        steps: &'a [Step],
        scope: &'a mut Scope,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Flow, StepError>> {
        Box::pin(async move {
            for (i, step) in steps.iter().enumerate() {
                let step_path = format!("{path}/{i}");
                if let Some(flow) = self.run_one(step, scope, &step_path).await? {
                    return Ok(flow);
                }
            }
            Ok(Flow::Next)
        })
    }

    /// Runs one step and records its trace. `Ok(Some(flow))` means the sequence ends with that flow.
    async fn run_one(
        self: &Arc<Self>,
        step: &Step,
        scope: &mut Scope,
        path: &str,
    ) -> Result<Option<Flow>, StepError> {
        let kind = kind_name(&step.kind);
        let started = self.deps.clock.now();
        let record = |scope: &Scope, summary: &str, result: StepResult| {
            let ms = self
                .deps
                .clock
                .now()
                .duration_since(started)
                .as_millis()
                .max(0);
            scope.trace.push(StepTrace {
                path: path.to_owned(),
                kind: kind.to_owned(),
                summary: self.clip(summary),
                started,
                duration_ms: u64::try_from(ms).unwrap_or(u64::MAX),
                result,
            });
        };
        if scope.cancel.is_cancelled() {
            record(scope, "", StepResult::Failed("cancelled".into()));
            return Err(StepError::Cancelled);
        }
        if !step.enabled {
            record(scope, "disabled", StepResult::Skipped);
            return Ok(None);
        }
        scope.trace.begin(RunningStep {
            path: path.to_owned(),
            kind: kind.to_owned(),
            started,
        });
        let out = match &step.kind {
            StepKind::Call { .. } => call::run(self, step, scope, path).await,
            StepKind::Delay(_) => delay::run(self, step, scope, path).await,
            StepKind::WaitTemplate { .. } => wait::run(self, step, scope, path).await,
            StepKind::Repeat { .. } => repeat::run(self, step, scope, path).await,
            StepKind::If { .. } => if_::run(self, step, scope, path).await,
            StepKind::Parallel(_) => parallel::run(self, step, scope, path).await,
            StepKind::Stop { .. } => stop::run(self, step, scope, path).await,
            StepKind::Condition(_) => condition::run(self, step, scope, path).await,
        };
        scope.trace.end(path);
        match out {
            Ok((Flow::Next, summary)) => {
                record(scope, &summary, StepResult::Ok);
                Ok(None)
            }
            Ok((flow @ Flow::Stop { .. }, summary)) => {
                record(scope, &summary, StepResult::Ok);
                Ok(Some(flow))
            }
            Err(StepError::Failed(e)) => {
                let e = self.deps.redact.apply(&e);
                if step.continue_on_error {
                    record(scope, "", StepResult::ErrorContinued(e));
                    Ok(None)
                } else {
                    record(scope, "", StepResult::Failed(e.clone()));
                    Err(StepError::Failed(e))
                }
            }
            Err(StepError::Cancelled) => {
                record(scope, "", StepResult::Failed("cancelled".into()));
                Err(StepError::Cancelled)
            }
        }
    }

    /// Redacts secrets, then caps the text at 300 characters for the trace.
    fn clip(&self, s: &str) -> String {
        let s = self.deps.redact.apply(s);
        if s.chars().count() <= SUMMARY_MAX {
            return s;
        }
        let mut out: String = s.chars().take(SUMMARY_MAX - 1).collect();
        out.push('…');
        out
    }
}

/// Longest trace summary, in characters.
const SUMMARY_MAX: usize = 300;
/// Most entries a run's trace keeps before it says it was truncated.
const TRACE_MAX: usize = 500;

/// The `kind` string of a step in traces.
fn kind_name(k: &StepKind) -> &'static str {
    match k {
        StepKind::Call { .. } => "call",
        StepKind::Delay(_) => "delay",
        StepKind::WaitTemplate { .. } => "wait_template",
        StepKind::Repeat { .. } => "repeat",
        StepKind::If { .. } => "if",
        StepKind::Parallel(_) => "parallel",
        StepKind::Stop { .. } => "stop",
        StepKind::Condition(_) => "condition",
    }
}

/// The mutable state of one run, or of one nested sequence inside it.
pub struct Scope {
    /// Variables visible to templates.
    pub vars: Vars,
    /// Where step traces are recorded.
    pub trace: Trace,
    /// Cancelled when the run is stopped or Lar shuts down.
    pub cancel: CancellationToken,
    /// How many scripts deep this is, to stop runaway recursion.
    pub depth: u32,
}

impl Scope {
    /// A scope for a nested sequence: cloned vars (D12), the same trace and cancellation, the same depth.
    pub fn child(&self) -> Scope {
        Scope {
            vars: self.vars.clone(),
            trace: self.trace.clone(),
            cancel: self.cancel.clone(),
            depth: self.depth,
        }
    }
}

/// A step that has started and not yet finished.
#[derive(Clone, Debug, PartialEq)]
pub struct RunningStep {
    /// For example `actions/0/parallel[1]/0`.
    pub path: String,
    /// The step's kind, as in [`StepTrace::kind`].
    pub kind: String,
    /// When it began.
    pub started: Timestamp,
}

/// The steps a run has executed so far, and the ones executing now, shared by every scope of the run.
#[derive(Clone, Default)]
pub struct Trace {
    done: Arc<Mutex<Vec<StepTrace>>>,
    running: Arc<Mutex<Vec<RunningStep>>>,
}

impl Trace {
    /// Appends one entry.
    /// Past 500 entries one "trace truncated" entry is added and the rest are dropped.
    pub fn push(&self, t: StepTrace) {
        let mut v = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        match v.len().cmp(&TRACE_MAX) {
            std::cmp::Ordering::Less => v.push(t),
            std::cmp::Ordering::Equal => v.push(StepTrace {
                path: t.path,
                kind: "trace".into(),
                summary: "trace truncated".into(),
                started: t.started,
                duration_ms: 0,
                result: StepResult::Skipped,
            }),
            std::cmp::Ordering::Greater => {}
        }
    }

    /// A copy of everything recorded so far, in execution order.
    pub fn snapshot(&self) -> Vec<StepTrace> {
        self.done
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Marks a step as executing now.
    pub fn begin(&self, step: RunningStep) {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(step);
    }

    /// Marks the step at `path` as finished.
    pub fn end(&self, path: &str) {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|r| r.path != path);
    }

    /// The steps executing right now, oldest first. Several at once means a `parallel` block
    /// (the block itself is listed too, as its parent).
    pub fn running(&self) -> Vec<RunningStep> {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// What a finished sequence tells its parent.
#[derive(Debug, PartialEq)]
pub enum Flow {
    /// Carry on with the next step.
    Next,
    /// A `stop` step ended the run.
    Stop {
        /// The step's `stop:` text.
        reason: String,
        /// True when the stop is an error (`error: true`).
        error: bool,
    },
}

/// Why a step or sequence did not finish.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum StepError {
    /// The step failed; the text says why.
    #[error("{0}")]
    Failed(String),
    /// The run was cancelled.
    #[error("cancelled")]
    Cancelled,
}

/// Runs `script.<id>` calls on the executor's behalf.
#[async_trait]
pub trait ScriptHost: Send + Sync + 'static {
    /// Runs script `id` to completion inside the caller's trace and cancellation.
    async fn call_script(
        &self,
        id: &str,
        fields: serde_json::Map<String, Value>,
        parent: &Scope,
        path: &str,
    ) -> Result<Value, StepError>;
}

/// Every step module exposes this shape. The text goes into the trace as the step's summary.
pub(crate) type StepOut = Result<(Flow, String), StepError>;

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::Timestamp;

    fn entry(path: &str) -> StepTrace {
        StepTrace {
            path: path.into(),
            kind: "call".into(),
            summary: String::new(),
            started: Timestamp::UNIX_EPOCH,
            duration_ms: 0,
            result: StepResult::Ok,
        }
    }

    #[test]
    fn trace_is_shared_between_scopes_and_keeps_order() {
        let scope = Scope {
            vars: Vars::new(),
            trace: Trace::default(),
            cancel: CancellationToken::new(),
            depth: 2,
        };
        let child = scope.child();
        scope.trace.push(entry("actions/0"));
        child.trace.push(entry("actions/1/then/0"));
        let paths: Vec<_> = scope.trace.snapshot().into_iter().map(|t| t.path).collect();
        assert_eq!(paths, ["actions/0", "actions/1/then/0"]);
        assert_eq!(child.depth, 2);
    }

    #[test]
    fn child_vars_do_not_leak_back() {
        let mut scope = Scope {
            vars: Vars::new(),
            trace: Trace::default(),
            cancel: CancellationToken::new(),
            depth: 0,
        };
        scope.vars.set("a", serde_json::json!(1));
        let mut child = scope.child();
        child.vars.set("b", serde_json::json!(2));
        assert!(scope.vars.get("b").is_none());
        child.cancel.cancel();
        assert!(scope.cancel.is_cancelled());
    }
}
