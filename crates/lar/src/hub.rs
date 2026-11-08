//! `LarHub`: the running program as the API and UI see it. Card W2 fills in the `Hub` impl.
//! Card W1 builds one in `serve.rs` with [`LarHub::new`], so the constructor's shape is fixed here.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use lar_api::{Hub, HubError, PluginForm, PluginInfo, SaveOutcome};
use lar_automation::Runner;
use lar_core::{ActionRegistry, StateReader, Supervisor};
use lar_plugin_api::{ActionCall, AutomationInfo, RunRecord};
use serde_json::Value;

/// What the hub is built from; all of it exists once `serve` has started the plugins and the runner.
#[allow(dead_code)] // card W2 reads these
pub struct LarHubDeps {
    /// Current states.
    pub states: Arc<dyn StateReader>,
    /// Starts, replaces and reports on plugins.
    pub supervisor: Arc<Supervisor>,
    /// Knows which plugin owns which action and entity.
    pub registry: Arc<ActionRegistry>,
    /// Runs automations and scripts.
    pub runner: Arc<Runner>,
    /// The config directory, where plugin files are saved.
    pub config_dir: PathBuf,
}

/// The `Hub` of the real program.
#[allow(dead_code)]
pub struct LarHub {
    deps: LarHubDeps,
}

impl LarHub {
    /// A hub over the running parts of the program.
    pub fn new(deps: LarHubDeps) -> Self {
        Self { deps }
    }
}

#[async_trait]
impl Hub for LarHub {
    fn states(&self) -> Arc<dyn StateReader> {
        todo!("card W2")
    }

    fn plugins(&self) -> Vec<PluginInfo> {
        todo!("card W2")
    }

    fn automations(&self) -> Vec<AutomationInfo> {
        todo!("card W2")
    }

    async fn runs(&self, _automation: &str) -> Vec<RunRecord> {
        todo!("card W2")
    }

    async fn run_automation(&self, _id: &str) -> Result<RunRecord, HubError> {
        todo!("card W2")
    }

    async fn call(&self, _call: ActionCall) -> Result<Value, HubError> {
        todo!("card W2")
    }

    fn plugin_form(&self, _domain: &str) -> Option<PluginForm> {
        todo!("card W2")
    }

    async fn save_plugin_form(
        &self,
        _domain: &str,
        _values: serde_json::Map<String, Value>,
    ) -> Result<SaveOutcome, Vec<String>> {
        todo!("card W2")
    }

    async fn save_plugin_text(
        &self,
        _domain: &str,
        _text: &str,
    ) -> Result<SaveOutcome, Vec<String>> {
        todo!("card W2")
    }
}
