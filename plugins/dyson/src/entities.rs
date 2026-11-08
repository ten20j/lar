//! A Dyson's entities and the commands that control them (card DM fills in the bodies). No I/O.

use lar_plugin_api::{Attributes, EntityDesc, EntityId, InvalidEntityId};

use crate::config::TemperatureUnit;
use crate::protocol::DeviceState;

/// Which of a device's nine entities an id is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// `fan.<p>`.
    Fan,
    /// `climate.<p>`.
    Climate,
    /// `switch.<p>_night_mode`.
    NightMode,
    /// `sensor.<p>_temperature`.
    Temperature,
    /// `sensor.<p>_humidity`.
    Humidity,
    /// `sensor.<p>_air_quality_index`.
    AirQuality,
    /// `sensor.<p>_volatile_organic_compounds_index`.
    Voc,
    /// `binary_sensor.<p>_tilt`.
    Tilt,
    /// `binary_sensor.<p>_connected`.
    Connected,
}

/// The nine entity ids of one Dyson.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ids {
    /// The fan.
    pub fan: EntityId,
    /// The climate (heater).
    pub climate: EntityId,
    /// The night-mode switch.
    pub night_mode: EntityId,
    /// The room temperature sensor.
    pub temperature: EntityId,
    /// The humidity sensor.
    pub humidity: EntityId,
    /// The air quality index sensor.
    pub air_quality: EntityId,
    /// The VOC index sensor.
    pub voc: EntityId,
    /// The tilt sensor.
    pub tilt: EntityId,
    /// The connectivity sensor.
    pub connected: EntityId,
}

impl Ids {
    /// The ids for the entity prefix `prefix` (the slug of the device's name).
    pub fn new(prefix: &str) -> Result<Self, InvalidEntityId> {
        let _ = prefix;
        todo!("card DM")
    }

    /// The entities to declare, with friendly names: "Office", "Office Night Mode", "Office Temperature", …
    pub fn descs(&self, name: &str) -> Vec<EntityDesc> {
        let _ = name;
        todo!("card DM")
    }

    /// Which entity `id` is, if it is one of these.
    pub fn role(&self, id: &EntityId) -> Option<Role> {
        let _ = id;
        todo!("card DM")
    }
}

/// Every entity's state and attributes for one device.
pub fn render(
    ids: &Ids,
    name: &str,
    state: &DeviceState,
    connected: bool,
    last_error: Option<&str>,
    unit: TemperatureUnit,
) -> Vec<(EntityId, String, Attributes)> {
    let _ = (ids, name, state, connected, last_error, unit);
    todo!("card DM")
}

/// The STATE-SET fields for `action` ("climate.set_hvac_mode") on an entity with `role`. Err is the message for BadData.
pub fn command(
    role: Role,
    action: &str,
    data: &serde_json::Value,
    state: &DeviceState,
    unit: TemperatureUnit,
) -> Result<Vec<(&'static str, String)>, String> {
    let _ = (role, action, data, state, unit);
    todo!("card DM")
}
