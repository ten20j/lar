//! Maps a Home Connect dishwasher to Lar entities (Phase 1 plan, card HB's entity table).
//!
//! The model keeps the last known value of each source key and renders all eight entities from
//! them, so an event, a refresh and a disconnect all go through the same code. Only entities whose
//! state or attributes changed are published.

use std::collections::BTreeMap;

use lar_plugin_api::{
    Attributes, Ctx, EntityDesc, EntityId, InvalidEntityId, UNAVAILABLE, UNKNOWN,
};
use serde_json::{Value, json};
use tracing::warn;

use crate::api::{AvailableProgram, KeyValue};
use crate::keys;

/// Option key for how far along the program is, in percent.
const PROGRESS: &str = "BSH.Common.Option.ProgramProgress";

/// Which entity an entity action is aimed at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// `switch.<p>_power`.
    Power,
    /// `select.<p>_active_program`.
    ActiveProgram,
    /// `button.<p>_resume_program`.
    Resume,
}

/// The eight entity ids of one dishwasher.
#[derive(Clone, Debug)]
pub(crate) struct Ids {
    pub operation_state: EntityId,
    pub power: EntityId,
    pub door: EntityId,
    pub remote_start: EntityId,
    pub active_program: EntityId,
    pub progress: EntityId,
    pub connected: EntityId,
    pub resume: EntityId,
}

impl Ids {
    fn new(prefix: &str) -> Result<Self, InvalidEntityId> {
        Ok(Self {
            operation_state: EntityId::new(format!("sensor.{prefix}_operation_state"))?,
            power: EntityId::new(format!("switch.{prefix}_power"))?,
            door: EntityId::new(format!("binary_sensor.{prefix}_door"))?,
            remote_start: EntityId::new(format!("binary_sensor.{prefix}_remote_start"))?,
            active_program: EntityId::new(format!("select.{prefix}_active_program"))?,
            progress: EntityId::new(format!("sensor.{prefix}_program_progress"))?,
            connected: EntityId::new(format!("binary_sensor.{prefix}_connected"))?,
            resume: EntityId::new(format!("button.{prefix}_resume_program"))?,
        })
    }

    fn get(&self, role: Role) -> &EntityId {
        match role {
            Role::Power => &self.power,
            Role::ActiveProgram => &self.active_program,
            Role::Resume => &self.resume,
        }
    }
}

/// A dishwasher and everything last heard about it.
pub(crate) struct Dishwasher {
    /// The appliance id used in API paths.
    pub ha_id: String,
    /// The name the user gave it in the Home Connect app.
    pub name: String,
    /// Its entity ids.
    pub ids: Ids,
    /// `(option name, program key)` for each available program.
    pub programs: Vec<(String, String)>,
    /// The cloud's `connected` flag: whether the appliance can be reached.
    pub connected: bool,
    /// False after a failed refresh or when the appliance left the account: nothing is known.
    pub reachable: bool,
    operation: Option<String>,
    power: Option<String>,
    door: Option<String>,
    remote_start: Option<bool>,
    active: Option<String>,
    progress: Option<i64>,
    last_press: Option<String>,
    published: BTreeMap<String, (String, Attributes)>,
}

impl Dishwasher {
    /// A dishwasher whose entities are named `<kind>.<prefix>_<what>`.
    pub fn new(
        ha_id: &str,
        name: &str,
        prefix: &str,
        connected: bool,
    ) -> Result<Self, InvalidEntityId> {
        Ok(Self {
            ha_id: ha_id.to_string(),
            name: name.to_string(),
            ids: Ids::new(prefix)?,
            programs: Vec::new(),
            connected,
            reachable: true,
            operation: None,
            power: None,
            door: None,
            remote_start: None,
            active: None,
            progress: None,
            last_press: None,
            published: BTreeMap::new(),
        })
    }

    /// The entities to declare with `Ctx::add_entities`.
    pub fn descs(&self) -> Vec<EntityDesc> {
        let name = &self.name;
        let one = |id: &EntityId, what: &str| EntityDesc {
            id: id.clone(),
            name: Some(format!("{name} {what}")),
        };
        let i = &self.ids;
        vec![
            one(&i.operation_state, "operation state"),
            one(&i.power, "power"),
            one(&i.door, "door"),
            one(&i.remote_start, "remote start"),
            one(&i.active_program, "active program"),
            one(&i.progress, "program progress"),
            one(&i.connected, "connected"),
            one(&i.resume, "resume program"),
        ]
    }

    /// True when `target` is this dishwasher's entity for `role`.
    pub fn is(&self, role: Role, target: &EntityId) -> bool {
        self.ids.get(role) == target
    }

    /// Replaces the program list.
    pub fn set_programs(&mut self, programs: &[AvailableProgram]) {
        self.programs = programs
            .iter()
            .map(|p| (keys::program_option(&p.key), p.key.clone()))
            .collect();
    }

    /// Turns a `select_option` value into a program key. A raw key (it contains `.`) passes through.
    pub fn resolve_option(&self, option: &str) -> Result<String, String> {
        if let Some((_, key)) = self.programs.iter().find(|(o, _)| o == option) {
            return Ok(key.clone());
        }
        if option.contains('.') {
            return Ok(option.to_string());
        }
        let known: Vec<&str> = self.programs.iter().map(|(o, _)| o.as_str()).collect();
        Err(format!(
            "unknown program {option:?}; options are: {}",
            known.join(", ")
        ))
    }

