//! Lar's Z-Wave integration: door contacts and flood-and-freeze sensors, through the
//! `lar-zwave` driver (Phase 5 plan, D67 to D76). The driver sits behind the [`Stick`] trait,
//! so the plugin is tested with [`fake::FakeStick`] and never needs a port.
//!
//! F0 wrote the config, the fake, the entity ids and the seam. Card PL fills in the rest
//! (`real.rs`, `mapping.rs`, and the bodies of the `Integration` impl).

#![allow(unused_variables)] // bodies are `todo!()` until card PL

pub mod config;
pub mod fake;

use std::sync::Arc;

use async_trait::async_trait;
use lar_plugin_api::{
    ActionCall, Ctx, EntityId, Integration, PluginConfig, PluginError, Setup, slugify,
};
use tokio::sync::mpsc;

pub use config::{Kind, NodeConfig, Security, ZwaveConfig, validate};

/// D67: one entity per role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// The door or window: `on` is open.
    Door,
    /// The cover was removed.
    Tamper,
    /// Water was detected.
    Leak,
    /// Freezing temperature was detected.
    Freeze,
    /// The battery level, in percent.
    Battery,
}

fn id(text: String) -> EntityId {
    // `slugify` only produces lower-case letters, digits and `_`, so the id is always valid.
    EntityId::new(text).expect("a slug makes a valid entity id")
}

/// D67: the entities of one node, in a fixed order. A contact gives `binary_sensor.<slug>`,
/// `binary_sensor.<slug>_tamper` and `sensor.<slug>_battery`; a leak sensor gives
/// `binary_sensor.<slug>_leak`, `_freeze`, `_tamper` and `sensor.<slug>_battery`.
pub fn entities_for(node: &NodeConfig) -> Vec<(EntityId, Role)> {
    let slug = slugify(&node.name);
    let battery = (id(format!("sensor.{slug}_battery")), Role::Battery);
    match node.kind {
        Kind::Contact => vec![
            (id(format!("binary_sensor.{slug}")), Role::Door),
            (id(format!("binary_sensor.{slug}_tamper")), Role::Tamper),
            battery,
        ],
        Kind::Leak => vec![
            (id(format!("binary_sensor.{slug}_leak")), Role::Leak),
            (id(format!("binary_sensor.{slug}_freeze")), Role::Freeze),
            (id(format!("binary_sensor.{slug}_tamper")), Role::Tamper),
            battery,
        ],
    }
}

/// The seam to the driver; `real::RealStick` is the real one, `fake::FakeStick` the test one.
#[async_trait]
pub trait Stick: Send + Sync + 'static {
    /// Opens the stick and starts the driver.
    async fn open(&self) -> Result<Opened, lar_zwave::Error>;
}

/// An opened stick.
pub struct Opened {
    /// What the stick said at start-up.
    pub info: lar_zwave::ControllerInfo,
    /// Frames from the nodes. The stream ends when the stick goes away.
    pub events: mpsc::Receiver<lar_zwave::Event>,
    /// Counters and shutdown.
    pub control: Arc<dyn Control>,
}

/// What the plugin can ask of an opened stick.
#[async_trait]
pub trait Control: Send + Sync + 'static {
    /// Counters for every node heard from.
    async fn stats(&self) -> Vec<lar_zwave::NodeStats>;
    /// Closes the stick.
    async fn close(&self);
}

/// The actions this plugin offers (D72).
pub const ACTIONS: &[&str] = &["nodes"];

/// The Z-Wave plugin.
#[derive(Default)]
pub struct Zwave {
    #[allow(dead_code)] // read once card PL fills the bodies
    stick_override: Option<Arc<dyn Stick>>,
}

impl Zwave {
    /// A plugin that uses this stick instead of opening the port (as `Deco::with_test_api`).
    pub fn with_test_stick(stick: Arc<dyn Stick>) -> Self {
        Zwave {
            stick_override: Some(stick),
        }
    }
}

#[async_trait]
impl Integration for Zwave {
    fn domain(&self) -> &'static str {
        "zwave"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(ZwaveConfig)
    }

    async fn setup(&mut self, ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        todo!("card PL")
    }

    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        todo!("card PL")
    }

    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<serde_json::Value, PluginError> {
        todo!("card PL")
    }
}
