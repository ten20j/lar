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
use jiff::tz::TimeZone;
use lar_config::Step;
use lar_core::{ActionDispatcher, Bus, Clock, StateReader};
use lar_plugin_api::{BoxFuture, Redactor, StepTrace};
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
    #[allow(dead_code)]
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
        _steps: &'a [Step],
        _scope: &'a mut Scope,
        _path: &'a str,
    ) -> BoxFuture<'a, Result<Flow, StepError>> {
        Box::pin(async move { not_yet::<Result<Flow, StepError>>("card X0") })
    }
}

/// Stands in for a body that another card writes, with the right return type.
pub(crate) fn not_yet<T>(card: &'static str) -> T {
    todo!("{card}")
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

/// The steps a run has executed so far, shared by every scope of the run.
#[derive(Clone, Default)]
pub struct Trace(Arc<Mutex<Vec<StepTrace>>>);

impl Trace {
    /// Appends one entry.
    pub fn push(&self, t: StepTrace) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(t);
    }

    /// A copy of everything recorded so far, in execution order.
    pub fn snapshot(&self) -> Vec<StepTrace> {
        self.0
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
    use lar_plugin_api::StepResult;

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
