//! The Pushover integration (Phase 1 plan section 5.8): the `notify.pushover` action.
//! Card P fills in everything except the config struct, `domain()` and `config_schema()`.

mod config;

use async_trait::async_trait;
use lar_plugin_api::{ActionCall, Ctx, Integration, PluginConfig, PluginError, Setup};

pub use config::{DEFAULT_API_BASE, PushoverConfig};

/// Push notifications through pushover.net.
#[derive(Default)]
pub struct Pushover {}

#[async_trait]
impl Integration for Pushover {
    fn domain(&self) -> &'static str {
        "pushover"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(PushoverConfig)
    }

    async fn setup(&mut self, _ctx: &Ctx, _config: &PluginConfig) -> Result<Setup, PluginError> {
        todo!("card P")
    }

    async fn call(&self, _ctx: &Ctx, _call: ActionCall) -> Result<serde_json::Value, PluginError> {
        todo!("card P")
    }
}
