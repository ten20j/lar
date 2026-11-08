//! Script definitions and the `ScriptHost` that runs them, plus the mode gate that automations
//! and scripts share (`single`, `restart`, `queued`, `parallel`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use lar_config::{Mode, Script};
use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::exec::{Executor, Flow, Scope, ScriptHost, StepError, Trace};
use crate::vars::Vars;

/// How deeply scripts may call scripts.
pub(crate) const MAX_DEPTH: u32 = 10;
/// The default `max` for `queued` and `parallel`.
const DEFAULT_MAX: u32 = 10;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How to stop one run, and why it was stopped.
pub(crate) struct RunCtl {
    /// Cancels the run.
    pub(crate) cancel: CancellationToken,
    /// Set when `mode: restart` (not shutdown) cancelled it.
    pub(crate) restarted: AtomicBool,
}

#[derive(Default)]
struct GateState {
    running: u32,
    waiting: u32,
    next_id: u64,
    runs: Vec<(u64, Arc<RunCtl>)>,
}

/// Decides, per mode, whether a requested run may start.
pub(crate) struct Gate {
    mode: Mode,
    max: u32,
    state: Mutex<GateState>,
    /// One permit: `queued` runs take turns in the order they first poll it.
    turn: Arc<Semaphore>,
}

/// The gate's answer.
pub(crate) enum Admission {
    /// Start now.
    Run(Permit),
    /// Queued: wait for a turn, then start.
    Wait(Waiter),
    /// Too many runs already; drop the request.
    Skip,
}

/// Proof that a run is counted; dropping it frees the slot.
pub(crate) struct Permit {
    gate: Arc<Gate>,
    id: u64,
    /// For stopping this run.
    pub(crate) ctl: Arc<RunCtl>,
    _turn: Option<OwnedSemaphorePermit>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut st = lock(&self.gate.state);
        st.runs.retain(|(id, _)| *id != self.id);
        st.running = st.running.saturating_sub(1);
    }
}

/// A queued request that has not yet had its turn.
pub(crate) struct Waiter {
    gate: Arc<Gate>,
    settled: bool,
}

impl Waiter {
    /// Waits for a turn. `None` if `parent` is cancelled first.
    pub(crate) async fn wait(mut self, parent: &CancellationToken) -> Option<Permit> {
        let got = tokio::select! {
            () = parent.cancelled() => None,
            p = self.gate.turn.clone().acquire_owned() => p.ok(),
        };
        self.settled = true;
        let mut st = lock(&self.gate.state);
        st.waiting = st.waiting.saturating_sub(1);
        let turn = got?;
        Some(self.gate.register(&mut st, parent, Some(turn)))
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        if !self.settled {
            let mut st = lock(&self.gate.state);
            st.waiting = st.waiting.saturating_sub(1);
        }
    }
}

impl Gate {
    /// A gate for `mode`; `max` defaults to 10 where it applies.
    pub(crate) fn new(mode: Mode, max: Option<u32>) -> Arc<Self> {
        Arc::new(Self {
            mode,
            max: max.unwrap_or(DEFAULT_MAX).max(1),
            state: Mutex::new(GateState::default()),
            turn: Arc::new(Semaphore::new(1)),
        })
    }

    /// Runs going right now.
    pub(crate) fn running(&self) -> u32 {
        lock(&self.state).running
    }

    fn register(
        self: &Arc<Self>,
        st: &mut GateState,
        parent: &CancellationToken,
        turn: Option<OwnedSemaphorePermit>,
    ) -> Permit {
        let id = st.next_id;
        st.next_id += 1;
        let ctl = Arc::new(RunCtl {
            cancel: parent.child_token(),
            restarted: AtomicBool::new(false),
        });
        st.runs.push((id, ctl.clone()));
        st.running += 1;
        Permit {
            gate: self.clone(),
            id,
            ctl,
            _turn: turn,
        }
    }