    /// Records that the resume button was just pressed.
    pub fn pressed(&mut self, now: &str) {
        self.last_press = Some(now.to_string());
    }

    /// Records the active program (`None` when nothing is active).
    pub fn set_active(&mut self, key: Option<&str>) {
        self.active = key.map(str::to_string);
    }

    /// Takes in one status, setting, option or event item; keys Lar doesn't use are ignored.
    pub fn apply(&mut self, item: &KeyValue) {
        let text = item.value.as_str();
        match item.key.as_str() {
            keys::OPERATION_STATE => {
                self.operation = text.map(str::to_string);
                // A finished or idle appliance has no program running any more.
                if matches!(
                    text.map(keys::enum_value).as_deref(),
                    Some("ready" | "inactive" | "finished")
                ) {
                    self.active = None;
                }
                if matches!(
                    text.map(keys::enum_value).as_deref(),
                    Some("ready" | "inactive")
                ) {
                    self.progress = None;
                }
            }
            keys::POWER_STATE => self.power = text.map(str::to_string),
            keys::DOOR_STATE => self.door = text.map(str::to_string),
            keys::REMOTE_START_ALLOWED => self.remote_start = item.value.as_bool(),
            keys::ACTIVE_PROGRAM => self.active = text.map(str::to_string),
            PROGRESS => {
                self.progress = item
                    .value
                    .as_i64()
                    .or_else(|| item.value.as_f64().map(|f| f.round() as i64));
            }
            _ => {}
        }
    }

    fn rendered(&self) -> Vec<(&EntityId, String, Attributes)> {
        let gone = !self.reachable;
        let down = gone || !self.connected;
        let unknown = || UNKNOWN.to_string();
        let on_off = |b: bool| if b { "on" } else { "off" }.to_string();
        let i = &self.ids;
        let mut out = Vec::with_capacity(8);

        out.push((
            &i.connected,
            if gone {
                UNAVAILABLE.to_string()
            } else {
                on_off(self.connected)
            },
            Attributes::new(),
        ));

        // Everything else is meaningless while the appliance can't be reached.
        let state = |s: Option<String>| {
            if down {
                UNAVAILABLE.to_string()
            } else {
                s.unwrap_or_else(unknown)
            }
        };
        out.push((
            &i.operation_state,
            state(self.operation.as_deref().map(keys::enum_value)),
            Attributes::new(),
        ));

        let mut power_attrs = Attributes::new();
        let power_state = self.power.as_deref().map(keys::enum_value);
        if let Some(p) = &power_state {
            power_attrs.insert("power_state".into(), json!(p));
        }
        let power = match self.power.as_deref() {
            Some(keys::POWER_ON) => Some("on".to_string()),
            Some(keys::POWER_OFF | keys::POWER_STANDBY) => Some("off".to_string()),
            _ => None,
        };
        out.push((&i.power, state(power), power_attrs));

        let door = self
            .door
            .as_deref()
            .map(|d| on_off(keys::enum_value(d) == "open"));
        let mut door_attrs = Attributes::new();
        door_attrs.insert("device_class".into(), json!("door"));
        out.push((&i.door, state(door), door_attrs));
        out.push((
            &i.remote_start,
            state(self.remote_start.map(on_off)),
            Attributes::new(),
        ));

        let mut select_attrs = Attributes::new();
        let options: Vec<&str> = self.programs.iter().map(|(o, _)| o.as_str()).collect();
        select_attrs.insert("options".into(), json!(options));
        out.push((
            &i.active_program,
            state(self.active.as_deref().map(keys::program_option)),
            select_attrs,
        ));

        let mut progress_attrs = Attributes::new();
        progress_attrs.insert("unit_of_measurement".into(), json!("%"));
        out.push((
            &i.progress,
            state(self.progress.map(|p| p.to_string())),
            progress_attrs,
        ));

        out.push((&i.resume, state(self.last_press.clone()), Attributes::new()));
        out
    }

    /// Publishes every entity whose state or attributes changed since the last call.
    pub fn publish(&mut self, ctx: &Ctx) {
        let mut changes: Vec<(EntityId, String, Attributes)> = Vec::new();
        for (id, state, attrs) in self.rendered() {
            let same = self
                .published
                .get(id.as_str())
                .is_some_and(|(s, a)| *s == state && *a == attrs);
            if !same {
                changes.push((id.clone(), state, attrs));
            }
        }
        for (id, state, attrs) in changes {
            match ctx.publish(&id, state.clone(), attrs.clone()) {
                Ok(()) => {
                    self.published.insert(id.to_string(), (state, attrs));
                }
                Err(e) => warn!(entity = %id, error = %e, "could not publish Home Connect state"),
            }
        }
    }
}

/// Reads `value` as an event's item list.
pub(crate) fn items_of(value: &Value) -> Vec<KeyValue> {
    value
        .get("items")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|i| serde_json::from_value::<KeyValue>(i.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}
