//! The alarm's state machine (Phase 7 plan section 5.4, D105). No clock, no I/O, no tokio.
//!
//! Card F0 wrote the signatures; card MA wrote the bodies.
//!
//! While `Pending`, `triggered_by` holds the door that started the entry delay, so that a
//! deadline can trigger with it.

use std::collections::BTreeSet;

use jiff::{SignedDuration, Timestamp};
use lar_plugin_api::{Attributes, EntityId};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::{AlarmConfig, Mode, OpenPolicy};

#[cfg(test)]
#[path = "machine_props.rs"]
mod machine_props;
#[cfg(test)]
#[path = "machine_tests.rs"]
mod machine_tests;

/// What a door sensor says right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reading {
    /// The state is `on`.
    Open,
    /// The state is `off`.
    Closed,
    /// Anything else, or no such entity.
    Missing,
}

/// What the machine may ask about the house; the plugin reads the hub, tests use a map.
pub trait View {
    /// The sensor's current reading.
    fn reading(&self, sensor: &EntityId) -> Reading;
    /// True when the tamper entity's state is `on`.
    fn tampered(&self, tamper: &EntityId) -> bool;
    /// The entity's `friendly_name`, else its entity id.
    fn name(&self, entity: &EntityId) -> String;
}

/// The coarse state of the panel; [`Machine::state`] adds the mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// Nothing is watched.
    Disarmed,
    /// The exit delay is running.
    Arming,
    /// Armed in `mode`.
    Armed,
    /// The entry delay is running.
    Pending,
    /// The siren should sound.
    Triggered,
}

/// Everything the panel remembers; saved whole in `kv` on every change (D104).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    /// The coarse state.
    pub phase: Phase,
    /// Some in Arming/Armed/Pending; in Triggered, the mode to go back to.
    pub mode: Option<Mode>,
    /// When the phase began.
    pub since: Timestamp,
    /// Some exactly in Arming, Pending and Triggered.
    pub until: Option<Timestamp>,
    /// Doors that were open when the alarm armed; watched again once they close.
    pub bypassed: BTreeSet<EntityId>,
    /// The sensor or tamper entity that triggered; None for a panic. In Pending it is the door
    /// that started the entry delay.
    pub triggered_by: Option<EntityId>,
    /// Who last armed, disarmed or triggered.
    pub changed_by: Option<String>,
    /// Why the last arming was refused, and when.
    pub last_arm_failure: Option<(String, Timestamp)>,
    /// A notable event such as `missed_entry`, and when.
    pub last_event: Option<(String, Timestamp)>,
    /// True when the arm that began the exit delay used `force`; the end of the delay needs it.
    #[serde(default)]
    force_arm: bool,
}

/// One thing that happened to the machine.
#[derive(Clone, Debug, PartialEq)]
pub enum Input<'a> {
    /// Someone asked to arm.
    Arm {
        /// The mode to arm.
        mode: Mode,
        /// True to arm even though doors are open (with `open_sensors: refuse`).
        force: bool,
        /// Who asked.
        by: &'a str,
    },
    /// Someone asked to disarm.
    Disarm {
        /// Who asked.
        by: &'a str,
    },
    /// Someone pressed the panic button (`alarm_trigger`).
    Panic {
        /// Who asked.
        by: &'a str,
    },
    /// A watched door changed.
    Sensor {
        /// The door.
        entity: &'a EntityId,
        /// Its reading before.
        from: Reading,
        /// Its reading now.
        to: Reading,
    },
    /// A tamper entity changed.
    Tamper {
        /// The tamper entity.
        entity: &'a EntityId,
        /// True when it is now `on`.
        on: bool,
    },
    /// The clock reached `until`; ignored before it.
    Deadline,
    /// Once, after loading from `kv` (D104).
    Restored,
}

/// What a step did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The machine changed; publish and save it.
    Changed,
    /// Nothing changed.
    Unchanged,
    /// The input was refused, for this reason; the caller shows it to the user.
    Refused(String),
}

/// `ts` plus `secs`. Out of range keeps the old time: the machine must never panic.
fn add_secs(ts: Timestamp, secs: i64) -> Timestamp {
    ts.checked_add(SignedDuration::from_secs(secs))
        .unwrap_or(ts)
}

