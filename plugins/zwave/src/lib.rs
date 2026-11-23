//! Lar's Z-Wave integration: door contacts and flood-and-freeze sensors, through the
//! `lar-zwave` driver (Phase 5 plan, D67 to D76). The driver sits behind the [`Stick`] trait,
//! so the plugin is tested with [`fake::FakeStick`] and never needs a port.
//!
//! `mapping` turns reports into entity updates (D68), `real` wraps the driver, and this file
//! holds the entities, the seam and `run` (D71): reopen the stick with backoff, publish only
//! changes, and mark entities `unavailable` when a node or the stick stays silent.

pub mod config;
pub mod fake;
pub mod mapping;
pub mod real;

#[cfg(test)]
mod mapping_tests;
#[cfg(test)]
mod plugin_tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use lar_plugin_api::{
    ActionCall, ActionDesc, Attributes, Ctx, EntityDesc, EntityId, Health, Integration,
    PluginConfig, PluginError, Redactor, Setup, slugify,
};
use lar_zwave::security::SecurityClass;
use lar_zwave::{Event, NodeId};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::mapping::{Mapped, map_report};
use crate::real::RealStick;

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
    /// D125: restarts the stick's Z-Wave chip. Close the stick afterwards.
    async fn soft_reset(&self) -> Result<(), lar_zwave::Error>;
    /// Closes the stick.
    async fn close(&self);
}

/// The actions this plugin offers (D72).
pub const ACTIONS: &[&str] = &["nodes"];

/// The kv key under which last-heard times are saved (D71).
const KV_HEARD: &str = "last_heard";
/// How often the quiet and outage rules are checked.
const TICK: Duration = Duration::from_secs(60);
/// The longest wait between two tries to open the stick.
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// How long `close` may take when the plugin stops.
const CLOSE_CAP: Duration = Duration::from_secs(1);
/// How long to wait after a soft reset before opening the stick again (D125). Z-Wave JS waits
/// for the Serial API Started frame or 1.5 s; opening re-runs the whole start-up, so a few
/// seconds more cost nothing.
const RESET_WAIT: Duration = Duration::from_secs(5);
/// How long the soft reset may take before the stick is closed anyway.
const RESET_CAP: Duration = Duration::from_secs(5);
/// Undecryptable frames in a row from one node before health says so.
const UNDECRYPTABLE_LIMIT: u32 = 3;

/// One configured node and what it owns.
struct NodeRt {
    cfg: NodeConfig,
    entities: Vec<(EntityId, Role)>,
    quiet_secs: f64,
}

impl NodeRt {
    /// "node 9 (Front door)", for health and logs.
    fn label(&self) -> String {
        format!("node {} ({})", self.cfg.id, self.cfg.name)
    }
}

/// What `run` and `call` share.
#[derive(Default)]
struct Shared {
    /// When each node (configured or not) was last heard.
    heard: BTreeMap<NodeId, Timestamp>,
    /// Node ids the stick listed at its last open.
    stick_nodes: BTreeSet<NodeId>,
    /// "stick OK: Z-Wave 7.x, home ABCD1234, 7 nodes", while the stick is open.
    stick_text: Option<String>,
    control: Option<Arc<dyn Control>>,
    /// Unconfigured nodes already named in the log.
    warned: BTreeSet<NodeId>,
}

struct Inner {
    stick: Arc<dyn Stick>,
    nodes: Vec<NodeRt>,
    outage_secs: f64,
    /// D125: seconds in which no node at all is heard before the radio counts as silent.
    radio_silent_secs: f64,
    redact: Redactor,
    shared: Mutex<Shared>,
}

impl Inner {
    fn shared(&self) -> MutexGuard<'_, Shared> {
        // Nothing here can be left half-updated by a panic, so a poisoned lock is still usable.
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn node(&self, id: NodeId) -> Option<&NodeRt> {
        self.nodes.iter().find(|n| n.cfg.id == id)
    }

