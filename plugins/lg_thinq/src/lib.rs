//! The LG ThinQ Connect integration (Phase 1 plan section 5.8): `lg_thinq.refresh` and
//! `select.select_option` for the dryer. Card L fills in everything except the config struct,
//! `domain()` and `config_schema()`.

mod config;

use async_trait::async_trait;
use lar_plugin_api::{ActionCall, Ctx, Integration, PluginConfig, PluginError, Setup};

pub use config::{LgThinqConfig, Region};

/// LG appliances through the ThinQ Connect cloud.
#[derive(Default)]
pub struct LgThinq {}

#[async_trait]
impl Integration for LgThinq {
    fn domain(&self) -> &'static str {
        "lg_thinq"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(LgThinqConfig)
    }

    async fn setup(&mut self, _ctx: &Ctx, _config: &PluginConfig) -> Result<Setup, PluginError> {
        todo!("card L")
    }

    async fn call(&self, _ctx: &Ctx, _call: ActionCall) -> Result<serde_json::Value, PluginError> {
        todo!("card L")
    }
}
