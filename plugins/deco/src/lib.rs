//! The Deco integration (Phase 4 plan): who is home, read from the TP-Link Deco's local API.
//!
//! Lar logs in to the main Deco once, lists the connected devices every 30 seconds and turns that
//! into a `device_tracker` per person, `binary_sensor.adult_home` and `sensor.deco_clients_online`.
//! `session::HttpDeco` talks to the Deco; `presence::Presence` holds the rules; both sit behind
//! [`DecoApi`] and plain data so each can be tested alone.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::anyhow;
use async_trait::async_trait;
use lar_plugin_api::{
    ActionCall, ActionDesc, Attributes, Ctx, EntityDesc, EntityId, Health, Integration,
    PluginConfig, PluginError, Redactor, Setup, slugify,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use crate::crypto::SystemRandom;
use crate::model::{Client, DecoUnit, Mac};
use crate::presence::{Presence, Saved, Snapshot, Where};
use crate::session::{HttpDeco, LoginLimits, SessionConfig};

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

/// The kv key under which people's last sightings are saved (D50).
const KV_KEY: &str = "presence";

/// The longest wait between two looks at the clock, so `unavailable` arrives on time.
const TICK: Duration = Duration::from_secs(10);

/// How long `logout` may take when the plugin stops.
const LOGOUT_CAP: Duration = Duration::from_secs(1);

/// What a finished poll tells `deco.refresh`.
#[derive(Clone, Debug)]
struct Done {
    /// The highest refresh request that was made before this poll started.
    served: u64,
    /// The number of clients listed, or why the poll failed.
    result: Result<usize, String>,
}

/// What `run` and `call` share, built by `setup`.
struct Inner {
    api: Arc<dyn DecoApi>,
    people: Vec<PersonConfig>,
    /// Entity id per person slug.
    tracker_ids: Vec<(String, EntityId)>,
    adult_id: EntityId,
    online_id: EntityId,
    /// Which person owns a MAC.
    owners: BTreeMap<Mac, String>,
    consider_home: Duration,
    outage: Duration,
    poll: Duration,
    units_every: Duration,
    refresh_wait: Duration,
    redact: Redactor,
    /// The `deco.clients` answer, rebuilt after every working poll.
    cache: Mutex<Value>,
    /// Wakes the loop for an immediate poll.
    wake: Notify,
    /// Counts `deco.refresh` requests.
    requests: AtomicU64,
    done: watch::Sender<Done>,
}

/// The Deco plugin.
#[derive(Default)]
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

    fn inner(&self) -> Result<&Arc<Inner>, PluginError> {
        self.inner
            .as_ref()
            .ok_or_else(|| PluginError::Config("used before setup".into()))
    }
}

fn entity_id(s: String) -> Result<EntityId, PluginError> {
    EntityId::new(s).map_err(|e| PluginError::Config(e.to_string()))
}

fn empty_clients() -> Value {
    json!({"updated": null, "units": [], "clients": []})
}