    /// D72: the node table.
    async fn nodes_table(&self) -> Value {
        let (control, heard, stick_nodes, stick_text) = {
            let s = self.shared();
            (
                s.control.clone(),
                s.heard.clone(),
                s.stick_nodes.clone(),
                s.stick_text.clone(),
            )
        };
        let stats = match control {
            Some(c) => c.stats().await,
            None => Vec::new(),
        };
        let mut ids: BTreeSet<NodeId> = stick_nodes;
        ids.extend(self.nodes.iter().map(|n| n.cfg.id));
        ids.extend(heard.keys().copied());
        ids.extend(stats.iter().map(|s| s.id));
        let rows: Vec<Value> = ids
            .into_iter()
            .map(|id| {
                let cfg = self.node(id).map(|n| &n.cfg);
                let st = stats.iter().find(|s| s.id == id);
                let class = st
                    .and_then(|s| s.class)
                    .or_else(|| cfg.and_then(|c| c.security).map(SecurityClass::from))
                    .map(SecurityClass::name);
                let kind = cfg.map(|c| match c.kind {
                    Kind::Contact => "contact",
                    Kind::Leak => "leak",
                });
                json!({
                    "id": id,
                    "name": cfg.map(|c| c.name.clone()),
                    "kind": kind,
                    "configured": cfg.is_some(),
                    "class": class,
                    "last_heard": heard.get(&id).map(ToString::to_string),
                    "frames": st.map_or(0, |s| s.frames),
                    "decrypt_failures": st.map_or(0, |s| s.decrypt_failures),
                    "plain_dropped": st.map_or(0, |s| s.plain_dropped),
                    "replies_failed": st.map_or(0, |s| s.replies_failed),
                })
            })
            .collect();
        json!({"stick": stick_text, "nodes": rows})
    }

    async fn run(&self, ctx: &Ctx) {
        let saved = match ctx.kv_get_json::<BTreeMap<NodeId, i64>>(KV_HEARD).await {
            Ok(saved) => saved.unwrap_or_default(),
            Err(e) => {
                tracing::warn!("zwave: the saved last-heard times could not be read: {e}");
                BTreeMap::new()
            }
        };
        {
            let mut s = self.shared();
            for (id, secs) in saved {
                if let Ok(t) = Timestamp::from_second(secs) {
                    s.heard.insert(id, t);
                }
            }
        }
        let mut ticker = tokio::time::interval(TICK);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let started = ctx.now();
        let mut lp = Loop {
            inner: self,
            ctx,
            ticker,
            started,
            known: HashMap::new(),
            published: HashMap::new(),
            quiet: BTreeSet::new(),
            outage: false,
            down_since: Some(started),
            radio_heard: started,
            radio_silent: false,
            radio_reset_sent: false,
            stick_down: None,
            undecryptable: BTreeMap::new(),
            reset: BTreeSet::new(),
            health: None,
            dirty: false,
        };
        lp.run().await;
        lp.flush();
    }
}

/// How a session with an open stick ended.
enum Ended {
    /// The plugin was cancelled.
    Cancelled,
    /// The stick went away.
    Lost,
    /// D125: the radio was silent, so the stick got a soft reset and was closed.
    Reset,
}

