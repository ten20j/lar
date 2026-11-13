//! The AirPlay integration (Phase 6): plays sounds on HomePods and other AirPlay 2 speakers, one
//! `media_player` entity per speaker. F0 wrote the seam (`Speakers`), the config and the skeleton;
//! card PG writes the rest. See `phase-6-plan.md` section 5.14.

mod config;
pub mod fake;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
pub use config::{Config, SpeakerConfig, entity_id};
use lar_airplay::audio::{Clip, ClipError};
use lar_airplay::discovery::SpeakerInfo;
use lar_airplay::player::{PlayReport, PlayerEvent};
use lar_airplay::session::SelfTestReport;
use lar_airplay::{AirPlayError, PlayOptions, Target};
use lar_plugin_api::{ActionCall, Ctx, Integration, PluginConfig, PluginError, Setup};
use tokio::sync::broadcast;

/// Everything the plugin needs from the AirPlay crate, behind one trait so tests need no network.
#[async_trait]
pub trait Speakers: Send + Sync + 'static {
    /// Looks for speakers for `timeout`.
    async fn discover(&self, timeout: Duration) -> Result<Vec<SpeakerInfo>, AirPlayError>;
    /// Turns "host" or "host:port" into an address; port 7000 unless given.
    async fn resolve(&self, host: &str) -> Result<SocketAddr, AirPlayError>;
    /// Reads a sound file; the blocking read happens inside spawn_blocking.
    async fn load_clip(&self, path: &Path) -> Result<Clip, ClipError>;
    /// Plays on every target at once.
    async fn play(&self, targets: Vec<Target>, clip: Clip, opts: PlayOptions) -> PlayReport;
    /// Stops the named targets (all when empty); returns the names that were playing.
    async fn stop(&self, names: &[String]) -> Vec<String>;
    /// Changes the volume of a playing target; false when it isn't playing.
    async fn set_volume(&self, name: &str, volume: f32) -> bool;
    /// Light or deep self-test of one speaker.
    async fn self_test(&self, target: Target, deep: bool) -> Result<SelfTestReport, AirPlayError>;
    /// Everything that happens to targets while they play.
    fn subscribe(&self) -> broadcast::Receiver<PlayerEvent>;
    /// Stops everything and refuses new plays.
    async fn shutdown(&self);
}

/// The AirPlay integration.
#[derive(Default)]
pub struct Airplay {
    /// Replaced in tests; the real one is built in `setup`.
    #[allow(dead_code)] // read by the bodies of card PG
    speakers: Option<Arc<dyn Speakers>>,
}

impl Airplay {
    /// An integration that uses `speakers` instead of the real network.
    pub fn with_test_speakers(speakers: Arc<dyn Speakers>) -> Self {
        Self {
            speakers: Some(speakers),
        }
    }
}

#[async_trait]
impl Integration for Airplay {
    fn domain(&self) -> &'static str {
        "airplay"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(Config)
    }

    async fn setup(&mut self, _ctx: &Ctx, _config: &PluginConfig) -> Result<Setup, PluginError> {
        todo!("card PG")
    }

    async fn call(&self, _ctx: &Ctx, _call: ActionCall) -> Result<serde_json::Value, PluginError> {
        todo!("card PG")
    }
}
