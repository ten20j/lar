//! The Dyson integration (Phase 2 plan section 5.4): Pure Hot+Cool Link (455) heaters over local MQTT.
//!
//! This is F0's skeleton: the real `setup`, `run` and `call` belong to card DC.

use std::time::Duration;

use async_trait::async_trait;
use lar_plugin_api::{ActionCall, Ctx, Integration, PluginConfig, PluginError, Setup};

mod config;
pub mod entities;
pub mod import;
mod link;
pub mod protocol;

#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod model_tests;

pub use config::{DeviceConfig, DysonConfig, MqttVersion, TemperatureUnit, validate};

/// The entity actions the plugin declares in setup, besides the service action `dyson.refresh`.
pub const ENTITY_ACTIONS: &[(&str, &str)] = &[
    ("fan", "turn_on"),
    ("fan", "turn_off"),
    ("fan", "set_percentage"),
    ("fan", "oscillate"),
    ("fan", "set_preset_mode"),
    ("climate", "turn_on"),
    ("climate", "turn_off"),
    ("climate", "set_hvac_mode"),
    ("climate", "set_temperature"),
    ("switch", "turn_on"),
    ("switch", "turn_off"),
];

/// Timings that tests shorten; `Default` gives the production values (D16, D20).
#[derive(Clone, Copy, Debug)]
pub struct Timings {
    /// The first reconnect delay.
    pub backoff_base: Duration,
    /// The longest reconnect delay.
    pub backoff_max: Duration,
    /// From SUBACK to the first CURRENT-STATE.
    pub first_state: Duration,
    /// How long an action waits for a connection (connect on demand).
    pub connect_wait: Duration,
    /// How long `dyson.refresh` waits for fresh state.
    pub refresh_wait: Duration,
    /// How long an outage is `Degraded` before it is `Down`.
    pub outage_grace: Duration,
    /// `None`: the config's value.
    pub environment_interval: Option<Duration>,
    /// `None`: max(3 x environment interval, 90 s).
    pub silence: Option<Duration>,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            first_state: Duration::from_secs(10),
            connect_wait: Duration::from_secs(10),
            refresh_wait: Duration::from_secs(5),
            outage_grace: Duration::from_secs(120),
            environment_interval: None,
            silence: None,
        }
    }
}

/// The Dyson plugin.
#[derive(Default)]
pub struct Dyson {
    #[allow(dead_code)] // card DC reads this
    config: Option<DysonConfig>,
    #[allow(dead_code)] // card DC reads this
    timings: Timings,
}

impl Dyson {
    /// A plugin with shortened timings, for tests.
    #[doc(hidden)]
    pub fn with_test_timings(t: Timings) -> Self {
        Self {
            config: None,
            timings: t,
        }
    }
}

#[async_trait]
impl Integration for Dyson {
    fn domain(&self) -> &'static str {
        "dyson"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(DysonConfig)
    }

    async fn setup(&mut self, _ctx: &Ctx, _config: &PluginConfig) -> Result<Setup, PluginError> {
        todo!("card DC")
    }

    async fn run(&self, _ctx: Ctx) -> Result<(), PluginError> {
        todo!("card DC")
    }

    async fn call(&self, _ctx: &Ctx, _call: ActionCall) -> Result<serde_json::Value, PluginError> {
        todo!("card DC")
    }
}
