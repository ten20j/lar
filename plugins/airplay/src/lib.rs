//! The AirPlay integration (Phase 6): plays sounds on HomePods and other AirPlay 2 speakers, one
//! `media_player` entity per speaker. F0 wrote the seam (`Speakers`), the config and the skeleton;
//! card PG writes the rest. See `phase-6-plan.md` section 5.14 (decisions D85 to D89).

mod actions;
mod config;
pub mod fake;
mod real;

#[cfg(test)]
mod plugin_tests;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
pub use config::{Config, SpeakerConfig, entity_id};
use lar_airplay::audio::{Clip, ClipError};
use lar_airplay::discovery::SpeakerInfo;
use lar_airplay::player::{PlayReport, PlayerEvent};
use lar_airplay::session::SelfTestReport;
use lar_airplay::{AirPlayError, PlayEnd, PlayOptions, Target};
use lar_plugin_api::{
    ActionCall, ActionDesc, Attributes, Ctx, EntityDesc, EntityId, Health, Integration,
    PluginConfig, PluginError, Setup, UNAVAILABLE,
};
pub use real::RealSpeakers;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio::time::Instant;
use tracing::warn;

/// How long one search for speakers listens.
const DISCOVER_TIMEOUT: Duration = Duration::from_secs(3);
/// How long `run` may spend on the speakers' goodbye after cancellation (the limit is 3 s).
const SHUTDOWN_WAIT: Duration = Duration::from_millis(2500);
/// A speaker missing from this many searches in a row is `unavailable`.
const MISSES_UNAVAILABLE: u32 = 2;
/// The kv key of a speaker's stored volume is `volume:<slug>`.
const VOLUME_KEY_PREFIX: &str = "volume:";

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
    speakers: Option<Arc<dyn Speakers>>,
    core: Option<Arc<Core>>,
}

impl Airplay {
    /// An integration that uses `speakers` instead of the real network.
    pub fn with_test_speakers(speakers: Arc<dyn Speakers>) -> Self {
        Self {
            speakers: Some(speakers),
            core: None,
        }
    }

    fn core(&self) -> Result<&Arc<Core>, PluginError> {
        self.core
            .as_ref()
            .ok_or_else(|| PluginError::Other(anyhow::anyhow!("the airplay plugin is not set up")))
    }
}

/// What the plugin knows about one configured speaker.
struct Spk {
    cfg: SpeakerConfig,
    id: EntityId,
    /// The last discovery answer for this speaker.
    info: Option<SpeakerInfo>,
    /// Searches in a row that did not find it.
    misses: u32,
    /// Where `host:` resolved to the last time.
    host_addr: Option<SocketAddr>,
    /// Why `host:` could not be resolved.
    addr_error: Option<String>,
    /// The last connection failed with `Unreachable`.
    unreachable: bool,
    playing: bool,
    /// Set when a play is asked for; becomes `media_content_id` once the play starts.
    pending_media: Option<String>,
    pending_volume: Option<f32>,
    media: Option<String>,
    playing_volume: Option<f32>,
    last_error: Option<String>,
    test_error: Option<String>,
    /// The level stored by `volume_set` (kv key `volume:<slug>`).
    stored_volume: Option<f32>,
    /// What was last published, to skip repeats.
    published: Option<(String, Attributes)>,
}

/// The address of a discovered speaker; IPv4 first.
fn info_addr(info: &SpeakerInfo) -> Option<SocketAddr> {
    info.addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| info.addrs.first())
        .map(|ip| SocketAddr::new(*ip, info.port))
}

/// 0.6f32 as 0.6, not 0.6000000238.
fn volume_json(v: f32) -> Value {
    json!((f64::from(v) * 1000.0).round() / 1000.0)
}

impl Spk {
    fn new(cfg: SpeakerConfig) -> Self {
        let id = entity_id(&cfg.name);
        Self {
            cfg,
            id,
            info: None,
            misses: 0,
            host_addr: None,
            addr_error: None,
            unreachable: false,
            playing: false,
            pending_media: None,
            pending_volume: None,
            media: None,
            playing_volume: None,
            last_error: None,
            test_error: None,
            stored_volume: None,
            published: None,
        }
    }

    /// The name used for the AirPlay target and for matching discovery answers.
    fn name(&self) -> &str {
        self.cfg.name.trim()
    }

    fn found(&self) -> bool {
        self.info.is_some() && self.misses == 0
    }

    /// D85 and the card: a speaker with `host:` is available unless its last connection failed; one
    /// without is unavailable after two missed searches.
    fn available(&self) -> bool {
        if self.cfg.host.is_some() {
            !(self.unreachable || self.addr_error.is_some())
        } else {
            self.info.is_some() && self.misses < MISSES_UNAVAILABLE
        }
    }

    /// The level the next play uses when the call gives none: stored, then the speaker's, then the default.
    fn level(&self, default_volume: f32) -> f32 {
        self.stored_volume
            .or(self.cfg.volume)
            .unwrap_or(default_volume)
    }