/// "A", "A and B", "A, B and C".
fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

impl Machine {
    /// A disarmed machine whose phase began at `now`.
    pub fn new(now: Timestamp) -> Machine {
        Machine {
            phase: Phase::Disarmed,
            mode: None,
            since: now,
            until: None,
            bypassed: BTreeSet::new(),
            triggered_by: None,
            changed_by: None,
            last_arm_failure: None,
            last_event: None,
            force_arm: false,
        }
    }

    /// Applies one input at `now`. A `Refused` arm may still have set `last_arm_failure`.
    pub fn step(
        &mut self,
        cfg: &AlarmConfig,
        view: &dyn View,
        input: Input<'_>,
        now: Timestamp,
    ) -> Outcome {
        match input {
            Input::Arm { mode, force, by } => self.arm(cfg, view, mode, force, by, now),
            Input::Disarm { by } => {
                if self.phase == Phase::Disarmed {
                    return Outcome::Unchanged;
                }
                self.reset_to_disarmed(now);
                self.changed_by = Some(by.to_string());
                Outcome::Changed
            }
            Input::Panic { by } => {
                // A second panic must not stretch the siren time.
                if self.phase == Phase::Triggered {
                    return Outcome::Unchanged;
                }
                self.trigger(cfg, None, now);
                self.changed_by = Some(by.to_string());
                Outcome::Changed
            }
            Input::Sensor { entity, from, to } => self.sensor(cfg, entity, from, to, now),
            Input::Tamper { entity, on } => {
                let known = cfg
                    .sensors
                    .iter()
                    .any(|s| s.tamper.as_ref() == Some(entity));
                let live = matches!(self.phase, Phase::Arming | Phase::Armed | Phase::Pending);
                if on && known && live {
                    self.trigger(cfg, Some(entity.clone()), now);
                    Outcome::Changed
                } else {
                    Outcome::Unchanged
                }
            }
            Input::Deadline => match self.until {
                Some(until) if now >= until => self.deadline(cfg, view, now),
                _ => Outcome::Unchanged,
            },
            Input::Restored => self.restored(cfg, view, now),
        }
    }

    fn arm(
        &mut self,
        cfg: &AlarmConfig,
        view: &dyn View,
        mode: Mode,
        force: bool,
        by: &str,
        now: Timestamp,
    ) -> Outcome {
        let Some(mode_cfg) = cfg.modes.get(&mode) else {
            return Outcome::Refused(format!("{} mode is not configured", mode.as_str()));
        };
        match self.phase {
            Phase::Pending | Phase::Triggered => {
                return Outcome::Refused("disarm first".to_string());
            }
            Phase::Armed | Phase::Arming if self.mode == Some(mode) => return Outcome::Unchanged,
            _ => {}
        }
        if mode_cfg.exit_delay_secs > 0 {
            self.phase = Phase::Arming;
            self.mode = Some(mode);
            self.since = now;
            self.until = Some(add_secs(now, i64::from(mode_cfg.exit_delay_secs)));
            self.bypassed.clear();
            self.triggered_by = None;
            self.changed_by = Some(by.to_string());
            self.force_arm = force;
            return Outcome::Changed;
        }
        match self.finish_arming(cfg, view, mode, force, false, now) {
            Outcome::Changed => {
                self.triggered_by = None;
                self.changed_by = Some(by.to_string());
                Outcome::Changed
            }
            other => other,
        }
    }

    /// Becomes armed in `mode`, or fails by the open-door policy (D100). At the end of an exit
    /// delay a failure disarms; at arm time it is a refusal.
    fn finish_arming(
        &mut self,
        cfg: &AlarmConfig,
        view: &dyn View,
        mode: Mode,
        force: bool,
        at_deadline: bool,
        now: Timestamp,
    ) -> Outcome {
        let open = Self::open_set(cfg, view, mode);
        if cfg.open_sensors == OpenPolicy::Refuse && !force && !open.is_empty() {
            let names: Vec<String> = open.iter().map(|e| view.name(e)).collect();
            let verb = if names.len() == 1 { "is" } else { "are" };
            let reason = format!("{} {verb} open", join_names(&names));
            self.last_arm_failure =
                Some((format!("Couldn't arm {}: {reason}", mode.as_str()), now));
            if at_deadline {
                self.reset_to_disarmed(now);
                return Outcome::Changed;
            }
            return Outcome::Refused(reason);
        }
        self.phase = Phase::Armed;
        self.mode = Some(mode);
        self.since = now;
        self.until = None;
        self.bypassed = open;
        self.force_arm = false;
        Outcome::Changed
    }