/// The state of `run`, which only `run` touches.
struct Loop<'a> {
    inner: &'a Inner,
    ctx: &'a Ctx,
    ticker: tokio::time::Interval,
    started: Timestamp,
    /// The last value each entity got from a report.
    known: HashMap<EntityId, (String, Attributes)>,
    /// The last values handed to `publish`.
    published: HashMap<EntityId, (String, Attributes)>,
    /// Nodes silent for longer than their limit.
    quiet: BTreeSet<NodeId>,
    /// The stick has been gone for `outage_secs`.
    outage: bool,
    /// Since when the stick has been unreachable; `None` while it is open.
    down_since: Option<Timestamp>,
    /// D125: when any node was last heard, or the stick last opened if that is later.
    radio_heard: Timestamp,
    /// D125: no node has been heard for `radio_silent_secs`; every entity is unavailable and
    /// the plugin is down until any node speaks.
    radio_silent: bool,
    /// D125: the soft reset for this silence was sent. One per silence: a second would not
    /// help, and the health message already asks for the stick to be unplugged.
    radio_reset_sent: bool,
    /// Why the stick is not open.
    stick_down: Option<String>,
    /// Undecryptable frames in a row, per node.
    undecryptable: BTreeMap<NodeId, u32>,
    /// Nodes that said they were reset at the device.
    reset: BTreeSet<NodeId>,
    health: Option<Health>,
    /// Last-heard times changed since the last save.
    dirty: bool,
}

fn device_class(role: Role) -> &'static str {
    match role {
        Role::Door => "door",
        Role::Tamper => "tamper",
        Role::Leak => "moisture",
        Role::Freeze => "cold",
        Role::Battery => "battery",
    }
}

/// "2 hours", "90 minutes": a silence window for messages.
fn minutes_text(secs: f64) -> String {
    let minutes = (secs / 60.0).round() as u64;
    match minutes {
        60 => "1 hour".into(),
        m if m % 60 == 0 => format!("{} hours", m / 60),
        1 => "1 minute".into(),
        m => format!("{m} minutes"),
    }
}

/// D67: the attributes every entity of a node has.
fn base_attrs(role: Role, node: NodeId) -> Attributes {
    let mut a = Attributes::new();
    a.insert("device_class".into(), json!(device_class(role)));
    a.insert("node_id".into(), json!(node));
    if role == Role::Battery {
        a.insert("unit_of_measurement".into(), json!("%"));
        a.insert("state_class".into(), json!("measurement"));
    }
    a
}