    /// Where to connect, from `host:` or from discovery.
    fn address(&self) -> Option<SocketAddr> {
        if self.cfg.host.is_some() {
            self.host_addr
                .or_else(|| self.info.as_ref().and_then(info_addr))
        } else {
            self.info.as_ref().and_then(info_addr)
        }
    }

    /// Why this speaker is not fully working, for health; None when it is fine.
    fn problem(&self) -> Option<String> {
        let name = self.name();
        if self.cfg.host.is_none() && !self.found() {
            return Some(format!("{name} not found on the network"));
        }
        if let Some(Err(reason)) = self.info.as_ref().map(SpeakerInfo::usable) {
            return Some(format!("{name}: {reason}"));
        }
        self.addr_error
            .as_ref()
            .or(self.last_error.as_ref())
            .or(self.test_error.as_ref())
            .map(|e| format!("{name}: {e}"))
    }

    fn state_and_attributes(&self, default_volume: f32) -> (String, Attributes) {
        let state = if !self.available() {
            UNAVAILABLE
        } else if self.playing {
            "playing"
        } else {
            "idle"
        };
        let mut attrs = Attributes::new();
        let volume = self
            .playing_volume
            .unwrap_or_else(|| self.level(default_volume));
        attrs.insert("volume_level".into(), volume_json(volume));
        if let Some(info) = &self.info {
            if !info.model.is_empty() {
                attrs.insert("model".into(), json!(info.model));
            }
            if let Some(v) = &info.os_version {
                attrs.insert("os_version".into(), json!(v));
            }
            if let Some(v) = &info.source_version {
                attrs.insert("source_version".into(), json!(v));
            }
        }
        if let Some(addr) = self.address() {
            attrs.insert("address".into(), json!(addr.to_string()));
        }
        if self.playing
            && let Some(media) = &self.media
        {
            attrs.insert("media_content_id".into(), json!(media));
        }
        if let Some(e) = self.last_error.as_ref().or(self.addr_error.as_ref()) {
            attrs.insert("last_error".into(), json!(e));
        }
        (state.to_string(), attrs)
    }
}

struct Inner {
    spk: Vec<Spk>,
    /// True after the first search; health says nothing before that.
    searched: bool,
    health: Option<Health>,
}

/// Shared by `run` and `call`. The lock is never held across an await.
struct Core {
    config: Config,
    /// Holds `media_dir`.
    config_dir: PathBuf,
    speakers: Arc<dyn Speakers>,
    inner: Mutex<Inner>,
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panicking task must not wedge every later call.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publishes every entity that changed, and health when it changed.
    fn sync(&self, ctx: &Ctx) {
        let mut inner = self.lock();
        let default_volume = self.config.default_volume;
        for s in &mut inner.spk {
            let now = s.state_and_attributes(default_volume);
            if s.published.as_ref() != Some(&now) {
                if let Err(e) = ctx.publish(&s.id, now.0.clone(), now.1.clone()) {
                    warn!("airplay: can't publish {}: {e}", s.id);
                    continue;
                }
                s.published = Some(now);
            }
        }
        if !inner.searched {
            return;
        }
        let problems: Vec<String> = inner.spk.iter().filter_map(Spk::problem).collect();
        let health = if problems.is_empty() {
            Health::Ok
        } else if problems.len() >= inner.spk.len() {
            Health::Down("no speaker reachable".to_string())
        } else {
            Health::Degraded(problems.join("; "))
        };
        if inner.health.as_ref() != Some(&health) {
            ctx.set_health(health.clone());
            inner.health = Some(health);
        }
    }