    /// The doors that `mode` watches and that read `Open`.
    fn open_set(cfg: &AlarmConfig, view: &dyn View, mode: Mode) -> BTreeSet<EntityId> {
        cfg.sensors
            .iter()
            .filter(|s| cfg.watches(&s.entity, mode) && view.reading(&s.entity) == Reading::Open)
            .map(|s| s.entity.clone())
            .collect()
    }

    fn reset_to_disarmed(&mut self, now: Timestamp) {
        self.phase = Phase::Disarmed;
        self.mode = None;
        self.since = now;
        self.until = None;
        self.bypassed.clear();
        self.triggered_by = None;
        self.force_arm = false;
    }

    /// Enters `Triggered`. The mode is kept; a panic from `Disarmed` has none.
    fn trigger(&mut self, cfg: &AlarmConfig, by: Option<EntityId>, now: Timestamp) {
        if self.phase == Phase::Disarmed {
            self.mode = None;
        }
        self.phase = Phase::Triggered;
        self.since = now;
        self.until = Some(add_secs(now, i64::from(cfg.trigger_mins) * 60));
        self.triggered_by = by;
        self.force_arm = false;
        if self.mode.is_none() {
            self.bypassed.clear();
        }
    }

    fn sensor(
        &mut self,
        cfg: &AlarmConfig,
        entity: &EntityId,
        from: Reading,
        to: Reading,
        now: Timestamp,
    ) -> Outcome {
        let Some(mode) = self.mode else {
            return Outcome::Unchanged;
        };
        if self.phase == Phase::Arming
            || self.phase == Phase::Disarmed
            || !cfg.watches(entity, mode)
        {
            return Outcome::Unchanged;
        }
        if self.bypassed.contains(entity) {
            // A bypassed door is watched again once it reads closed; until then it is ignored.
            if to == Reading::Closed {
                self.bypassed.remove(entity);
                return Outcome::Changed;
            }
            return Outcome::Unchanged;
        }
        if to != Reading::Open || from == Reading::Open {
            return Outcome::Unchanged;
        }
        let instant = cfg.sensors.iter().any(|s| &s.entity == entity && s.instant);
        match self.phase {
            Phase::Armed => {
                let entry = cfg.modes.get(&mode).map_or(0, |m| m.entry_delay_secs);
                if entry > 0 && !instant {
                    self.phase = Phase::Pending;
                    self.since = now;
                    self.until = Some(add_secs(now, i64::from(entry)));
                    self.triggered_by = Some(entity.clone());
                } else {
                    self.trigger(cfg, Some(entity.clone()), now);
                }
                Outcome::Changed
            }
            Phase::Pending if instant => {
                self.trigger(cfg, Some(entity.clone()), now);
                Outcome::Changed
            }
            _ => Outcome::Unchanged,
        }
    }

    /// `until` has been reached.
    fn deadline(&mut self, cfg: &AlarmConfig, view: &dyn View, now: Timestamp) -> Outcome {
        match self.phase {
            Phase::Arming => match self.mode {
                Some(mode) => self.finish_arming(cfg, view, mode, self.force_arm, true, now),
                None => {
                    self.reset_to_disarmed(now);
                    Outcome::Changed
                }
            },
            Phase::Pending => {
                let by = self.triggered_by.clone();
                self.trigger(cfg, by, now);
                Outcome::Changed
            }
            Phase::Triggered => {
                self.leave_triggered(cfg, view, now);
                Outcome::Changed
            }
            Phase::Disarmed | Phase::Armed => Outcome::Unchanged,
        }
    }

    /// The trigger time ended: back to the armed mode (open doors bypassed), or to disarmed.
    fn leave_triggered(&mut self, cfg: &AlarmConfig, view: &dyn View, now: Timestamp) {
        match self.mode {
            Some(mode) => {
                self.phase = Phase::Armed;
                self.since = now;
                self.until = None;
                self.bypassed = Self::open_set(cfg, view, mode);
            }
            None => self.reset_to_disarmed(now),
        }
    }