impl Loop<'_> {
    async fn run(&mut self) {
        let mut backoff = Duration::from_secs(1);
        loop {
            let opened = tokio::select! {
                () = self.ctx.cancelled() => return,
                r = self.inner.stick.open() => r,
            };
            match opened {
                Ok(o) => {
                    backoff = Duration::from_secs(1);
                    match self.session(o).await {
                        Ended::Cancelled => return,
                        Ended::Lost => {}
                        Ended::Reset => {
                            // The chip is restarting: give it time before the next start-up.
                            if !self.wait_until(Instant::now() + RESET_WAIT).await {
                                return;
                            }
                            continue;
                        }
                    }
                }
                Err(e) => {
                    let text = self.inner.redact.apply(&e.to_string());
                    tracing::warn!("zwave: cannot open the stick: {text}");
                    self.stick_down = Some(format!("cannot reach the Z-Wave stick: {text}"));
                    self.down_since.get_or_insert(self.ctx.now());
                    self.update_health();
                }
            }
            let deadline = Instant::now() + backoff;
            backoff = (backoff * 2).min(MAX_BACKOFF);
            if !self.wait_until(deadline).await {
                return;
            }
        }
    }

    /// Waits, running the ticks. `false` means the plugin was cancelled.
    async fn wait_until(&mut self, deadline: Instant) -> bool {
        loop {
            tokio::select! {
                () = self.ctx.cancelled() => return false,
                () = tokio::time::sleep_until(deadline) => return true,
                _ = self.ticker.tick() => self.tick(),
            }
        }
    }

    async fn session(&mut self, opened: Opened) -> Ended {
        let Opened {
            info,
            mut events,
            control,
        } = opened;
        let text = format!(
            "stick OK: {}, home {}, {} nodes",
            info.library,
            info.home_id,
            info.nodes.len()
        );
        tracing::info!("zwave: {text}");
        let unknown: Vec<NodeId> = info
            .nodes
            .iter()
            .map(|n| n.id)
            .filter(|&id| id != info.own_node && self.inner.node(id).is_none())
            .collect();
        {
            let mut s = self.inner.shared();
            s.stick_nodes = info.nodes.iter().map(|n| n.id).collect();
            s.stick_nodes.remove(&info.own_node);
            s.stick_text = Some(text);
            s.control = Some(control.clone());
            let new: Vec<NodeId> = unknown
                .into_iter()
                .filter(|id| s.warned.insert(*id))
                .collect();
            if !new.is_empty() {
                tracing::info!("zwave: nodes in the stick but not in the config: {new:?}");
            }
        }
        self.stick_down = None;
        self.down_since = None;
        self.outage = false;
        // A fresh start-up gives the radio a full window again (D125).
        self.radio_heard = self.ctx.now();
        self.refresh();
        loop {
            tokio::select! {
                () = self.ctx.cancelled() => {
                    self.inner.shared().control = None;
                    let _ = tokio::time::timeout(CLOSE_CAP, control.close()).await;
                    return Ended::Cancelled;
                }
                ev = events.recv() => match ev {
                    Some(ev) => self.on_event(&ev),
                    None => {
                        tracing::warn!("zwave: the stick stopped answering");
                        {
                            let mut s = self.inner.shared();
                            s.control = None;
                            s.stick_text = None;
                        }
                        let _ = tokio::time::timeout(CLOSE_CAP, control.close()).await;
                        self.stick_down = Some("the Z-Wave stick stopped answering".into());
                        self.down_since = Some(self.ctx.now());
                        self.update_health();
                        return Ended::Lost;
                    }
                },
                _ = self.ticker.tick() => {
                    self.tick();
                    if self.check_radio() {
                        self.soft_reset(&control).await;
                        return Ended::Reset;
                    }
                }
            }
        }
    }

    /// D125: marks the radio silent once no node has been heard for `radio_silent_secs`.
    /// `true` means a soft reset is due now.
    fn check_radio(&mut self) -> bool {
        if self.inner.nodes.is_empty() {
            return false;
        }
        let silent = self
            .ctx
            .now()
            .duration_since(self.radio_heard)
            .as_secs_f64();
        if silent < self.inner.radio_silent_secs {
            return false;
        }
        if !self.radio_silent {
            self.radio_silent = true;
            tracing::warn!(
                "zwave: no sensor heard for {}; the stick's radio seems stuck",
                minutes_text(self.inner.radio_silent_secs)
            );
            self.refresh();
        }
        !self.radio_reset_sent
    }

    /// D125: sends the soft reset and closes the stick; `run` opens it again.
    async fn soft_reset(&mut self, control: &Arc<dyn Control>) {
        self.radio_reset_sent = true;
        tracing::warn!("zwave: sending the stick a soft reset");
        match tokio::time::timeout(RESET_CAP, control.soft_reset()).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                let text = self.inner.redact.apply(&e.to_string());
                tracing::warn!("zwave: the soft reset failed: {text}");
            }
            Err(_) => tracing::warn!("zwave: the soft reset got no answer"),
        }
        {
            let mut s = self.inner.shared();
            s.control = None;
            s.stick_text = None;
        }
        let _ = tokio::time::timeout(CLOSE_CAP, control.close()).await;
    }

    /// Records that a node spoke, whatever it said (D71).
    fn heard(&mut self, node: NodeId) {
        let now = self.ctx.now();
        self.inner.shared().heard.insert(node, now);
        self.dirty = true;
        self.quiet.remove(&node);
    }

    fn on_event(&mut self, ev: &Event) {
        // Anything at all from a node means the radio hears (D125).
        self.radio_heard = self.ctx.now();
        if self.radio_silent {
            tracing::info!("zwave: a sensor was heard again; the radio works");
        }
        self.radio_silent = false;
        self.radio_reset_sent = false;
        match ev {
            Event::Heard { node } => self.heard(*node),
            Event::Undecryptable { node, reason } => {
                self.heard(*node);
                tracing::debug!("zwave: node {node}: could not decrypt: {reason}");
                *self.undecryptable.entry(*node).or_insert(0) += 1;
            }
            Event::Report { node, report, .. } => {
                self.heard(*node);
                self.undecryptable.remove(node);
                match self.inner.node(*node) {
                    None => {
                        if self.inner.shared().warned.insert(*node) {
                            tracing::info!("zwave: node {node} is not in the config; ignoring it");
                        }
                    }
                    Some(rt) => match map_report(rt.cfg.kind, report) {
                        Mapped::Updates(updates) => {
                            for u in updates {
                                let Some((id, _)) = rt.entities.iter().find(|(_, r)| *r == u.role)
                                else {
                                    continue;
                                };
                                let mut attrs = base_attrs(u.role, *node);
                                if u.low_battery {
                                    attrs.insert("low_battery".into(), json!(true));
                                }
                                self.known.insert(id.clone(), (u.state, attrs));
                            }
                        }
                        Mapped::Reset => {
                            tracing::warn!("zwave: {} was reset at the device", rt.label());
                            self.reset.insert(*node);
                        }
                        Mapped::Nothing => {}
                    },
                }
            }
        }
        self.refresh();
    }

    /// Applies the quiet and outage rules (D71), saves times, and publishes.
    fn tick(&mut self) {
        let now = self.ctx.now();
        if let Some(since) = self.down_since {
            self.outage = now.duration_since(since).as_secs_f64() >= self.inner.outage_secs;
        }
        let heard = self.inner.shared().heard.clone();
        for rt in &self.inner.nodes {
            // A node never heard counts from the start of the plugin.
            let last = heard.get(&rt.cfg.id).copied().unwrap_or(self.started);
            if now.duration_since(last).as_secs_f64() >= rt.quiet_secs {
                self.quiet.insert(rt.cfg.id);
            } else {
                self.quiet.remove(&rt.cfg.id);
            }
        }
        self.flush();
        self.refresh();
    }

    /// Saves the last-heard times if they changed.
    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let saved: BTreeMap<NodeId, i64> = self
            .inner
            .shared()
            .heard
            .iter()
            .map(|(id, t)| (*id, t.as_second()))
            .collect();
        self.ctx.kv_put_json(KV_HEARD, &saved);
    }

    fn refresh(&mut self) {
        self.publish();
        self.update_health();
    }

    /// Publishes what differs from the last publish. Nothing is published for an entity that
    /// has no value yet: its restored state stays until the node speaks (Phase 4 D50).
    fn publish(&mut self) {
        for rt in &self.inner.nodes {
            for (id, role) in &rt.entities {
                let desired = if self.outage || self.radio_silent || self.quiet.contains(&rt.cfg.id)
                {
                    Some(("unavailable".to_string(), base_attrs(*role, rt.cfg.id)))
                } else if let Some(v) = self.known.get(id) {
                    Some(v.clone())
                } else if self.published.contains_key(id) {
                    // It was unavailable and nothing has been reported since.
                    Some(("unknown".to_string(), base_attrs(*role, rt.cfg.id)))
                } else {
                    None
                };
                let Some(desired) = desired else { continue };
                if self.published.get(id) == Some(&desired) {
                    continue;
                }
                match self.ctx.publish(id, desired.0.clone(), desired.1.clone()) {
                    Ok(()) => {
                        self.published.insert(id.clone(), desired);
                    }
                    Err(e) => tracing::warn!("zwave: could not publish {id}: {e}"),
                }
            }
        }
    }

    fn label(&self, node: NodeId) -> String {
        self.inner
            .node(node)
            .map_or_else(|| format!("node {node}"), NodeRt::label)
    }

    fn update_health(&mut self) {
        let health = if let Some(reason) = &self.stick_down {
            Health::Down(reason.clone())
        } else if self.radio_silent {
            Health::Down(format!(
                "No Z-Wave sensor has been heard for {}. Lar sent the stick a soft reset to \
                 restart its radio. If no \"recovered\" message follows within about an hour, \
                 unplug the stick, wait 10 seconds and plug it back in.",
                minutes_text(self.inner.radio_silent_secs)
            ))
        } else {
            let mut reasons: Vec<String> = self
                .undecryptable
                .iter()
                .filter(|(_, n)| **n >= UNDECRYPTABLE_LIMIT)
                .map(|(id, n)| {
                    format!(
                        "{}: {n} frames in a row could not be decrypted",
                        self.label(*id)
                    )
                })
                .collect();
            reasons.extend(
                self.reset
                    .iter()
                    .map(|id| format!("{} was reset at the device", self.label(*id))),
            );
            if reasons.is_empty() {
                Health::Ok
            } else {
                Health::Degraded(reasons.join("; "))
            }
        };
        if self.health.as_ref() != Some(&health) {
            self.ctx.set_health(health.clone());
            self.health = Some(health);
        }
    }
}