    /// Applies the mode. Synchronous, so requests are judged in the order they arrive.
    pub(crate) fn admit(self: &Arc<Self>, parent: &CancellationToken) -> Admission {
        let mut st = lock(&self.state);
        match self.mode {
            Mode::Single => {
                if st.running > 0 {
                    return Admission::Skip;
                }
            }
            Mode::Parallel => {
                if st.running >= self.max {
                    return Admission::Skip;
                }
            }
            Mode::Restart => {
                for (_, ctl) in &st.runs {
                    ctl.restarted.store(true, Ordering::SeqCst);
                    ctl.cancel.cancel();
                }
            }
            Mode::Queued => {
                // One running plus up to `max` waiting.
                if st.running + st.waiting > self.max {
                    return Admission::Skip;
                }
                st.waiting += 1;
                return Admission::Wait(Waiter {
                    gate: self.clone(),
                    settled: false,
                });
            }
        }
        Admission::Run(self.register(&mut st, parent, None))
    }
}

/// One script and its gate.
pub(crate) struct ScriptEntry {
    pub(crate) def: Script,
    pub(crate) gate: Arc<Gate>,
}

/// Every script, and the host that `script.<id>` calls go to.
pub(crate) struct Scripts {
    entries: BTreeMap<String, ScriptEntry>,
    exec: Arc<Executor>,
}

impl Scripts {
    pub(crate) fn new(scripts: Vec<Script>, exec: Arc<Executor>) -> Arc<Self> {
        let entries = scripts
            .into_iter()
            .map(|s| {
                let gate = Gate::new(s.mode, s.max);
                (s.id.clone(), ScriptEntry { def: s, gate })
            })
            .collect();
        Arc::new(Self { entries, exec })
    }

    pub(crate) fn entry(&self, id: &str) -> Option<&ScriptEntry> {
        self.entries.get(id)
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = &String> {
        self.entries.keys()
    }

    /// Binds `fields` to the script's declared inputs, then runs its sequence in a fresh scope.
    pub(crate) async fn run_body(
        &self,
        entry: &ScriptEntry,
        fields: serde_json::Map<String, Value>,
        trace: Trace,
        cancel: CancellationToken,
        depth: u32,
        path: &str,
    ) -> Result<Flow, StepError> {
        let vars = bind_fields(entry, fields).map_err(StepError::Failed)?;
        let mut scope = Scope {
            vars,
            trace,
            cancel,
            depth,
        };
        self.exec
            .run_sequence(&entry.def.sequence, &mut scope, path)
            .await
    }
}

/// Required fields must be present, defaults fill gaps, and undeclared fields pass through (HA).
fn bind_fields(
    entry: &ScriptEntry,
    mut fields: serde_json::Map<String, Value>,
) -> Result<Vars, String> {
    let mut vars = Vars::new();
    for (name, field) in &entry.def.fields {
        match fields.remove(name) {
            Some(v) => vars.set(name, v),
            None => match &field.default {
                Some(d) => vars.set(name, d.clone()),
                None if field.required => {
                    return Err(format!(
                        "script {:?} needs the field {name:?}",
                        entry.def.id
                    ));
                }
                None => {}
            },
        }
    }
    for (k, v) in fields {
        vars.set(&k, v);
    }
    Ok(vars)
}

#[async_trait]
impl ScriptHost for Scripts {
    async fn call_script(
        &self,
        id: &str,
        fields: serde_json::Map<String, Value>,
        parent: &Scope,
        path: &str,
    ) -> Result<Value, StepError> {
        let Some(entry) = self.entry(id) else {
            return Err(StepError::Failed(format!("unknown script {id:?}")));
        };
        let depth = parent.depth + 1;
        if depth > MAX_DEPTH {
            return Err(StepError::Failed("scripts nested too deeply".into()));
        }
        let permit = match entry.gate.admit(&parent.cancel) {
            Admission::Run(p) => p,
            Admission::Wait(w) => match w.wait(&parent.cancel).await {
                Some(p) => p,
                None => return Err(StepError::Cancelled),
            },
            Admission::Skip => {
                // As in HA, a busy script is not an error for its caller.
                tracing::warn!(script = id, "script is already running; call skipped");
                return Ok(Value::Null);
            }
        };
        let path = format!("{path}/script.{id}/sequence");
        let flow = self
            .run_body(
                entry,
                fields,
                parent.trace.clone(),
                permit.ctl.cancel.clone(),
                depth,
                &path,
            )
            .await?;
        match flow {
            // A script's `stop` ends the script only; the caller carries on.
            Flow::Next | Flow::Stop { error: false, .. } => Ok(Value::Null),
            Flow::Stop {
                reason,
                error: true,
            } => Err(StepError::Failed(reason)),
        }
    }
}
