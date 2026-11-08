//! Scriptable test plugins that do no I/O.
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use lar_plugin_api::{
    ActionCall, ActionDesc, Attributes, Ctx, EntityDesc, EntityId, Integration, PluginConfig,
    PluginError, Setup,
};
use tokio::time::Instant;

/// What one `setup` call does.
#[derive(Clone, Copy)]
pub enum SetupStep {
    Ok,
    Fail,
    Hang,
}

/// What one `run` call does. Calls past the end of the script idle until cancelled.
#[derive(Clone, Copy)]
pub enum RunStep {
    Panic,
    Err,
    /// Runs this long, then fails.
    HealthyThenErr(Duration),
    /// Never returns, even when cancelled.
    Stuck,
}

/// What a plugin did, for assertions.
#[derive(Default)]
pub struct Probe {
    pub setups: Mutex<usize>,
    pub run_starts: Mutex<Vec<Instant>>,
    /// How many `run` calls saw cancellation and returned.
    pub run_cancelled: Mutex<usize>,
}

impl Probe {
    pub fn setups(&self) -> usize {
        *self.setups.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn run_cancelled(&self) -> usize {
        *self
            .run_cancelled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn run_starts(&self) -> Vec<Instant> {
        self.run_starts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

pub struct TestPlugin {
    pub domain: &'static str,
    pub entities: Vec<&'static str>,
    /// Each `(domain, name)`. The actions behave as follows: `echo` returns the plugin's
    /// domain and the call data, `panic` panics, `hang` never returns, `fail` errors, and
    /// `publish` publishes `on` to every target.
    pub actions: Vec<(&'static str, &'static str)>,
    /// Like `actions`, but declared as entity actions (routed by target owner).
    pub entity_actions: Vec<(&'static str, &'static str)>,
    /// Echoed in `echo` responses, so a test can tell instances of one domain apart.
    pub generation: u32,
    /// Shared across plugins: one `domain:target,target` line per `echo` call, in call order.
    pub call_log: Option<Arc<Mutex<Vec<String>>>>,
    pub setup_script: VecDeque<SetupStep>,
    pub run_script: VecDeque<RunStep>,
    pub probe: Arc<Probe>,
}

impl TestPlugin {
    pub fn new(domain: &'static str) -> (Self, Arc<Probe>) {
        Self::with_probe(domain, Arc::new(Probe::default()))
    }

    /// A plugin that reports to an existing probe.
    pub fn with_probe(domain: &'static str, probe: Arc<Probe>) -> (Self, Arc<Probe>) {
        let p = Self {
            domain,
            entities: Vec::new(),
            actions: Vec::new(),
            entity_actions: Vec::new(),
            generation: 0,
            call_log: None,
            setup_script: VecDeque::new(),
            run_script: VecDeque::new(),
            probe: probe.clone(),
        };
        (p, probe)
    }

    pub fn entity(mut self, id: &'static str) -> Self {
        self.entities.push(id);
        self
    }

    pub fn action(mut self, domain: &'static str, name: &'static str) -> Self {
        self.actions.push((domain, name));
        self
    }

    pub fn entity_action(mut self, domain: &'static str, name: &'static str) -> Self {
        self.entity_actions.push((domain, name));
        self
    }

    pub fn call_log(mut self, log: &Arc<Mutex<Vec<String>>>) -> Self {
        self.call_log = Some(log.clone());
        self
    }

    pub fn generation(mut self, generation: u32) -> Self {
        self.generation = generation;
        self
    }

    pub fn setup_script(mut self, steps: &[SetupStep]) -> Self {
        self.setup_script = steps.iter().copied().collect();
        self
    }

    pub fn run_script(mut self, steps: &[RunStep]) -> Self {
        self.run_script = steps.iter().copied().collect();
        self
    }

    pub fn boxed(self) -> (Box<dyn Integration>, PluginConfig) {
        (Box::new(self), PluginConfig::default())
    }
}

#[async_trait]
impl Integration for TestPlugin {
    fn domain(&self) -> &'static str {
        self.domain
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::json_schema!({ "type": "object" })
    }

    async fn setup(&mut self, _ctx: &Ctx, _config: &PluginConfig) -> Result<Setup, PluginError> {
        *self
            .probe
            .setups
            .lock()
            .unwrap_or_else(PoisonError::into_inner) += 1;
        match self.setup_script.pop_front().unwrap_or(SetupStep::Ok) {
            SetupStep::Ok => {}
            SetupStep::Fail => return Err(PluginError::Config("scripted failure".into())),
            SetupStep::Hang => std::future::pending::<()>().await,
        }
        Ok(Setup {
            entities: self
                .entities
                .iter()
                .map(|e| EntityDesc {
                    id: EntityId::new(*e).unwrap(),
                    name: None,
                })
                .collect(),
            actions: self
                .actions
                .iter()
                .map(|(d, n)| ActionDesc::service(d, n))
                .chain(
                    self.entity_actions
                        .iter()
                        .map(|(d, n)| ActionDesc::entity(d, n)),
                )
                .collect(),
        })
    }

    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        self.probe
            .run_starts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Instant::now());
        // `run` takes &self, so the script position is the number of starts so far.
        let n = self.probe.run_starts().len() - 1;
        // The script was copied into a VecDeque; index it without consuming.
        match self.run_script.get(n).copied() {
            Some(RunStep::Panic) => panic!("scripted run panic"),
            Some(RunStep::Err) => Err(PluginError::Config("scripted run error".into())),
            Some(RunStep::HealthyThenErr(d)) => {
                tokio::time::sleep(d).await;
                Err(PluginError::Config("scripted run error".into()))
            }
            Some(RunStep::Stuck) => {
                std::future::pending::<()>().await;
                Ok(())
            }
            None => {
                ctx.cancelled().await;
                *self
                    .probe
                    .run_cancelled
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) += 1;
                Ok(())
            }
        }
    }

    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<serde_json::Value, PluginError> {
        match call.name.as_str() {
            "echo" | "turn_on" => {
                if let Some(log) = &self.call_log {
                    let targets: Vec<&str> = call.target.iter().map(|t| t.as_str()).collect();
                    log.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(format!("{}:{}", self.domain, targets.join(",")));
                }
                Ok(serde_json::json!({
                "plugin": self.domain,
                "generation": self.generation,
                "data": call.data,
                    "targets": call.target.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
                }))
            }
            "fail" => Err(PluginError::BadData("scripted call failure".into())),
            "panic" => panic!("scripted call panic"),
            "hang" => {
                std::future::pending::<()>().await;
                Ok(serde_json::Value::Null)
            }
            "publish" => {
                for t in &call.target {
                    ctx.publish(t, "on", Attributes::new())
                        .map_err(|e| PluginError::BadData(e.to_string()))?;
                }
                Ok(serde_json::Value::Null)
            }
            other => Err(PluginError::UnknownAction(other.to_owned())),
        }
    }
}
