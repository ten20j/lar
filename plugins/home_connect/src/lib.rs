//! The Home Connect integration (Phase 1 plan section 5.8): `home_connect.refresh`,
//! `home_connect.login`, and entity actions for the dishwasher.
//!
//! F0b wrote the skeleton: the config struct, `domain()` and `config_schema()`. Card HA fills in
//! `sse.rs`, `api.rs` and `keys.rs`; card HB fills in the rest of this file, `auth.rs` and `entities.rs`.

mod api;
mod auth;
mod config;
mod entities;
mod keys;
mod sse;

use async_trait::async_trait;
use lar_plugin_api::{ActionCall, Ctx, Integration, PluginConfig, PluginError, Setup};

pub use config::{DEFAULT_API_BASE, DEFAULT_SCOPE, HomeConnectConfig};

/// Bosch/Siemens appliances through the Home Connect cloud.
#[derive(Default)]
pub struct HomeConnect {}

#[async_trait]
impl Integration for HomeConnect {
    fn domain(&self) -> &'static str {
        "home_connect"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(HomeConnectConfig)
    }

    async fn setup(&mut self, _ctx: &Ctx, _config: &PluginConfig) -> Result<Setup, PluginError> {
        todo!("card HB")
    }

    async fn call(&self, _ctx: &Ctx, _call: ActionCall) -> Result<serde_json::Value, PluginError> {
        todo!("card HB")
    }
}
