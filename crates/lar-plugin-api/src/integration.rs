//! The trait every integration implements.

use async_trait::async_trait;

use crate::ctx::Ctx;
use crate::types::{ActionCall, PluginConfig, PluginError, Setup};

/// A plugin, for example ntfy.
#[async_trait]
pub trait Integration: Send + Sync + 'static {
    /// For example "ntfy".
    fn domain(&self) -> &'static str;
    /// Drives validation now and the generated settings form later (main plan section 5.4).
    fn config_schema(&self) -> schemars::Schema;
    /// Parse config; declare entities and actions. Must not wait on the network.
    async fn setup(&mut self, ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError>;
    /// Long-running work such as event streams. Runs in its own task; the supervisor restarts it
    /// with backoff if it returns Err or panics. Return Ok(()) only after ctx.cancelled().
    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        ctx.cancelled().await;
        Ok(())
    }
    /// Handle an action declared in Setup. The return value is the action's response data.
    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<serde_json::Value, PluginError>;
}