    fn restored(&mut self, cfg: &AlarmConfig, view: &dyn View, now: Timestamp) -> Outcome {
        let Some(until) = self.until else {
            return Outcome::Unchanged;
        };
        if now < until {
            return Outcome::Unchanged;
        }
        if self.phase != Phase::Pending {
            return self.deadline(cfg, view, now);
        }
        let trigger_secs = i64::from(cfg.trigger_mins) * 60;
        let overdue = now.as_second() - until.as_second();
        self.since = now;
        if overdue < trigger_secs {
            self.phase = Phase::Triggered;
            self.until = Some(add_secs(until, trigger_secs));
        } else {
            self.phase = Phase::Armed;
            self.until = None;
            self.bypassed = self
                .mode
                .map(|m| Self::open_set(cfg, view, m))
                .unwrap_or_default();
            self.last_event = Some(("missed_entry".to_string(), now));
        }
        Outcome::Changed
    }

    /// The Home Assistant state string (D98).
    pub fn state(&self) -> &'static str {
        match (self.phase, self.mode) {
            (Phase::Disarmed, _) => "disarmed",
            (Phase::Arming, _) => "arming",
            (Phase::Pending, _) => "pending",
            (Phase::Triggered, _) => "triggered",
            (Phase::Armed, Some(Mode::Home)) => "armed_home",
            (Phase::Armed, Some(Mode::Night)) => "armed_night",
            (Phase::Armed, _) => "armed_away",
        }
    }

    /// The panel's attributes (section 5.5).
    pub fn attributes(&self, cfg: &AlarmConfig, view: &dyn View) -> Attributes {
        let ts = |t: Timestamp| t.to_string();
        let names = |keep: &dyn Fn(&EntityId) -> bool| -> Vec<String> {
            cfg.sensors
                .iter()
                .filter(|s| keep(&s.entity))
                .map(|s| view.name(&s.entity))
                .collect()
        };
        // All doors while disarmed (or with no mode); otherwise the doors this mode watches.
        let watched_mode = match self.phase {
            Phase::Disarmed => None,
            _ => self.mode,
        };
        let open = names(&|e| {
            view.reading(e) == Reading::Open && watched_mode.is_none_or(|m| cfg.watches(e, m))
        });
        let unavailable = names(&|e| view.reading(e) == Reading::Missing);
        let bypassed: Vec<String> = self.bypassed.iter().map(|e| view.name(e)).collect();
        let (by_id, by_name) = match (&self.triggered_by, self.phase) {
            (Some(e), _) => (json!(e.as_str()), json!(view.name(e))),
            (None, Phase::Triggered) => (json!("panic"), json!("Panic button")),
            (None, _) => (json!(null), json!(null)),
        };
        let modes: Vec<&str> = cfg.modes.keys().map(|m| m.as_str()).collect();
        let mut features = 8;
        for m in cfg.modes.keys() {
            features |= match m {
                Mode::Home => 1,
                Mode::Away => 2,
                Mode::Night => 4,
            };
        }
        let policy = match cfg.open_sensors {
            OpenPolicy::Bypass => "bypass",
            OpenPolicy::Refuse => "refuse",
        };
        let failure = self.last_arm_failure.as_ref();
        let event = self.last_event.as_ref();
        let value = json!({
            "mode": self.mode.map(Mode::as_str),
            "modes": modes,
            "until": self.until.map(ts),
            "changed_by": self.changed_by,
            "triggered_by": by_id,
            "triggered_by_name": by_name,
            "open_sensors": open,
            "bypassed": bypassed,
            "unavailable_sensors": unavailable,
            "last_arm_failure": failure.map(|f| f.0.clone()),
            "last_arm_failure_at": failure.map(|f| ts(f.1)),
            "last_event": event.map(|f| f.0.clone()),
            "last_event_at": event.map(|f| ts(f.1)),
            "open_sensor_policy": policy,
            "auto_arm_switch": cfg.switch_id().as_str(),
            "code_arm_required": false,
            "code_format": null,
            "supported_features": features,
        });
        match value {
            serde_json::Value::Object(map) => map,
            _ => Attributes::new(),
        }
    }
}
