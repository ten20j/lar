//! The alarm's state machine (Phase 7 plan section 5.4, D105). No clock, no I/O, no tokio.
//!
//! Card F0 wrote the signatures; card MA writes the bodies.

use std::collections::BTreeSet;

use jiff::Timestamp;
use lar_plugin_api::{Attributes, EntityId};
use serde::{Deserialize, Serialize};

use crate::config::{AlarmConfig, Mode};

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
    /// The sensor or tamper entity that triggered; None for a panic.
    pub triggered_by: Option<EntityId>,
    /// Who last armed, disarmed or triggered.
    pub changed_by: Option<String>,
    /// Why the last arming was refused, and when.
    pub last_arm_failure: Option<(String, Timestamp)>,
    /// A notable event such as `missed_entry`, and when.
    pub last_event: Option<(String, Timestamp)>,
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

impl Machine {
    /// A disarmed machine whose phase began at `now`.
    pub fn new(_now: Timestamp) -> Machine {
        todo!("card MA")
    }

    /// Applies one input at `now`.
    pub fn step(
        &mut self,
        _cfg: &AlarmConfig,
        _view: &dyn View,
        _input: Input<'_>,
        _now: Timestamp,
    ) -> Outcome {
        todo!("card MA")
    }

    /// The Home Assistant state string (D98).
    pub fn state(&self) -> &'static str {
        todo!("card MA")
    }

    /// The panel's attributes (section 5.5).
    pub fn attributes(&self, _cfg: &AlarmConfig, _view: &dyn View) -> Attributes {
        todo!("card MA")
    }
}
