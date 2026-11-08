//! The plugin supervisor. Stub: card A2 implements it.

use std::sync::Arc;

use lar_plugin_api::{Health, Integration, PluginConfig};
use tokio_util::sync::CancellationToken;

use crate::actions::ActionRegistry;
use crate::bus::Bus;
use crate::clock::Clock;
use crate::state::StateMachine;

/// Everything the supervisor needs from the rest of the program.
pub struct SupervisorDeps {
    /// Where plugin states go.
    pub states: Arc<StateMachine>,
    /// Where health events go.
    pub bus: Bus,
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// The shared HTTP client.
    pub http: reqwest::Client,
    /// Cancelled at shutdown.
    pub cancel: CancellationToken,
}

/// Runs plugins and restarts them when they fail.
pub struct Supervisor {
    _private: (),
}

impl Supervisor {
    /// Runs every plugin's setup (5 s timeout each) before returning, so the registry is
    /// complete when automations arm. Failed setups are retried in the background.
    pub async fn start(
        _plugins: Vec<(Box<dyn Integration>, PluginConfig)>,
        _deps: SupervisorDeps,
    ) -> (Supervisor, Arc<ActionRegistry>) {
        todo!("card A2")
    }

    /// Each plugin's current health.
    pub fn health(&self) -> Vec<(&'static str, Health)> {
        todo!("card A2")
    }

    /// Cancels, waits up to 5 s, then aborts what's left.
    pub async fn shutdown(self) {
        todo!("card A2")
    }
}
