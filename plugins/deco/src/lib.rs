//! The Deco integration (Phase 4 plan): who is home, read from the TP-Link Deco's local API.
//!
//! Lar logs in to the main Deco once, lists the connected devices every 30 seconds and turns that
//! into a `device_tracker` per person, `binary_sensor.adult_home` and `sensor.deco_clients_online`.
//! `session::HttpDeco` talks to the Deco; `presence::Presence` holds the rules; both sit behind
//! [`DecoApi`] and plain data so each can be tested alone.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use lar_plugin_api::{ActionCall, Ctx, Integration, PluginConfig, PluginError, Setup};

pub mod config;
pub mod crypto;
#[doc(hidden)]
pub mod fake;
pub mod model;
pub mod presence;
pub mod session;

#[cfg(test)]
mod model_tests;
#[cfg(test)]
mod plugin_tests;
#[cfg(test)]
mod presence_tests;

pub use config::{DecoConfig, PersonConfig, validate};

/// The service actions.
pub const ACTIONS: &[&str] = &["clients", "refresh"];
/// The "an adult is home" sensor.
pub const ADULT_HOME: &str = "binary_sensor.adult_home";
/// The count of connected devices.
pub const ONLINE: &str = "sensor.deco_clients_online";

/// Why a request to the Deco failed.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum ApiError {
    /// D47: never retried.
    #[error("the Deco rejected the owner password ({} attempts left)", .attempts_left.map_or("unknown".into(), |n| n.to_string()))]
    WrongPassword {
        /// How many tries the Deco says are left, if it says.
        attempts_left: Option<u32>,
    },
    /// D46: waiting before the next login, because sessions keep being taken.
    #[error("another owner login keeps taking the Deco session; next try in {0}s")]
    LoginBackoff(u64),
    /// No answer, or the connection failed.
    #[error("the Deco did not answer: {0}")]
    Unreachable(String),
    /// An answer that does not fit the protocol.
    #[error("the Deco answered something unexpected: {0}")]
    Protocol(String),
}

/// The plugin's view of the Deco; `session::HttpDeco` is the real one, `fake::FakeApi` the test one.
#[async_trait]
pub trait DecoApi: Send + Sync + 'static {
    /// The Deco units.
    async fn units(&self) -> Result<Vec<model::DecoUnit>, ApiError>;
    /// `None` asks for "default" (every client, without the unit).
    async fn clients(&self, unit: Option<model::Mac>) -> Result<Vec<model::Client>, ApiError>;
    /// Best effort, within 2 s.
    async fn logout(&self);
}

/// Timings that tests shorten; `None` uses the config's value.
#[derive(Clone, Copy, Debug, Default)]
pub struct Timings {
    /// Between client polls.
    pub poll: Option<Duration>,
    /// How long a person must be gone before they are away.
    pub consider_home: Option<Duration>,
    /// How long without a working poll before trackers become unavailable.
    pub outage: Option<Duration>,
    /// Between reads of the unit list.
    pub units: Option<Duration>,
    /// How long `deco.refresh` waits for the poll (default 10 s).
    pub refresh_wait: Option<Duration>,
}

/// What `run` and `call` share, built by `setup` (card PL).
struct Inner;

/// The Deco plugin.
#[derive(Default)]
#[allow(dead_code)] // card PL reads these
pub struct Deco {
    inner: Option<Arc<Inner>>,
    timings: Timings,
    api_override: Option<Arc<dyn DecoApi>>,
}

impl Deco {
    /// A plugin that uses `api` instead of logging in to a real Deco, with these timings.
    #[doc(hidden)]
    pub fn with_test_api(api: Arc<dyn DecoApi>, t: Timings) -> Self {
        Self {
            inner: None,
            timings: t,
            api_override: Some(api),
        }
    }
}

#[async_trait]
impl Integration for Deco {
    fn domain(&self) -> &'static str {
        "deco"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(DecoConfig)
    }

    async fn setup(&mut self, _ctx: &Ctx, _config: &PluginConfig) -> Result<Setup, PluginError> {
        todo!("card PL")
    }

    async fn run(&self, _ctx: Ctx) -> Result<(), PluginError> {
        todo!("card PL")
    }

    async fn call(&self, _ctx: &Ctx, _call: ActionCall) -> Result<serde_json::Value, PluginError> {
        todo!("card PL")
    }
}
