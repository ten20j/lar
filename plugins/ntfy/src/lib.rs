//! The ntfy integration. Stub: card D implements it.

use async_trait::async_trait;
use lar_plugin_api::{ActionCall, Ctx, Integration, PluginConfig, PluginError, Setup};

/// Publishes to and subscribes from an ntfy topic.
#[derive(Default)]
pub struct Ntfy {
    _private: (),
}

#[async_trait]
impl Integration for Ntfy {
    fn domain(&self) -> &'static str {
        "ntfy"
    }

    fn config_schema(&self) -> schemars::Schema {
        todo!("card D")
    }

    async fn setup(&mut self, _ctx: &Ctx, _config: &PluginConfig) -> Result<Setup, PluginError> {
        todo!("card D")
    }

    async fn call(&self, _ctx: &Ctx, _call: ActionCall) -> Result<serde_json::Value, PluginError> {
        todo!("card D")
    }
}