impl Inner {
    /// The `deco.clients` answer (D53) for one poll.
    fn clients_json(
        &self,
        at: jiff::Timestamp,
        units: &[DecoUnit],
        clients: &[Client],
    ) -> (Value, usize) {
        // The same device can be listed under two units; keep the online one, then the first.
        let mut best: Vec<&Client> = Vec::new();
        let mut index: HashMap<Mac, usize> = HashMap::new();
        for c in clients {
            match index.get(&c.mac) {
                Some(&i) => {
                    if !best[i].online && c.online {
                        best[i] = c;
                    }
                }
                None => {
                    index.insert(c.mac, best.len());
                    best.push(c);
                }
            }
        }
        let unit_name = |c: &Client| -> Option<String> {
            let mac = c.unit?;
            units.iter().find(|u| u.mac == mac).map(|u| u.name.clone())
        };
        let mut rows: Vec<(Option<String>, &Client)> =
            best.into_iter().map(|c| (unit_name(c), c)).collect();
        rows.sort_by(|(ua, a), (ub, b)| {
            ua.cmp(ub)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.mac.cmp(&b.mac))
        });
        let count = rows.len();
        let clients: Vec<Value> = rows
            .into_iter()
            .map(|(unit, c)| {
                json!({
                    "mac": c.mac.to_string(),
                    "name": c.name,
                    "ip": c.ip,
                    "unit": unit,
                    "connection": c.connection.label(),
                    "interface": c.interface,
                    "online": c.online,
                    "person": self.owners.get(&c.mac),
                })
            })
            .collect();
        let units: Vec<Value> = units
            .iter()
            .map(|u| {
                json!({
                    "mac": u.mac.to_string(),
                    "name": u.name,
                    "ip": u.ip,
                    "main": u.main,
                    "model": u.model,
                    "firmware": u.firmware,
                })
            })
            .collect();
        (
            json!({"updated": at.to_string(), "units": units, "clients": clients}),
            count,
        )
    }

    fn set_cache(&self, v: Value) {
        *self.cache.lock().unwrap_or_else(PoisonError::into_inner) = v;
    }

    fn cached(&self) -> Value {
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// `deco.refresh`: polls at once and waits for that poll.
    async fn refresh(&self) -> Result<Value, PluginError> {
        let mine = self.requests.fetch_add(1, Ordering::SeqCst) + 1;
        let mut rx = self.done.subscribe();
        self.wake.notify_one();
        let waited = tokio::time::timeout(self.refresh_wait, rx.wait_for(|d| d.served >= mine));
        let done = match waited.await {
            Ok(Ok(d)) => d.clone(),
            Ok(Err(_)) => return Err(PluginError::Other(anyhow!("the plugin is stopping"))),
            Err(_) => {
                return Err(PluginError::Other(anyhow!(
                    "no answer from the Deco within {} s",
                    self.refresh_wait.as_secs_f64().ceil()
                )));
            }
        };
        match done.result {
            Ok(n) => Ok(json!({"clients": n})),
            Err(msg) => Err(PluginError::Other(anyhow!(msg))),
        }
    }

    async fn run(&self, ctx: &Ctx) {
        let saved = match ctx.kv_get_json::<Saved>(KV_KEY).await {
            Ok(saved) => saved.unwrap_or_default(),
            Err(e) => {
                tracing::warn!("deco: the saved presence could not be read, starting empty: {e}");
                Saved::new()
            }
        };
        let presence = Presence::new(&self.people, self.consider_home, self.outage, saved);
        let mut lp = Loop {
            inner: self,
            ctx,
            presence,
            units: Vec::new(),
            units_at: None,
            host_names: BTreeMap::new(),
            published: HashMap::new(),
            health: None,
            fail_since: None,
            degraded: String::new(),
            last_error: String::new(),
            down_reason: None,
            wrong_password: None,
        };
        lp.run().await;
        lp.shutdown().await;
    }
}

/// What a poll adds up to, before it is published.
type Desired = Vec<(EntityId, String, Attributes)>;

/// The state of `run`, which only `run` touches.
struct Loop<'a> {
    inner: &'a Inner,
    ctx: &'a Ctx,
    presence: Presence,
    units: Vec<DecoUnit>,
    /// When the units list is read next; `None`: now.
    units_at: Option<Instant>,
    /// The name each tracked device gave itself in the last poll that saw it.
    host_names: BTreeMap<Mac, String>,
    /// The last values handed to `publish`.
    published: HashMap<EntityId, (String, Attributes)>,
    health: Option<Health>,
    /// When polls started failing; `None` while they work.
    fail_since: Option<jiff::Timestamp>,
    /// The `Degraded` reason for the failure now going on.
    degraded: String,
    last_error: String,
    /// Fixed when the plugin goes `Down` so the reason does not change every minute.
    down_reason: Option<String>,
    /// D47: set by a rejected password; no more polls until the plugin restarts.
    wrong_password: Option<String>,
}

