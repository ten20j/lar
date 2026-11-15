//! The alarm's config file (`plugins/alarm.yaml`), Phase 7 plan section 5.4.

use std::collections::{BTreeMap, BTreeSet};

use lar_plugin_api::{EntityId, slugify};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The most characters a panel name may have.
const MAX_NAME_CHARS: usize = 64;
/// The most sensors one alarm may watch.
const MAX_SENSORS: usize = 64;
/// The longest exit or entry delay, in seconds.
const MAX_DELAY_SECS: u32 = 600;
/// The longest time `triggered` may last, in minutes.
const MAX_TRIGGER_MINS: u32 = 120;

fn default_name() -> String {
    "Security".to_string()
}

fn default_trigger_mins() -> u32 {
    30
}

/// The whole alarm config.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlarmConfig {
    /// The panel's friendly name; its entity id is the slug of this name.
    #[serde(default = "default_name")]
    pub name: String,
    /// The modes this alarm offers; at least one.
    pub modes: BTreeMap<Mode, ModeConfig>,
    /// The doors to watch, 1 to 64, each at most once.
    pub sensors: Vec<SensorConfig>,
    /// How long `triggered` lasts before the panel goes back to armed, 1 to 120.
    #[serde(default = "default_trigger_mins")]
    pub trigger_mins: u32,
    /// What to do about a door that is open when the alarm arms.
    #[serde(default)]
    pub open_sensors: OpenPolicy,
}

/// An arming mode. The order is the order used everywhere: home, away, night.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Someone is home; usually no delays.
    Home,
    /// Nobody is home; usually with exit and entry delays.
    Away,
    /// Sleeping at home.
    Night,
}

impl Mode {
    /// The lowercase name used in config, attributes and action names.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Home => "home",
            Mode::Away => "away",
            Mode::Night => "night",
        }
    }
}

/// The delays of one mode, both 0 to 600 seconds.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModeConfig {
    /// Time to leave after arming; the state is `arming` meanwhile. 0 arms at once.
    #[serde(default)]
    pub exit_delay_secs: u32,
    /// Time to disarm after a door opens; the state is `pending` meanwhile. 0 triggers at once.
    #[serde(default)]
    pub entry_delay_secs: u32,
}

/// One door, and the tamper switch of its sensor.
#[derive(Clone, Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SensorConfig {
    /// The door's `binary_sensor.*`; `on` means open.
    #[schemars(with = "String")]
    pub entity: EntityId,
    /// The modes that watch this door; empty means every configured mode.
    #[serde(default)]
    pub modes: Vec<Mode>,
    /// True to trigger at once, even in a mode with an entry delay.
    #[serde(default)]
    pub instant: bool,
    /// The sensor's tamper `binary_sensor.*`; `on` triggers in any armed state.
    #[schemars(with = "Option<String>")]
    pub tamper: Option<EntityId>,
}

/// What happens when a watched door is open as the alarm arms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OpenPolicy {
    /// Skip the open door until it closes (D100).
    #[default]
    Bypass,
    /// Refuse to arm, unless the caller forces it.
    Refuse,
}

impl AlarmConfig {
    /// Checks every limit; each error names the field at fault.
    pub fn validate(&self) -> Result<(), String> {
        let name_chars = self.name.chars().count();
        if self.name.trim().is_empty() || name_chars > MAX_NAME_CHARS {
            return Err(format!(
                "name: must be 1 to {MAX_NAME_CHARS} characters, not {name_chars}"
            ));
        }
        if self.modes.is_empty() {
            return Err("modes: configure at least one mode".to_string());
        }
        for (mode, cfg) in &self.modes {
            let m = mode.as_str();
            if cfg.exit_delay_secs > MAX_DELAY_SECS {
                return Err(format!(
                    "modes.{m}.exit_delay_secs: {} is more than {MAX_DELAY_SECS}",
                    cfg.exit_delay_secs
                ));
            }
            if cfg.entry_delay_secs > MAX_DELAY_SECS {
                return Err(format!(
                    "modes.{m}.entry_delay_secs: {} is more than {MAX_DELAY_SECS}",
                    cfg.entry_delay_secs
                ));
            }
        }
        if !(1..=MAX_TRIGGER_MINS).contains(&self.trigger_mins) {
            return Err(format!(
                "trigger_mins: must be 1 to {MAX_TRIGGER_MINS}, not {}",
                self.trigger_mins
            ));
        }
        if self.sensors.is_empty() || self.sensors.len() > MAX_SENSORS {
            return Err(format!(
                "sensors: must list 1 to {MAX_SENSORS} sensors, not {}",
                self.sensors.len()
            ));
        }
        let mut seen = BTreeSet::new();
        for (i, s) in self.sensors.iter().enumerate() {
            if s.entity.domain() != "binary_sensor" {
                return Err(format!(
                    "sensors[{i}].entity: {} must be a binary_sensor.*",
                    s.entity
                ));
            }
            if !seen.insert(&s.entity) {
                return Err(format!("sensors[{i}].entity: {} is listed twice", s.entity));
            }
            if let Some(t) = &s.tamper
                && t.domain() != "binary_sensor"
            {
                return Err(format!(
                    "sensors[{i}].tamper: {t} must be a binary_sensor.*"
                ));
            }
            for m in &s.modes {
                if !self.modes.contains_key(m) {
                    return Err(format!(
                        "sensors[{i}].modes: {} mode is not configured in `modes`",
                        m.as_str()
                    ));
                }
            }
        }
        Ok(())
    }

    /// `alarm_control_panel.<slug of name>`.
    pub fn entity_id(&self) -> EntityId {
        // Cannot fail: `slugify` yields only lowercase letters, digits and '_', never empty.
        EntityId::new(format!("alarm_control_panel.{}", slugify(&self.name)))
            .expect("a slug is a valid object id")
    }

    /// `switch.<slug of name>_auto_arm`.
    pub fn switch_id(&self) -> EntityId {
        // Cannot fail, for the same reason as `entity_id`.
        EntityId::new(format!("switch.{}_auto_arm", slugify(&self.name)))
            .expect("a slug is a valid object id")
    }

    /// True if `mode` is configured and watches `sensor`.
    pub fn watches(&self, sensor: &EntityId, mode: Mode) -> bool {
        if !self.modes.contains_key(&mode) {
            return false;
        }
        self.sensors
            .iter()
            .find(|s| &s.entity == sensor)
            .is_some_and(|s| s.modes.is_empty() || s.modes.contains(&mode))
    }
}
