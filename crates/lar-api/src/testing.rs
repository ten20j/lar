//! Test helpers for the API and the UI, behind the `testing` feature.
//!
//! [`FakeHub`] holds settable data, records every call, save and run request, and answers
//! `run_automation`, `call` and the two saves from scripts you set up beforehand.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use lar_core::StateReader;
use lar_history::HistoryReader;
use lar_plugin_api::{ActionCall, AutomationInfo, RunRecord, State};
use serde_json::{Map, Value};

use crate::hub::{Hub, HubError, PluginForm, PluginInfo, SaveOutcome};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panicking test must not hide the real failure behind a poisoned lock.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn copy_err(e: &HubError) -> HubError {
    match e {
        HubError::NotFound(m) => HubError::NotFound(m.clone()),
        HubError::Conflict(m) => HubError::Conflict(m.clone()),
        HubError::BadRequest(m) => HubError::BadRequest(m.clone()),
        HubError::Failed(m) => HubError::Failed(m.clone()),
    }
}

type SaveAnswer = Result<SaveOutcome, Vec<String>>;

/// The fake's live state list; the hub hands out clones of this reader.
#[derive(Default)]
struct FakeStates(Mutex<Vec<Arc<State>>>);

impl StateReader for FakeStates {
    fn get(&self, id: &str) -> Option<Arc<State>> {
        lock(&self.0)
            .iter()
            .find(|s| s.entity_id.as_str() == id)
            .cloned()
    }
    fn all(&self) -> Vec<Arc<State>> {
        lock(&self.0).clone()
    }
}

#[derive(Default)]
struct Inner {
    plugins: Vec<PluginInfo>,
    automations: Vec<AutomationInfo>,
    runs: BTreeMap<String, Vec<RunRecord>>,
    forms: BTreeMap<String, PluginForm>,
    run_scripts: BTreeMap<String, Result<RunRecord, HubError>>,
    call_scripts: BTreeMap<String, Result<Value, HubError>>,
    form_scripts: BTreeMap<String, SaveAnswer>,
    text_scripts: BTreeMap<String, SaveAnswer>,
    calls: Vec<ActionCall>,
    run_requests: Vec<String>,
    form_saves: Vec<(String, Map<String, Value>)>,
    text_saves: Vec<(String, String)>,
    history: Option<Arc<dyn HistoryReader>>,
}

/// A [`Hub`] with canned answers and a record of what was asked.
///
/// Defaults when nothing is scripted: `run_automation` is `NotFound`, `call` returns
/// `Value::Null`, saves return `Applied`, `plugin_form` is `None`.
#[derive(Default)]
pub struct FakeHub {
    states: Arc<FakeStates>,
    inner: Mutex<Inner>,
}

impl FakeHub {
    /// An empty hub.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces (by entity id) a state.
    pub fn set_state(&self, state: Arc<State>) {
        let mut all = lock(&self.states.0);
        match all.iter_mut().find(|s| s.entity_id == state.entity_id) {
            Some(slot) => *slot = state,
            None => all.push(state),
        }
    }

    /// Replaces every state.
    pub fn set_states(&self, states: Vec<Arc<State>>) {
        *lock(&self.states.0) = states;
    }

    /// Replaces the plugin list.
    pub fn set_plugins(&self, plugins: Vec<PluginInfo>) {
        lock(&self.inner).plugins = plugins;
    }

    /// Replaces the automation list.
    pub fn set_automations(&self, automations: Vec<AutomationInfo>) {
        lock(&self.inner).automations = automations;
    }

    /// Sets the saved runs of one automation, newest first as `runs` returns them.
    pub fn set_runs(&self, automation: &str, runs: Vec<RunRecord>) {
        lock(&self.inner).runs.insert(automation.into(), runs);
    }

    /// Sets the settings form `plugin_form` returns for its domain.
    pub fn set_plugin_form(&self, form: PluginForm) {
        lock(&self.inner).forms.insert(form.domain.clone(), form);
    }

    /// Scripts the answer of `run_automation` for one automation id.
    pub fn script_run_automation(&self, id: &str, answer: Result<RunRecord, HubError>) {
        lock(&self.inner).run_scripts.insert(id.into(), answer);
    }

