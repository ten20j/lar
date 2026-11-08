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
}

impl Probe {
    pub fn setups(&self) -> usize {
        *self.setups.lock().unwrap_or_else(PoisonError::into_inner)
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
    pub setup_script: VecDeque<SetupStep>,
    pub run_script: VecDeque<RunStep>,
    pub probe: Arc<Probe>,
}

impl TestPlugin {
    pub fn new(domain: &'static str) -> (Self, Arc<Probe>) {
        let probe = Arc::new(Probe::default());
        let p = Self {
            domain,
            entities: Vec::new(),
            actions: Vec::new(),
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
                .map(|(d, n)| ActionDesc {
                    domain: (*d).into(),
                    name: (*n).into(),
                })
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
                Ok(())
            }
        }
    }

    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<serde_json::Value, PluginError> {
        match call.name.as_str() {
            "echo" => Ok(serde_json::json!({ "plugin": self.domain, "data": call.data })),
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
