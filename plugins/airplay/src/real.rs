//! The real `Speakers`: lar-airplay's player, discovery and sessions over the network.
//! Card E tests it against the mock HomePod.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use lar_airplay::audio::{Clip, ClipError};
use lar_airplay::discovery::{self, SpeakerInfo};
use lar_airplay::player::{PlayReport, Player, PlayerEvent, SessionConnector};
use lar_airplay::session::{self, SelfTestReport, SessionConfig, SessionTiming};
use lar_airplay::{AirPlayError, PlayOptions, SenderIdentity, SystemRandom, Target};
use lar_plugin_api::Ctx;
use tokio::sync::broadcast;

use crate::Speakers;

/// The kv key that holds the sender's device id (D90), so speakers see the same sender after a restart.
const DEVICE_ID_KEY: &str = "sender_device_id";
/// The AirPlay port when a host has none.
const DEFAULT_PORT: u16 = 7000;

/// A device id is "02:xx:xx:xx:xx:xx": 17 characters, locally administered.
fn device_id_ok(id: &str) -> bool {
    id.len() == 17 && id.starts_with("02:")
}

/// The sender identity: the saved device id, or a new random one that is saved first.
pub(crate) async fn sender_identity(ctx: &Ctx) -> SenderIdentity {
    if let Ok(Some(device_id)) = ctx.kv_get_json::<String>(DEVICE_ID_KEY).await
        && device_id_ok(&device_id)
    {
        return SenderIdentity {
            device_id,
            name: "Lar".to_string(),
        };
    }
    let identity = SenderIdentity::random(&SystemRandom);
    ctx.kv_put_json(DEVICE_ID_KEY, &identity.device_id);
    identity
}

/// Talks to real speakers.
pub struct RealSpeakers {
    player: Player,
    cfg: SessionConfig,
}

impl RealSpeakers {
    /// A sender that introduces itself as `identity`.
    pub fn new(identity: SenderIdentity) -> Self {
        let cfg = SessionConfig {
            identity,
            rng: Arc::new(SystemRandom),
            timing: SessionTiming::default(),
        };
        let player = Player::new(Arc::new(SessionConnector { cfg: cfg.clone() }));
        Self { player, cfg }
    }
}

/// Splits "host" or "host:port"; a bare IPv6 address has no port.
fn split_host(host: &str) -> (&str, u16) {
    if host.parse::<IpAddr>().is_ok() {
        return (host, DEFAULT_PORT);
    }
    match host.rsplit_once(':') {
        Some((name, port)) => match port.parse::<u16>() {
            Ok(p) => (name, p),
            Err(_) => (host, DEFAULT_PORT),
        },
        None => (host, DEFAULT_PORT),
    }
}

#[async_trait]
impl Speakers for RealSpeakers {
    async fn discover(&self, timeout: Duration) -> Result<Vec<SpeakerInfo>, AirPlayError> {
        discovery::discover(timeout).await
    }

    async fn resolve(&self, host: &str) -> Result<SocketAddr, AirPlayError> {
        let (name, port) = split_host(host);
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((name, port))
            .await
            .map_err(|_| AirPlayError::Unreachable(host.to_string()))?
            .collect();
        // IPv4 first: the speakers' AirPlay ports listen there.
        addrs
            .iter()
            .find(|a| a.is_ipv4())
            .or_else(|| addrs.first())
            .copied()
            .ok_or_else(|| AirPlayError::Unreachable(host.to_string()))
    }

    async fn load_clip(&self, path: &Path) -> Result<Clip, ClipError> {
        let owned = path.to_path_buf();
        tokio::task::spawn_blocking(move || Clip::load(&owned))
            .await
            .map_err(|_| ClipError::Io(path.display().to_string()))?
    }

    async fn play(&self, targets: Vec<Target>, clip: Clip, opts: PlayOptions) -> PlayReport {
        self.player.play(targets, clip, opts).await
    }

    async fn stop(&self, names: &[String]) -> Vec<String> {
        self.player.stop(names).await
    }

    async fn set_volume(&self, name: &str, volume: f32) -> bool {
        self.player.set_volume(name, volume).await
    }

    async fn self_test(&self, target: Target, deep: bool) -> Result<SelfTestReport, AirPlayError> {
        session::self_test(&target, &self.cfg, deep).await
    }

    fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.player.subscribe()
    }

    async fn shutdown(&self) {
        self.player.shutdown().await;
    }
}