    /// One search plus resolving the `host:` names; the result lands in the speakers' state.
    async fn rediscover(&self, ctx: &Ctx) {
        let infos = match self.speakers.discover(DISCOVER_TIMEOUT).await {
            Ok(infos) => infos,
            Err(e) => {
                warn!("airplay: discovery failed: {e}");
                Vec::new()
            }
        };
        let hosts: Vec<(usize, String)> = self
            .lock()
            .spk
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.cfg.host.clone().map(|h| (i, h)))
            .collect();
        let mut resolved = Vec::new();
        for (i, host) in hosts {
            resolved.push((i, self.speakers.resolve(&host).await));
        }
        {
            let mut inner = self.lock();
            for s in &mut inner.spk {
                let name = s.name().to_string();
                match infos
                    .iter()
                    .find(|x| x.name.trim().eq_ignore_ascii_case(&name))
                {
                    Some(info) => {
                        s.info = Some(info.clone());
                        s.misses = 0;
                        // Found on the network, so it is reachable.
                        s.unreachable = false;
                    }
                    None => s.misses = s.misses.saturating_add(1),
                }
            }
            for (i, result) in resolved {
                let Some(s) = inner.spk.get_mut(i) else {
                    continue;
                };
                match result {
                    Ok(addr) => {
                        s.host_addr = Some(addr);
                        s.addr_error = None;
                    }
                    Err(e) => {
                        s.host_addr = None;
                        s.addr_error = Some(e.to_string());
                    }
                }
            }
            inner.searched = true;
        }
        self.sync(ctx);
    }

    /// Turns a player event into a state change.
    fn on_event(&self, ctx: &Ctx, event: PlayerEvent) {
        {
            let mut inner = self.lock();
            let name = match &event {
                PlayerEvent::Started { name }
                | PlayerEvent::Retrying { name, .. }
                | PlayerEvent::Ended { name, .. } => name.clone(),
            };
            let Some(s) = inner.spk.iter_mut().find(|s| s.name() == name) else {
                return;
            };
            match event {
                PlayerEvent::Started { .. } => {
                    s.playing = true;
                    s.unreachable = false;
                    s.last_error = None;
                    s.test_error = None;
                    s.media = s.pending_media.take();
                    s.playing_volume = s.pending_volume.take();
                }
                PlayerEvent::Retrying { error, .. } => {
                    // The play goes on; the speaker is trying again.
                    s.last_error = Some(error.to_string());
                }
                PlayerEvent::Ended { end, .. } => {
                    s.playing = false;
                    s.media = None;
                    s.playing_volume = None;
                    s.pending_media = None;
                    s.pending_volume = None;
                    match end {
                        Ok(PlayEnd::Finished | PlayEnd::Stopped | PlayEnd::TimedOut) => {
                            s.last_error = None;
                        }
                        Err(e) => {
                            s.unreachable = matches!(e, AirPlayError::Unreachable(_));
                            s.last_error = Some(e.to_string());
                        }
                    }
                }
            }
        }
        self.sync(ctx);
    }

    /// Searches at start-up and every `rediscover_mins`, and follows the player's events, until cancelled.
    async fn run(&self, ctx: Ctx) {
        // Subscribe first so no event between here and the loop is lost.
        let mut events = self.speakers.subscribe();
        self.sync(&ctx);
        let period = match self.config.rediscover_mins {
            0 => None,
            mins => Some(Duration::from_secs(u64::from(mins) * 60)),
        };
        tokio::select! {
            () = ctx.cancelled() => {}
            () = self.rediscover(&ctx) => {}
        }
        let mut next = period.map(|p| Instant::now() + p);
        let mut events_open = true;
        while !ctx.is_cancelled() {
            tokio::select! {
                biased;
                () = ctx.cancelled() => break,
                event = events.recv(), if events_open => match event {
                    Ok(event) => self.on_event(&ctx, event),
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        warn!("airplay: missed {n} player events");
                    }
                    Err(broadcast::error::RecvError::Closed) => events_open = false,
                },
                () = async {
                    match next {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending().await,
                    }
                } => {
                    tokio::select! {
                        () = ctx.cancelled() => break,
                        () = self.rediscover(&ctx) => {}
                    }
                    next = period.map(|p| Instant::now() + p);
                }
            }
        }
        if tokio::time::timeout(SHUTDOWN_WAIT, self.speakers.shutdown())
            .await
            .is_err()
        {
            warn!("airplay: the speakers took too long to shut down");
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

    async fn setup(&mut self, ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        let cfg: Config = config.parse()?;
        cfg.validate().map_err(PluginError::Config)?;
        let speakers: Arc<dyn Speakers> = match &self.speakers {
            Some(s) => s.clone(),
            None => Arc::new(RealSpeakers::new(real::sender_identity(ctx).await)),
        };
        // `<config dir>/plugins/airplay.yaml` -> `<config dir>`.
        let config_dir = config
            .path
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let mut spk: Vec<Spk> = cfg.speakers.iter().cloned().map(Spk::new).collect();
        for s in &mut spk {
            let key = format!("{VOLUME_KEY_PREFIX}{}", s.id.object_id());
            if let Ok(Some(v)) = ctx.kv_get_json::<f32>(&key).await
                && (0.0..=1.0).contains(&v)
            {
                s.stored_volume = Some(v);
            }
        }
        let entities = spk
            .iter()
            .map(|s| EntityDesc {
                id: s.id.clone(),
                name: Some(s.name().to_string()),
            })
            .collect();
        self.core = Some(Arc::new(Core {
            config: cfg,
            config_dir,
            speakers,
            inner: Mutex::new(Inner {
                spk,
                searched: false,
                health: None,
            }),
        }));
        Ok(Setup {
            entities,
            actions: vec![
                ActionDesc::entity("media_player", "play_media"),
                ActionDesc::entity("media_player", "media_stop"),
                ActionDesc::entity("media_player", "volume_set"),
                ActionDesc::service("airplay", "self_test"),
                ActionDesc::service("airplay", "discover"),
            ],
        })
    }

    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        self.core()?.run(ctx).await;
        Ok(())
    }

    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<serde_json::Value, PluginError> {
        let core = self.core()?;
        match (call.domain.as_str(), call.name.as_str()) {
            ("media_player", "play_media") => core.play_media(ctx, call).await,
            ("media_player", "media_stop") => core.media_stop(ctx, call).await,
            ("media_player", "volume_set") => core.volume_set(ctx, call).await,
            ("airplay", "self_test") => core.self_test(ctx, call).await,
            ("airplay", "discover") => core.discover(call).await,
            (domain, name) => Err(PluginError::UnknownAction(format!("{domain}.{name}"))),
        }
    }
}