    /// Scripts the answer of `call` for `domain.name` (every later call gets the same answer).
    pub fn script_call(&self, domain: &str, name: &str, answer: Result<Value, HubError>) {
        lock(&self.inner)
            .call_scripts
            .insert(format!("{domain}.{name}"), answer);
    }

    /// Scripts the answer of `save_plugin_form` for one domain.
    pub fn script_save_plugin_form(&self, domain: &str, answer: SaveAnswer) {
        lock(&self.inner).form_scripts.insert(domain.into(), answer);
    }

    /// Scripts the answer of `save_plugin_text` for one domain.
    pub fn script_save_plugin_text(&self, domain: &str, answer: SaveAnswer) {
        lock(&self.inner).text_scripts.insert(domain.into(), answer);
    }

    /// Makes `history()` return this reader (Phase 3).
    pub fn set_history(&self, history: Arc<dyn HistoryReader>) {
        lock(&self.inner).history = Some(history);
    }

    /// Every `call`, in order.
    pub fn calls(&self) -> Vec<ActionCall> {
        lock(&self.inner).calls.clone()
    }

    /// The id of every `run_automation`, in order.
    pub fn run_requests(&self) -> Vec<String> {
        lock(&self.inner).run_requests.clone()
    }

    /// Every `save_plugin_form` as (domain, values), in order.
    pub fn form_saves(&self) -> Vec<(String, Map<String, Value>)> {
        lock(&self.inner).form_saves.clone()
    }

    /// Every `save_plugin_text` as (domain, text), in order.
    pub fn text_saves(&self) -> Vec<(String, String)> {
        lock(&self.inner).text_saves.clone()
    }
}

#[async_trait]
impl Hub for FakeHub {
    fn states(&self) -> Arc<dyn StateReader> {
        self.states.clone()
    }

    fn plugins(&self) -> Vec<PluginInfo> {
        lock(&self.inner).plugins.clone()
    }

    fn automations(&self) -> Vec<AutomationInfo> {
        lock(&self.inner).automations.clone()
    }

    async fn runs(&self, automation: &str) -> Vec<RunRecord> {
        lock(&self.inner)
            .runs
            .get(automation)
            .cloned()
            .unwrap_or_default()
    }

    async fn run_automation(&self, id: &str) -> Result<RunRecord, HubError> {
        let mut inner = lock(&self.inner);
        inner.run_requests.push(id.to_string());
        match inner.run_scripts.get(id) {
            Some(Ok(record)) => Ok(record.clone()),
            Some(Err(e)) => Err(copy_err(e)),
            None => Err(HubError::NotFound(format!("No automation {id}."))),
        }
    }

    async fn call(&self, call: ActionCall) -> Result<Value, HubError> {
        let mut inner = lock(&self.inner);
        let key = format!("{}.{}", call.domain, call.name);
        inner.calls.push(call);
        match inner.call_scripts.get(&key) {
            Some(Ok(v)) => Ok(v.clone()),
            Some(Err(e)) => Err(copy_err(e)),
            None => Ok(Value::Null),
        }
    }

    fn plugin_form(&self, domain: &str) -> Option<PluginForm> {
        lock(&self.inner).forms.get(domain).cloned()
    }

    fn history(&self) -> Option<Arc<dyn HistoryReader>> {
        lock(&self.inner).history.clone()
    }

    async fn save_plugin_form(
        &self,
        domain: &str,
        values: Map<String, Value>,
    ) -> Result<SaveOutcome, Vec<String>> {
        let mut inner = lock(&self.inner);
        inner.form_saves.push((domain.to_string(), values));
        inner
            .form_scripts
            .get(domain)
            .cloned()
            .unwrap_or(Ok(SaveOutcome::Applied))
    }

    async fn save_plugin_text(&self, domain: &str, text: &str) -> Result<SaveOutcome, Vec<String>> {
        let mut inner = lock(&self.inner);
        inner
            .text_saves
            .push((domain.to_string(), text.to_string()));
        inner
            .text_scripts
            .get(domain)
            .cloned()
            .unwrap_or(Ok(SaveOutcome::Applied))
    }
}
