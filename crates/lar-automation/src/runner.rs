//! The timer loop and automation runner. Stub: card B2 implements it.

use std::sync::Arc;

use lar_config::Automation;
use lar_core::{ActionDispatcher, Bus, Clock};
use tokio_util::sync::CancellationToken;

/// Why a manual run failed. Stub: card B2 replaces it.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    /// Placeholder variant.
    #[error("{0}")]
    Other(String),
}

/// What the runner needs from the rest of the program.
pub struct RunnerDeps {
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// The home time zone.
    pub tz: jiff::tz::TimeZone,
    /// Where actions go.
    pub dispatcher: Arc<dyn ActionDispatcher>,
    /// Where `AutomationRan` events go.
    pub bus: Bus,
    /// Cancelled at shutdown.
    pub cancel: CancellationToken,
}

/// Owns one timer task per automation.
pub struct Runner {
    _private: (),
}

impl Runner {
    /// Used by `lar check`.
    pub fn validate(_automations: &[Automation]) -> Result<(), Vec<String>> {
        todo!("card B2")
    }

    /// Every timer is armed when this returns.
    pub fn start(_automations: Vec<Automation>, _deps: RunnerDeps) -> Result<Runner, Vec<String>> {
        todo!("card B2")
    }

    /// Runs one automation immediately without touching its schedule.
    pub async fn run_now(&self, _id: &str) -> Result<(), RunError> {
        todo!("card B2")
    }

    /// Each automation's next deadline.
    pub fn next_fires(&self) -> Vec<(String, jiff::Timestamp)> {
        todo!("card B2")
    }
}
