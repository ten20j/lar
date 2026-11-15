//! The alarm integration (Phase 7 plan): a Home Assistant style `alarm_control_panel` and an
//! auto-arm switch. It owns the states, delays, sensor watching and persistence; the siren and
//! the pushes are automations (D97).
//!
//! Card F0 wrote the entity ids; card MA the state machine; card AP the plugin around it.
//!
//! All mutable state sits behind one `std::sync::Mutex`, never held across an `.await`. Every
//! change is: step the machine, save it to `kv` if it changed, then publish. The three parts are
//! synchronous, so doing them under the lock keeps `kv`, the bus and memory in step.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use lar_plugin_api::{
    ActionCall, ActionDesc, Attributes, Ctx, EntityDesc, EntityId, Event, Health, Integration,
    PluginConfig, PluginError, Setup,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast};

pub mod config;
pub mod machine;

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod plugin_tests;

pub use config::{AlarmConfig, Mode, ModeConfig, OpenPolicy, SensorConfig};
pub use machine::{Input, Machine, Outcome, Phase, Reading, View};

/// The entity actions the plugin declares in `setup` (section 5.5): five on the panel, two on the
/// auto-arm switch.
pub const ENTITY_ACTIONS: &[(&str, &str)] = &[
    ("alarm_control_panel", "alarm_arm_home"),
    ("alarm_control_panel", "alarm_arm_away"),
    ("alarm_control_panel", "alarm_arm_night"),
    ("alarm_control_panel", "alarm_disarm"),
    ("alarm_control_panel", "alarm_trigger"),
    ("switch", "turn_on"),
    ("switch", "turn_off"),
];

/// The `kv` key holding the whole machine (D104).
const KV_MACHINE: &str = "machine";
/// The `kv` key holding the auto-arm switch (D106).
const KV_AUTO_ARM: &str = "auto_arm";
/// The longest `changed_by` text, in characters.
const MAX_CHANGED_BY: usize = 64;
/// The longest sleep: a wall-clock jump can then delay a deadline by at most this long.
const MAX_SLEEP: Duration = Duration::from_secs(3600);

/// Reads the hub through `Ctx`, so the machine sees the doors as they are right now.
struct CtxView<'a>(&'a Ctx);

fn reading_of(state: &str) -> Reading {
    match state {
        "on" => Reading::Open,
        "off" => Reading::Closed,
        _ => Reading::Missing,
    }
}