impl Loop<'_> {
    async fn run(&mut self) {
        let inner = self.inner;
        let ctx = self.ctx;
        let tick = TICK.min(inner.poll);
        let mut next_poll = Instant::now();
        loop {
            let mut due = false;
            let mut asked = false;
            tokio::select! {
                () = ctx.cancelled() => return,
                () = tokio::time::sleep_until(next_poll) => due = true,
                () = inner.wake.notified() => asked = true,
                () = tokio::time::sleep(tick) => {}
            }
            if due || asked {
                let served = inner.requests.load(Ordering::SeqCst);
                let result = if let Some(msg) = &self.wrong_password {
                    // Nothing is sent to the Deco any more, but a caller still gets an answer.
                    Err(msg.clone())
                } else {
                    match self.poll().await {
                        Some(r) => r,
                        None => return,
                    }
                };
                next_poll = Instant::now() + inner.poll;
                if asked || self.wrong_password.is_none() {
                    inner.done.send_replace(Done { served, result });
                }
            }
            self.update_health();
            self.publish();
        }
    }

    /// One poll: units when due, then clients. `None` means the plugin was cancelled.
    async fn poll(&mut self) -> Option<Result<usize, String>> {
        let ctx = self.ctx;
        let gathered = tokio::select! {
            () = ctx.cancelled() => return None,
            r = self.gather() => r,
        };
        let now = ctx.now();
        Some(match gathered {
            Ok(clients) => Ok(self.succeeded(now, &clients)),
            Err(e) => Err(self.failed(now, &e)),
        })
    }

    async fn gather(&mut self) -> Result<Vec<Client>, ApiError> {
        let api = self.inner.api.clone();
        if self.units_at.is_none_or(|t| Instant::now() >= t) {
            match api.units().await {
                Ok(units) => {
                    self.units = units;
                    self.units_at = Some(Instant::now() + self.inner.units_every);
                }
                Err(e @ (ApiError::WrongPassword { .. } | ApiError::LoginBackoff(_))) => {
                    return Err(e);
                }
                // Keep the last good list; it is read again at the next poll.
                Err(e) => tracing::debug!("deco: the units list failed: {e}"),
            }
        }
        let mut clients = Vec::new();
        let mut any_failed = false;
        for unit in &self.units {
            match api.clients(Some(unit.mac)).await {
                Ok(c) => clients.extend(c),
                Err(e @ (ApiError::WrongPassword { .. } | ApiError::LoginBackoff(_))) => {
                    return Err(e);
                }
                Err(e) => {
                    tracing::debug!("deco: the clients of one unit failed: {e}");
                    any_failed = true;
                }
            }
        }
        // D48: with no unit list, or with a unit that did not answer, "default" lists every
        // client. A unit that is missing must not make its people look gone, so the poll
        // counts as working only if "default" answers.
        if self.units.is_empty() || any_failed {
            clients.extend(api.clients(None).await?);
        }
        Ok(clients)
    }

    fn succeeded(&mut self, now: jiff::Timestamp, clients: &[Client]) -> usize {
        let inner = self.inner;
        let unit_names: BTreeMap<Mac, String> =
            self.units.iter().map(|u| (u.mac, u.name.clone())).collect();
        self.presence.observe(now, clients, &unit_names);
        for c in clients.iter().filter(|c| c.online) {
            if inner.owners.contains_key(&c.mac) {
                self.host_names.insert(c.mac, c.name.clone());
            }
        }
        let (saved, changed) = self.presence.take_saved();
        if changed {
            self.ctx.kv_put_json(KV_KEY, &saved);
        }
        let (cache, count) = inner.clients_json(now, &self.units, clients);
        inner.set_cache(cache);
        self.fail_since = None;
        self.down_reason = None;
        self.last_error.clear();
        count
    }

    fn failed(&mut self, now: jiff::Timestamp, e: &ApiError) -> String {
        let message = self.inner.redact.apply(&e.to_string());
        match e {
            ApiError::WrongPassword { .. } => {
                tracing::error!("deco: {message}; no more logins until the plugin restarts");
                self.wrong_password = Some(message.clone());
            }
            ApiError::LoginBackoff(_) => self.degraded.clone_from(&message),
            _ => self.degraded = "the Deco is not answering".to_string(),
        }
        tracing::debug!("deco: poll failed: {message}");
        self.fail_since.get_or_insert(now);
        self.last_error.clone_from(&message);
        message
    }

    /// Seconds the polls have been failing, if they are.
    fn failing_for(&self) -> Option<f64> {
        let since = self.fail_since?;
        Some(self.ctx.now().duration_since(since).as_secs_f64())
    }

    fn outage_reached(&self) -> bool {
        self.failing_for()
            .is_some_and(|s| s >= self.inner.outage.as_secs_f64())
    }

    fn update_health(&mut self) {
        let health = if let Some(msg) = &self.wrong_password {
            Health::Down(msg.clone())
        } else if self.fail_since.is_none() {
            if self.health.is_none() && !self.presence.has_observed() {
                return;
            }
            Health::Ok
        } else if self.outage_reached() {
            let minutes = (self.failing_for().unwrap_or_default() / 60.0) as u64;
            let reason = self.down_reason.get_or_insert_with(|| {
                format!(
                    "the Deco has not answered for {} minutes: {}",
                    minutes.max(1),
                    self.last_error
                )
            });
            Health::Down(reason.clone())
        } else {
            Health::Degraded(self.degraded.clone())
        };
        if self.health.as_ref() != Some(&health) {
            self.ctx.set_health(health.clone());
            self.health = Some(health);
        }
    }

    /// Publishes what changed since the last publish (D52). Nothing goes out before the first
    /// working poll (D50), unless the outage has already lasted long enough to say so.
    fn publish(&mut self) {
        let now = self.ctx.now();
        let snap = if self.presence.has_observed() {
            self.presence.snapshot(now)
        } else if self.outage_reached() {
            let mut s = self.presence.snapshot(now);
            for t in &mut s.trackers {
                t.state = Where::Unavailable;
                t.away_since = None;
            }
            s.adult_home = Where::Unavailable;
            s.online = None;
            s
        } else {
            return;
        };
        let desired = self.desired(&snap);
        for (id, state, attrs) in desired {
            let same = self
                .published
                .get(&id)
                .is_some_and(|(s, a)| *s == state && *a == attrs);
            if same {
                continue;
            }
            match self.ctx.publish(&id, state.clone(), attrs.clone()) {
                Ok(()) => {
                    self.published.insert(id, (state, attrs));
                }
                Err(e) => tracing::warn!("deco: could not publish {id}: {e}"),
            }
        }
    }

    fn desired(&self, snap: &Snapshot) -> Desired {
        let inner = self.inner;
        let mut out: Desired = Vec::new();
        for t in &snap.trackers {
            let Some((_, id)) = inner.tracker_ids.iter().find(|(slug, _)| *slug == t.slug) else {
                continue;
            };
            let mut a = Attributes::new();
            a.insert("friendly_name".into(), json!(t.name));
            a.insert("source_type".into(), json!("router"));
            if let Some(s) = &t.seen {
                a.insert("mac".into(), json!(s.mac.to_string()));
                if let Some(ip) = &s.ip {
                    a.insert("ip".into(), json!(ip));
                }
                if let Some(name) = self.host_names.get(&s.mac) {
                    a.insert("host_name".into(), json!(name));
                }
                if let Some(unit) = &s.unit {
                    a.insert("deco".into(), json!(unit));
                }
                if let Some(c) = &s.connection {
                    a.insert("connection".into(), json!(c));
                }
            }
            if let Some(since) = t.away_since {
                a.insert("away_since".into(), json!(since.to_string()));
            }
            out.push((id.clone(), t.state.as_str().to_string(), a));
        }
        let mut home: Vec<&str> = snap
            .trackers
            .iter()
            .filter(|t| t.adult && t.state == Where::Home)
            .map(|t| t.name.as_str())
            .collect();
        home.sort_unstable();
        let mut a = Attributes::new();
        a.insert("friendly_name".into(), json!("Adult home"));
        a.insert("device_class".into(), json!("presence"));
        a.insert("people_home".into(), json!(home));
        let state = match snap.adult_home {
            Where::Home => "on",
            Where::NotHome => "off",
            other => other.as_str(),
        };
        out.push((inner.adult_id.clone(), state.to_string(), a));
        let mut a = Attributes::new();
        a.insert("friendly_name".into(), json!("Devices online"));
        a.insert("state_class".into(), json!("measurement"));
        a.insert("icon".into(), json!("mdi:lan-connect"));
        let state = snap
            .online
            .map_or_else(|| "unavailable".to_string(), |n| n.to_string());
        out.push((inner.online_id.clone(), state, a));
        out
    }

    /// Saves the last sightings and logs out, within 1 s (D50).
    async fn shutdown(&mut self) {
        if self.presence.has_observed() {
            let (saved, _) = self.presence.take_saved();
            self.ctx.kv_put_json(KV_KEY, &saved);
        }
        let _ = tokio::time::timeout(LOGOUT_CAP, self.inner.api.logout()).await;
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

    async fn setup(&mut self, ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        let mut cfg: DecoConfig = config.parse()?;
        validate(&mut cfg)?;
        let secs = Duration::from_secs;
        let mut entities = Vec::new();
        let mut tracker_ids = Vec::new();
        let mut owners = BTreeMap::new();
        for p in &cfg.people {
            let slug = slugify(&p.name);
            let id = entity_id(format!("device_tracker.{slug}"))?;
            entities.push(EntityDesc {
                id: id.clone(),
                name: Some(p.name.clone()),
            });
            tracker_ids.push((slug, id));
            for m in &p.macs {
                if let Some(mac) = Mac::parse(m) {
                    owners.insert(mac, p.name.clone());
                }
            }
        }
        let adult_id = entity_id(ADULT_HOME.to_string())?;
        let online_id = entity_id(ONLINE.to_string())?;
        entities.push(EntityDesc {
            id: adult_id.clone(),
            name: Some("Adult home".into()),
        });
        entities.push(EntityDesc {
            id: online_id.clone(),
            name: Some("Devices online".into()),
        });

        let api: Arc<dyn DecoApi> = match &self.api_override {
            Some(api) => api.clone(),
            None => Arc::new(HttpDeco::new(
                ctx.http().clone(),
                SessionConfig {
                    base: cfg.host.clone(),
                    username: cfg.username.clone(),
                    password: cfg.password.clone(),
                    timeout: secs(cfg.request_timeout_secs),
                },
                LoginLimits::default(),
                Box::new(SystemRandom),
            )),
        };
        let t = self.timings;
        let (done, _) = watch::channel(Done {
            served: 0,
            result: Ok(0),
        });
        self.inner = Some(Arc::new(Inner {
            api,
            people: cfg.people.clone(),
            tracker_ids,
            adult_id,
            online_id,
            owners,
            consider_home: t.consider_home.unwrap_or(secs(cfg.consider_home_secs)),
            outage: t.outage.unwrap_or(secs(cfg.outage_secs)),
            poll: t.poll.unwrap_or(secs(cfg.poll_interval_secs)),
            units_every: t.units.unwrap_or(secs(cfg.device_list_interval_secs)),
            refresh_wait: t.refresh_wait.unwrap_or(secs(10)),
            redact: Redactor::new(vec![cfg.password.clone()]),
            cache: Mutex::new(empty_clients()),
            wake: Notify::new(),
            requests: AtomicU64::new(0),
            done,
        }));
        let actions = ACTIONS
            .iter()
            .map(|name| ActionDesc::service("deco", name))
            .collect();
        Ok(Setup { entities, actions })
    }

    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        let inner = self.inner()?.clone();
        inner.run(&ctx).await;
        Ok(())
    }

    async fn call(&self, _ctx: &Ctx, call: ActionCall) -> Result<Value, PluginError> {
        let inner = self.inner()?;
        match (call.domain.as_str(), call.name.as_str()) {
            ("deco", "clients") => Ok(inner.cached()),
            ("deco", "refresh") => inner.refresh().await,
            (d, n) => Err(PluginError::UnknownAction(format!("{d}.{n}"))),
        }
    }
}
