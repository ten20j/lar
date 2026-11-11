//! What the API and the UI need from the running program, as one trait. `lar` implements it
//! (card W2); tests use a fake (card U2, `testing` feature).

use std::sync::Arc;

use async_trait::async_trait;
use lar_core::StateReader;
use lar_history::HistoryReader;
use lar_plugin_api::{ActionCall, AutomationInfo, Health, RunRecord};
use serde_json::Value;

/// The running hub, seen from the HTTP side.
#[async_trait]
pub trait Hub: Send + Sync + 'static {
    /// Current states.
    fn states(&self) -> Arc<dyn StateReader>;
    /// Every compiled-in plugin, configured or not.
    fn plugins(&self) -> Vec<PluginInfo>;
    /// Every automation with its next fire and last run, sorted by id.
    fn automations(&self) -> Vec<AutomationInfo>;
    /// The saved runs of one automation, newest first.
    async fn runs(&self, automation: &str) -> Vec<RunRecord>;
    /// Runs an automation now and waits for it to finish.
    async fn run_automation(&self, id: &str) -> Result<RunRecord, HubError>;
    /// The run of an automation executing right now, if any.
    fn live_run(&self, _automation: &str) -> Option<LiveRun> {
        None
    }
    /// Calls an action; `script.<id>` goes to the runner.
    async fn call(&self, call: ActionCall) -> Result<Value, HubError>;
    /// The settings form of one plugin, or None for a domain that isn't compiled in.
    fn plugin_form(&self, domain: &str) -> Option<PluginForm>;
    /// Saves the form's values, then applies them to the running plugin (D8).
    async fn save_plugin_form(
        &self,
        domain: &str,
        values: serde_json::Map<String, Value>,
    ) -> Result<SaveOutcome, Vec<String>>;
    /// Saves hand-edited plugin file text, then applies it to the running plugin.
    async fn save_plugin_text(&self, domain: &str, text: &str) -> Result<SaveOutcome, Vec<String>>;
    /// The history reader, or None when history is turned off (Phase 3, D28).
    fn history(&self) -> Option<Arc<dyn HistoryReader>> {
        None
    }
}

/// A run in progress: what has finished and what is executing now.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveRun {
    /// The automation id.
    pub automation: String,
    /// Its alias.
    pub alias: Option<String>,
    /// What started the run.
    pub trigger: String,
    /// When it began.
    pub started: jiff::Timestamp,
    /// Steps finished so far, in order.
    pub steps: Vec<lar_plugin_api::StepTrace>,
    /// Steps executing right now: `(path, kind, started)`.
    pub running: Vec<(String, String, jiff::Timestamp)>,
}

/// One plugin, for the status page.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginInfo {
    /// The plugin's domain, for example `pushover`.
    pub domain: String,
    /// Whether a config file for it exists.
    pub configured: bool,
    /// Its current health, if it is running.
    pub health: Option<Health>,
    /// The entity ids it owns.
    pub entities: Vec<String>,
    /// The actions it handles, as `domain.name`.
    pub actions: Vec<String>,
}

/// Everything the settings page needs to draw one plugin's form.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginForm {
    /// The plugin's domain.
    pub domain: String,
    /// The plugin's `config_schema`, as JSON.
    pub schema: Value,
    /// What is on disk now.
    pub file: PluginFileView,
}

/// A plugin's config file, as far as the UI may show it.
#[derive(Clone, Debug, PartialEq)]
pub enum PluginFileView {
    /// No file yet.
    Missing,
    /// A file the UI wrote and may rewrite.
    UiOwned {
        /// The non-secret values, by field name.
        values: serde_json::Map<String, Value>,
        /// The names of secret fields that have a value; the values themselves are never included.
        secrets_set: Vec<String>,
    },
    /// A file somebody wrote by hand; the UI edits it only as text.
    HandWritten {
        /// The raw text, still with `!secret` references.
        text: String,
    },
}

/// What happened after a successful save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    /// Saved, and the plugin started with the new settings.
    Applied,
    /// Saved, but the plugin's setup failed with this message.
    AppliedButSetupFailed(String),
}

/// Why a hub call failed.
#[derive(Debug, thiserror::Error)]
pub enum HubError {
    /// There is no such automation, script or plugin.
    #[error("{0}")]
    NotFound(String),
    /// The request clashes with the current state, for example a run that is already going.
    #[error("{0}")]
    Conflict(String),
    /// The request itself is wrong.
    #[error("{0}")]
    BadRequest(String),
    /// The work was attempted and failed.
    #[error("{0}")]
    Failed(String),
}
