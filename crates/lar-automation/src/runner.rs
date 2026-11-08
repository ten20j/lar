//! The automation runner: arms triggers, applies modes and conditions, executes runs, records traces.
//! Stub: card R fills this in. Phase 0's timer loop now lives in `trigger/timer.rs`.

use std::sync::Arc;
use std::time::Duration;

use jiff::tz::TimeZone;
use lar_config::{Automation, Script};
use lar_core::{ActionDispatcher, Bus, Clock, Kv, StateReader};
use lar_plugin_api::{AutomationInfo, Redactor, RunRecord};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::trigger::Location;

/// Why a run could not be started.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    /// No automation has this id.
    #[error("unknown automation {0:?}")]
    UnknownAutomation(String),
    /// No script has this id.
    #[error("unknown script {0:?}")]
    UnknownScript(String),
    /// The automation or script is already running (mode `single`).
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

/// Owns every automation's triggers and runs.
pub struct Runner {}

impl Runner {
    /// Used by `lar check`. Returns one message per problem, each prefixed with the automation id.
    pub fn validate(
        _automations: &[Automation],
        _scripts: &[Script],
        _location: Option<&Location>,
    ) -> Result<(), Vec<String>> {
        todo!("card R")
    }

    /// Validates, arms every trigger and returns once they are all armed.
    pub async fn start(
        _automations: Vec<Automation>,
        _scripts: Vec<Script>,
        _deps: RunnerDeps,
    ) -> Result<Arc<Runner>, Vec<String>> {
        todo!("card R")
    }

    /// Runs one automation now, skipping its triggers (but not its conditions or mode), and waits for it.
    pub async fn run_now(&self, _id: &str) -> Result<Arc<RunRecord>, RunError> {
        todo!("card R")
    }

    /// Runs a script now with the given fields, and waits for it.
    pub async fn run_script(
        &self,
        _id: &str,
        _fields: serde_json::Map<String, Value>,
    ) -> Result<Arc<RunRecord>, RunError> {
        todo!("card R")
    }

    /// Every automation with its next fire and last run, sorted by id.
    pub fn automations(&self) -> Vec<AutomationInfo> {
        todo!("card R")
    }

    /// The saved runs of one automation, newest first.
    pub async fn recent_runs(&self, _id: &str) -> Vec<RunRecord> {
        todo!("card R")
    }

    /// Cancels everything and waits up to 5 s for runs and triggers to end.
    pub async fn shutdown(&self) {
        todo!("card R")
    }
}
