//! Lar's core: clock, state machine, event bus, plugin supervisor and HTTP client.

pub mod actions;
pub mod backend;
pub mod bus;
pub mod clock;
pub mod http;
pub mod state;
pub mod supervisor;

use std::sync::Arc;

use async_trait::async_trait;
use lar_plugin_api::{ActionCall, PluginError, State};

pub use actions::ActionRegistry;
pub use backend::CoreBackend;
pub use bus::Bus;
pub use clock::{Clock, FakeClock, SystemClock};
pub use state::StateMachine;
pub use supervisor::{Supervisor, SupervisorDeps};

/// Read access to the current states, for the API and the UI.
pub trait StateReader: Send + Sync + 'static {
    /// The state of one entity, if it exists.
    fn get(&self, entity_id: &str) -> Option<Arc<State>>;
    /// Sorted by entity_id.
    fn all(&self) -> Vec<Arc<State>>;
}

/// Routes an action call to the plugin that handles it.
#[async_trait]
pub trait ActionDispatcher: Send + Sync + 'static {
    /// Runs the action and returns its response data.
    async fn call(&self, call: ActionCall) -> Result<serde_json::Value, DispatchError>;
}

/// Why an action call failed.
#[derive(Debug, thiserror::Error)]
pub enum DispatchError {
    /// No plugin registered the action.
    #[error("no plugin handles {0}")]
    UnknownAction(String),
    /// The plugin took too long.
    #[error("{action} timed out after {secs} s")]
    Timeout {
        /// The action, as `domain.name`.
        action: String,
        /// The limit that was exceeded.
        secs: u64,
    },
    /// The plugin panicked inside the call.
    #[error("plugin {0} panicked")]
    Panicked(String),
    /// The plugin returned an error.
    #[error(transparent)]
    Plugin(#[from] PluginError),
}