impl View for CtxView<'_> {
    fn reading(&self, sensor: &EntityId) -> Reading {
        self.0
            .state(sensor.as_str())
            .map_or(Reading::Missing, |s| reading_of(&s.state))
    }
    fn tampered(&self, tamper: &EntityId) -> bool {
        self.0
            .state(tamper.as_str())
            .is_some_and(|s| s.state == "on")
    }
    fn name(&self, entity: &EntityId) -> String {
        self.0
            .state(entity.as_str())
            .and_then(|s| {
                s.attributes
                    .get("friendly_name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| entity.to_string())
    }
}

/// Everything behind the lock.
struct Core {
    machine: Machine,
    auto_arm: bool,
    /// The last reading seen of each door, so an opening is judged against what we saw, not
    /// against what the bus says (the bus may have lagged, or we may not have been running).
    doors: BTreeMap<EntityId, Reading>,
    /// The last tamper state seen.
    tampers: BTreeMap<EntityId, bool>,
    /// What was last published, so an unchanged entity isn't published again.
    last_panel: Option<(String, Attributes)>,
    last_switch: Option<bool>,
    last_health: Option<Health>,
    /// How many times `run` has started.
    runs: u32,
    /// The receiver `setup` took, for the first `run`: it misses nothing since `setup`.
    rx: Option<broadcast::Receiver<Event>>,
}

/// What `setup` builds and `run` and `call` share.
struct Inner {
    cfg: AlarmConfig,
    core: Mutex<Core>,
    /// Rings when a deadline may have moved, so `run` recomputes its sleep.
    notify: Notify,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, Core> {
        // A panic elsewhere must not stop the alarm from answering.
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_door(&self, e: &EntityId) -> bool {
        self.cfg.sensors.iter().any(|s| &s.entity == e)
    }

    fn is_tamper(&self, e: &EntityId) -> bool {
        self.cfg
            .sensors
            .iter()
            .any(|s| s.tamper.as_ref() == Some(e))
    }

    /// Steps the machine. A changed machine is saved and everything is published. This compares
    /// the machine before and after: a `Refused` arm may still have recorded `last_arm_failure`.
    fn step(&self, ctx: &Ctx, core: &mut Core, input: Input<'_>) -> Outcome {
        let before = core.machine.clone();
        let outcome = core
            .machine
            .step(&self.cfg, &CtxView(ctx), input, ctx.now());
        if core.machine != before {
            ctx.kv_put_json(KV_MACHINE, &core.machine);
            self.notify.notify_one();
        }
        self.publish_all(ctx, core);
        outcome
    }

    /// Publishes the panel, the switch and the health, each only if it changed.
    fn publish_all(&self, ctx: &Ctx, core: &mut Core) {
        let state = core.machine.state().to_string();
        let attrs = core.machine.attributes(&self.cfg, &CtxView(ctx));
        let panel = (state, attrs);
        if core.last_panel.as_ref() != Some(&panel) {
            if let Err(e) = ctx.publish(&self.cfg.entity_id(), panel.0.clone(), panel.1.clone()) {
                tracing::error!("alarm: cannot publish the panel: {e}");
            }
            core.last_panel = Some(panel.clone());
        }
        if core.last_switch != Some(core.auto_arm) {
            let state = if core.auto_arm { "on" } else { "off" };
            if let Err(e) = ctx.publish(&self.cfg.switch_id(), state, Attributes::new()) {
                tracing::error!("alarm: cannot publish the switch: {e}");
            }
            core.last_switch = Some(core.auto_arm);
        }
        let health = self.health(&panel.1);
        if core.last_health.as_ref() != Some(&health) {
            ctx.set_health(health.clone());
            core.last_health = Some(health);
        }
    }

    /// `Ok`, or `Degraded` naming each quiet door (D102). `Health::Ok` carries no text, so the
    /// plan's "disarmed; 5 doors watched" is not expressible; the panel's state shows it.
    fn health(&self, attrs: &Attributes) -> Health {
        let quiet: Vec<&str> = attrs
            .get("unavailable_sensors")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if !quiet.is_empty() {
            return Health::Degraded(format!("doors not reporting: {}", quiet.join(", ")));
        }
        Health::Ok
    }

    /// A door changed. `new` is its reading now.
    fn observe_door(&self, ctx: &Ctx, core: &mut Core, entity: &EntityId, new: Reading) {
        let old = core
            .doors
            .insert(entity.clone(), new)
            .unwrap_or(Reading::Missing);
        if old != new {
            self.step(
                ctx,
                core,
                Input::Sensor {
                    entity,
                    from: old,
                    to: new,
                },
            );
        } else {
            // Attributes such as the open doors may still differ.
            self.publish_all(ctx, core);
        }
    }

    /// A tamper entity changed.
    fn observe_tamper(&self, ctx: &Ctx, core: &mut Core, entity: &EntityId, on: bool) {
        let old = core.tampers.insert(entity.clone(), on).unwrap_or(false);
        if old != on {
            self.step(ctx, core, Input::Tamper { entity, on });
        }
    }

    /// Reads every door and tamper again: after a lag, and when `run` starts again.
    fn reread(&self, ctx: &Ctx, core: &mut Core) {
        let view = CtxView(ctx);
        for s in &self.cfg.sensors {
            self.observe_door(ctx, core, &s.entity, view.reading(&s.entity));
            if let Some(t) = &s.tamper {
                self.observe_tamper(ctx, core, t, view.tampered(t));
            }
        }
        self.publish_all(ctx, core);
    }

    fn handle_event(&self, ctx: &Ctx, event: Event) {
        // The panel's and the switch's own events are neither doors nor tampers: ignored.
        let Event::StateChanged { entity_id, new, .. } = event else {
            return;
        };
        let door = self.is_door(&entity_id);
        if !door && !self.is_tamper(&entity_id) {
            return;
        }
        let mut core = self.lock();
        if door {
            self.observe_door(ctx, &mut core, &entity_id, reading_of(&new.state));
        } else {
            self.observe_tamper(ctx, &mut core, &entity_id, new.state == "on");
        }
    }

    /// How long until the machine's deadline; `None` when there is none.
    fn next_wait(&self, ctx: &Ctx) -> Option<Duration> {
        let until = self.lock().machine.until?;
        let secs = until.duration_since(ctx.now()).as_secs_f64().max(0.0);
        Some(Duration::from_secs_f64(secs).min(MAX_SLEEP))
    }

    fn handle_deadline(&self, ctx: &Ctx) {
        let mut core = self.lock();
        self.step(ctx, &mut core, Input::Deadline);
    }
}

/// The alarm plugin; `setup` fills in the config and the state.
#[derive(Default)]
pub struct Alarm {
    inner: Option<Arc<Inner>>,
}

impl Alarm {
    fn inner(&self) -> Result<&Arc<Inner>, PluginError> {
        self.inner
            .as_ref()
            .ok_or_else(|| PluginError::Config("used before setup".into()))
    }
}

/// The `force`, `changed_by` and `code` fields of an action's data.
fn parse_data(data: &Value) -> Result<(bool, String), PluginError> {
    let empty = serde_json::Map::new();
    let map = match data {
        Value::Null => &empty,
        Value::Object(m) => m,
        _ => return Err(PluginError::BadData("data must be an object".into())),
    };
    let force = match map.get("force") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(PluginError::BadData("force must be true or false".into())),
    };
    let by = match map.get("changed_by") {
        None | Some(Value::Null) => "automation".to_string(),
        Some(Value::String(s)) if s.chars().count() <= MAX_CHANGED_BY => s.clone(),
        Some(Value::String(_)) => {
            return Err(PluginError::BadData(format!(
                "changed_by must be at most {MAX_CHANGED_BY} characters"
            )));
        }
        Some(_) => return Err(PluginError::BadData("changed_by must be text".into())),
    };
    // `code` is accepted and ignored: there are no codes (D103).
    Ok((force, by))
}

/// The one target must be `want`.
fn check_target(call: &ActionCall, want: &EntityId) -> Result<(), PluginError> {
    match call.target.as_slice() {
        [one] if one == want => Ok(()),
        _ => Err(PluginError::BadData(format!(
            "{}.{} must target {want}",
            call.domain, call.name
        ))),
    }
}

#[async_trait]
impl Integration for Alarm {
    fn domain(&self) -> &'static str {
        "alarm"
    }

    fn config_schema(&self) -> schemars::Schema {
        schemars::schema_for!(AlarmConfig)
    }

    async fn setup(&mut self, ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError> {
        let cfg: AlarmConfig = config.parse()?;
        cfg.validate().map_err(PluginError::Config)?;
        // Subscribe first, so the first `run` misses no change since now.
        let rx = ctx.subscribe();
        let now = ctx.now();
        let mut machine = match ctx.kv_get_json::<Machine>(KV_MACHINE).await {
            Ok(Some(m)) => m,
            Ok(None) => Machine::new(now),
            Err(e) => {
                // A damaged save must not keep the alarm from starting.
                tracing::warn!("alarm: ignoring the saved state: {e}");
                Machine::new(now)
            }
        };
        let auto_arm = match ctx.kv_get_json::<bool>(KV_AUTO_ARM).await {
            Ok(v) => v.unwrap_or(true),
            Err(e) => {
                tracing::warn!("alarm: ignoring the saved auto-arm switch: {e}");
                true
            }
        };
        let view = CtxView(ctx);
        let before = machine.clone();
        machine.step(&cfg, &view, Input::Restored, now);
        if machine != before {
            ctx.kv_put_json(KV_MACHINE, &machine);
        }
        let mut doors = BTreeMap::new();
        let mut tampers = BTreeMap::new();
        for s in &cfg.sensors {
            doors.insert(s.entity.clone(), view.reading(&s.entity));
            if let Some(t) = &s.tamper {
                tampers.insert(t.clone(), view.tampered(t));
            }
        }
        let entities = vec![
            EntityDesc {
                id: cfg.entity_id(),
                name: Some(cfg.name.clone()),
            },
            EntityDesc {
                id: cfg.switch_id(),
                name: Some(format!("{} auto-arm", cfg.name)),
            },
        ];
        let actions = ENTITY_ACTIONS
            .iter()
            .map(|(domain, name)| ActionDesc::entity(domain, name))
            .collect();
        // No publish here: entities exist only once `setup` returns, so `run` publishes.
        self.inner = Some(Arc::new(Inner {
            cfg,
            core: Mutex::new(Core {
                machine,
                auto_arm,
                doors,
                tampers,
                last_panel: None,
                last_switch: None,
                last_health: None,
                runs: 0,
                rx: Some(rx),
            }),
            notify: Notify::new(),
        }));
        Ok(Setup { entities, actions })
    }

    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        let inner = self.inner()?.clone();
        let mut rx = {
            let mut core = inner.lock();
            core.runs += 1;
            let first = core.runs == 1;
            // Subscribe before re-reading, so nothing falls between the two.
            let stored = core.rx.take();
            let rx = match stored {
                Some(rx) if first => rx,
                _ => ctx.subscribe(),
            };
            core.last_panel = None;
            core.last_switch = None;
            core.last_health = None;
            if first {
                inner.publish_all(&ctx, &mut core);
            } else {
                // Doors may have moved while no `run` was watching.
                inner.reread(&ctx, &mut core);
            }
            rx
        };
        let mut bus_open = true;
        loop {
            let wait = inner.next_wait(&ctx);
            let sleeper = async {
                match wait {
                    Some(d) => tokio::time::sleep(d).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = ctx.cancelled() => return Ok(()),
                () = inner.notify.notified() => {}
                () = sleeper => inner.handle_deadline(&ctx),
                event = rx.recv(), if bus_open => match event {
                    Ok(event) => inner.handle_event(&ctx, event),
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let mut core = inner.lock();
                        inner.reread(&ctx, &mut core);
                    }
                    // No bus: keep the deadlines running and wait to be cancelled.
                    Err(broadcast::error::RecvError::Closed) => bus_open = false,
                },
            }
        }
    }

    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<Value, PluginError> {
        let inner = self.inner()?;
        let cfg = &inner.cfg;
        match (call.domain.as_str(), call.name.as_str()) {
            ("switch", name @ ("turn_on" | "turn_off")) => {
                check_target(&call, &cfg.switch_id())?;
                let on = name == "turn_on";
                let mut core = inner.lock();
                if core.auto_arm != on {
                    core.auto_arm = on;
                    ctx.kv_put_json(KV_AUTO_ARM, &on);
                }
                inner.publish_all(ctx, &mut core);
                Ok(json!({"state": if on { "on" } else { "off" }}))
            }
            ("alarm_control_panel", name)
                if ENTITY_ACTIONS.contains(&("alarm_control_panel", name)) =>
            {
                check_target(&call, &cfg.entity_id())?;
                let (force, by) = parse_data(&call.data)?;
                let input = match name {
                    "alarm_arm_home" => Input::Arm {
                        mode: Mode::Home,
                        force,
                        by: &by,
                    },
                    "alarm_arm_away" => Input::Arm {
                        mode: Mode::Away,
                        force,
                        by: &by,
                    },
                    "alarm_arm_night" => Input::Arm {
                        mode: Mode::Night,
                        force,
                        by: &by,
                    },
                    "alarm_disarm" => Input::Disarm { by: &by },
                    _ => Input::Panic { by: &by },
                };
                let mut core = inner.lock();
                match inner.step(ctx, &mut core, input) {
                    Outcome::Refused(reason) => Err(PluginError::BadData(reason)),
                    Outcome::Changed | Outcome::Unchanged => {
                        let attrs = core.machine.attributes(cfg, &CtxView(ctx));
                        Ok(json!({
                            "state": core.machine.state(),
                            "until": attrs.get("until").cloned().unwrap_or(Value::Null),
                            "bypassed": attrs.get("bypassed").cloned().unwrap_or(json!([])),
                        }))
                    }
                }
            }
            (domain, name) => Err(PluginError::UnknownAction(format!("{domain}.{name}"))),
        }
    }
}