/// The Z-Wave plugin.
#[derive(Default)]
pub struct Zwave {
    inner: Option<Arc<Inner>>,
    stick_override: Option<Arc<dyn Stick>>,
}

impl fmt::Debug for Zwave {
    // Shows no config at all, so no key can reach a log (rule 6).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Zwave")
            .field("nodes", &self.inner.as_ref().map(|i| i.nodes.len()))
            .finish()
    }
}

impl Zwave {
    /// A plugin that uses this stick instead of opening the port (as `Deco::with_test_api`).
    pub fn with_test_stick(stick: Arc<dyn Stick>) -> Self {
        Zwave {
            inner: None,
            stick_override: Some(stick),
        }
    }

    fn inner(&self) -> Result<&Arc<Inner>, PluginError> {
        self.inner
            .as_ref()
            .ok_or_else(|| PluginError::Config("used before setup".into()))
    }
}

fn node_entity_name(node: &NodeConfig, role: Role) -> String {
    match role {
        Role::Door => node.name.clone(),
        Role::Tamper => format!("{} tamper", node.name),
        Role::Leak => format!("{} leak", node.name),
        Role::Freeze => format!("{} freeze", node.name),
        Role::Battery => format!("{} battery", node.name),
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

    async fn setup(&mut self, _ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        let cfg: ZwaveConfig = config.parse()?;
        let controller_cfg = validate(&cfg).map_err(PluginError::Config)?;
        let mut secrets = config.redact.clone();
        secrets.extend(
            [
                &cfg.keys.s2_access_control,
                &cfg.keys.s2_authenticated,
                &cfg.keys.s2_unauthenticated,
            ]
            .into_iter()
            .flatten()
            .cloned(),
        );
        let mut entities = Vec::new();
        let mut nodes = Vec::new();
        for n in &cfg.nodes {
            let list = entities_for(n);
            for (id, role) in &list {
                entities.push(EntityDesc {
                    id: id.clone(),
                    name: Some(node_entity_name(n, *role)),
                });
            }
            nodes.push(NodeRt {
                cfg: n.clone(),
                entities: list,
                quiet_secs: n.quiet_after_hours.unwrap_or(cfg.quiet_after_hours) * 3600.0,
            });
        }
        let stick: Arc<dyn Stick> = match &self.stick_override {
            Some(s) => s.clone(),
            None => Arc::new(RealStick::new(controller_cfg)),
        };
        self.inner = Some(Arc::new(Inner {
            stick,
            nodes,
            outage_secs: cfg.outage_secs as f64,
            radio_silent_secs: cfg.radio_silent_after_minutes as f64 * 60.0,
            redact: Redactor::new(secrets),
            shared: Mutex::new(Shared::default()),
        }));
        let actions = ACTIONS
            .iter()
            .map(|name| ActionDesc::service("zwave", name))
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
            ("zwave", "nodes") => Ok(inner.nodes_table().await),
            (d, n) => Err(PluginError::UnknownAction(format!("{d}.{n}"))),
        }
    }
}
