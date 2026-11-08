//! A Dyson's entities and the commands that control them. No I/O.

use lar_plugin_api::{Attributes, EntityDesc, EntityId, InvalidEntityId, UNAVAILABLE, UNKNOWN};
use serde_json::{Value, json};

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

impl Role {
    /// A short name for error messages.
    fn label(self) -> &'static str {
        match self {
            Role::Fan => "fan",
            Role::Climate => "climate",
            Role::NightMode => "night mode switch",
            Role::Temperature => "temperature sensor",
            Role::Humidity => "humidity sensor",
            Role::AirQuality => "air quality sensor",
            Role::Voc => "VOC sensor",
            Role::Tilt => "tilt sensor",
            Role::Connected => "connectivity sensor",
        }
    }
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
        Ok(Self {
            fan: EntityId::new(format!("fan.{prefix}"))?,
            climate: EntityId::new(format!("climate.{prefix}"))?,
            night_mode: EntityId::new(format!("switch.{prefix}_night_mode"))?,
            temperature: EntityId::new(format!("sensor.{prefix}_temperature"))?,
            humidity: EntityId::new(format!("sensor.{prefix}_humidity"))?,
            air_quality: EntityId::new(format!("sensor.{prefix}_air_quality_index"))?,
            voc: EntityId::new(format!("sensor.{prefix}_volatile_organic_compounds_index"))?,
            tilt: EntityId::new(format!("binary_sensor.{prefix}_tilt"))?,
            connected: EntityId::new(format!("binary_sensor.{prefix}_connected"))?,
        })
    }

    /// Every entity with its role and the friendly name's suffix, in declaration order.
    fn all(&self) -> [(Role, &EntityId, &'static str); 9] {
        [
            (Role::Fan, &self.fan, ""),
            (Role::Climate, &self.climate, ""),
            (Role::NightMode, &self.night_mode, " Night Mode"),
            (Role::Temperature, &self.temperature, " Temperature"),
            (Role::Humidity, &self.humidity, " Humidity"),
            (Role::AirQuality, &self.air_quality, " Air Quality Index"),
            (Role::Voc, &self.voc, " Volatile Organic Compounds Index"),
            (Role::Tilt, &self.tilt, " Tilt"),
            (Role::Connected, &self.connected, " Connected"),
        ]
    }

    /// The entities to declare, with friendly names: "Office", "Office Night Mode", "Office Temperature", …
    pub fn descs(&self, name: &str) -> Vec<EntityDesc> {
        self.all()
            .into_iter()
            .map(|(_, id, suffix)| EntityDesc {
                id: id.clone(),
                name: Some(format!("{name}{suffix}")),
            })
            .collect()
    }

    /// Which entity `id` is, if it is one of these.
    pub fn role(&self, id: &EntityId) -> Option<Role> {
        self.all()
            .into_iter()
            .find(|(_, mine, _)| *mine == id)
            .map(|(role, _, _)| role)
    }
}

fn attrs(name: &str) -> Attributes {
    let mut a = Attributes::new();
    a.insert("friendly_name".into(), json!(name));
    a
}

/// `value` with one decimal place, from tenths.
fn fmt_tenths(tenths: i64) -> String {
    let sign = if tenths < 0 { "-" } else { "" };
    let abs = tenths.unsigned_abs();
    format!("{sign}{}.{}", abs / 10, abs % 10)
}

/// A numeric Dyson code such as `0045` or `2930`.
fn num(raw: &str) -> Option<i64> {
    raw.trim().parse::<i64>().ok()
}

/// The room temperature in tenths of a degree in `unit`, from `tact`'s kelvin x 10.
/// Computed from the raw value and rounded once, so binary floating point can't shift a digit.
fn room_tenths(raw: i64, unit: TemperatureUnit) -> i64 {
    let c_tenths = raw as f64 - 2731.5;
    match unit {
        TemperatureUnit::Celsius => c_tenths.round() as i64,
        TemperatureUnit::Fahrenheit => (c_tenths * 9.0 / 5.0 + 320.0).round() as i64,
    }
}

/// The heating target in whole degrees in `unit`, from `hmax`'s kelvin x 10 (D17: 273, not 273.15).
fn target_degrees(raw: i64, unit: TemperatureUnit) -> i64 {
    let c = (raw as f64 - 2730.0) / 10.0;
    match unit {
        TemperatureUnit::Celsius => c.round() as i64,
        TemperatureUnit::Fahrenheit => (c * 9.0 / 5.0 + 32.0).round() as i64,
    }
}

/// The reading of one environment field.
enum Reading {
    Value(i64),
    /// A code such as OFF, INIT or FAIL (or anything unparsable).
    Raw(String),
    Missing,
}

fn reading(state: &DeviceState, key: &str) -> Reading {
    match state.env(key) {
        None => Reading::Missing,
        Some(raw) => num(raw).map_or_else(|| Reading::Raw(raw.to_string()), Reading::Value),
    }
}

fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.to_string()
}

/// A sensor's state from its reading; non-numeric codes are `unknown` with `dyson_value`.
fn sensor(
    mut a: Attributes,
    r: Reading,
    to_state: impl FnOnce(i64) -> String,
) -> (String, Attributes) {
    let state = match r {
        Reading::Value(v) => to_state(v),
        Reading::Raw(raw) => {
            a.insert("dyson_value".into(), json!(raw));
            UNKNOWN.to_string()
        }
        Reading::Missing => UNKNOWN.to_string(),
    };
    (state, a)
}

fn fan_entity(name: &str, s: &DeviceState) -> (String, Attributes) {
    let mut a = attrs(name);
    let Some(fmod) = s.product("fmod") else {
        return (UNKNOWN.to_string(), a);
    };
    let on = fmod != "OFF";
    let percentage = if !on {
        json!(0)
    } else {
        match s.product("fnsp").and_then(num) {
            Some(n) => json!(n * 10),
            None => Value::Null,
        }
    };
    a.insert("percentage".into(), percentage);
    a.insert("percentage_step".into(), json!(10));
    a.insert("oscillating".into(), json!(s.product("oson") == Some("ON")));
    a.insert(
        "preset_mode".into(),
        if fmod == "AUTO" {
            json!("auto")
        } else {
            Value::Null
        },
    );
    a.insert("preset_modes".into(), json!(["auto"]));
    (on_off(on), a)
}

fn climate_entity(name: &str, s: &DeviceState, unit: TemperatureUnit) -> (String, Attributes) {
    let mut a = attrs(name);
    let (fmod, hmod) = (s.product("fmod"), s.product("hmod"));
    if fmod.is_none() && hmod.is_none() {
        return (UNKNOWN.to_string(), a);
    }
    let off = fmod == Some("OFF");
    let heat = hmod == Some("HEAT");
    let state = if off {
        "off"
    } else if heat {
        "heat"
    } else {
        "cool"
    };
    let action = if off {
        "off"
    } else if s.product("hsta") == Some("HEAT") {
        "heating"
    } else if heat {
        "idle"
    } else {
        "cooling"
    };
    a.insert("hvac_modes".into(), json!(["off", "heat", "cool"]));
    a.insert("hvac_action".into(), json!(action));
    let current = s
        .env("tact")
        .and_then(num)
        .map_or(Value::Null, |t| json!(room_tenths(t, unit) as f64 / 10.0));
    a.insert("current_temperature".into(), current);
    let target = s
        .product("hmax")
        .and_then(num)
        .map_or(Value::Null, |t| json!(target_degrees(t, unit)));
    a.insert("temperature".into(), target);
    let (lo, hi) = temp_range(unit);
    a.insert("min_temp".into(), json!(lo));
    a.insert("max_temp".into(), json!(hi));
    a.insert("target_temp_step".into(), json!(1));
    a.insert("temperature_unit".into(), json!(unit.symbol()));
    (state.to_string(), a)
}

/// The settable range in whole degrees of `unit`.
fn temp_range(unit: TemperatureUnit) -> (i64, i64) {
    match unit {
        TemperatureUnit::Celsius => (1, 37),
        TemperatureUnit::Fahrenheit => (34, 98),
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
    let mut out = Vec::with_capacity(9);
    for (role, id, suffix) in ids.all() {
        let friendly = format!("{name}{suffix}");
        let (s, a) = if role == Role::Connected {
            let mut a = attrs(&friendly);
            a.insert("device_class".into(), json!("connectivity"));
            if !connected && let Some(e) = last_error {
                a.insert("last_error".into(), json!(e));
            }
            (on_off(connected), a)
        } else if !connected {
            (UNAVAILABLE.to_string(), attrs(&friendly))
        } else {
            render_one(role, &friendly, state, unit)
        };
        out.push((id.clone(), s, a));
    }
    out
}

fn render_one(
    role: Role,
    friendly: &str,
    s: &DeviceState,
    unit: TemperatureUnit,
) -> (String, Attributes) {
    let mut a = attrs(friendly);
    match role {
        Role::Fan => fan_entity(friendly, s),
        Role::Climate => climate_entity(friendly, s, unit),
        Role::NightMode => {
            let st = s
                .product("nmod")
                .map_or(UNKNOWN.to_string(), |v| on_off(v == "ON"));
            (st, a)
        }
        Role::Temperature => {
            a.insert("unit_of_measurement".into(), json!(unit.symbol()));
            a.insert("device_class".into(), json!("temperature"));
            a.insert("state_class".into(), json!("measurement"));
            sensor(a, reading(s, "tact"), |t| fmt_tenths(room_tenths(t, unit)))
        }
        Role::Humidity => {
            a.insert("unit_of_measurement".into(), json!("%"));
            a.insert("device_class".into(), json!("humidity"));
            a.insert("state_class".into(), json!("measurement"));
            sensor(a, reading(s, "hact"), |v| v.to_string())
        }
        Role::AirQuality | Role::Voc => {
            a.insert("device_class".into(), json!("aqi"));
            a.insert("state_class".into(), json!("measurement"));
            let key = if role == Role::AirQuality {
                "pact"
            } else {
                "vact"
            };
            sensor(a, reading(s, key), |v| v.to_string())
        }
        Role::Tilt => {
            let st = s
                .product("tilt")
                .map_or(UNKNOWN.to_string(), |v| on_off(v == "TILT"));
            (st, a)
        }
        // Handled by the caller, which knows the connection state.
        Role::Connected => (UNKNOWN.to_string(), a),
    }
}

type Fields = Vec<(&'static str, String)>;

fn pct_fields(data: &Value) -> Result<Fields, String> {
    let p = data
        .get("percentage")
        .and_then(Value::as_f64)
        .filter(|p| (0.0..=100.0).contains(p))
        .ok_or_else(|| "percentage must be a number from 0 to 100".to_string())?;
    if p == 0.0 {
        return Ok(vec![("fmod", "OFF".into())]);
    }
    let speed = (p / 10.0).ceil() as i64;
    Ok(vec![
        ("fmod", "FAN".into()),
        ("fnsp", format!("{speed:04}")),
    ])
}

fn on_fields(state: &DeviceState) -> Fields {
    let mode = if state.product("fmod") == Some("AUTO") {
        "AUTO"
    } else {
        "FAN"
    };
    vec![("fmod", mode.into())]
}

/// The fields for a heater mode: "off", "heat" or "cool".
fn hvac_fields(mode: &str, state: &DeviceState) -> Result<Fields, String> {
    let wake = !matches!(state.product("fmod"), Some(m) if m != "OFF");
    let mut f = Fields::new();
    match mode {
        "off" => f.push(("fmod", "OFF".into())),
        "heat" | "cool" => {
            if wake {
                f.push(("fmod", "FAN".into()));
            }
            f.push(("hmod", if mode == "heat" { "HEAT" } else { "OFF" }.into()));
        }
        _ => return Err("hvac_mode must be one of [\"off\", \"heat\", \"cool\"]".into()),
    }
    Ok(f)
}

fn set_temperature(
    data: &Value,
    state: &DeviceState,
    unit: TemperatureUnit,
) -> Result<Fields, String> {
    let t = data
        .get("temperature")
        .and_then(Value::as_f64)
        .ok_or_else(|| "temperature is required and must be a number".to_string())?;
    let celsius = match unit {
        TemperatureUnit::Celsius => t,
        TemperatureUnit::Fahrenheit => (t - 32.0) * 5.0 / 9.0,
    };
    let k10 = ((celsius + 273.0) * 10.0).round();
    if !(2740.0..=3100.0).contains(&k10) {
        let (lo, hi) = temp_range(unit);
        return Err(format!(
            "temperature must be between {lo} and {hi} {}",
            unit.symbol()
        ));
    }
    let mut f = match data.get("hvac_mode") {
        None | Some(Value::Null) => vec![("hmod", "HEAT".to_string())],
        Some(m) => hvac_fields(m.as_str().unwrap_or(""), state)?,
    };
    f.push(("hmax", format!("{:04}", k10 as i64)));
    Ok(f)
}

/// The STATE-SET fields for `action` ("climate.set_hvac_mode") on an entity with `role`. Err is the message for BadData.
pub fn command(
    role: Role,
    action: &str,
    data: &Value,
    state: &DeviceState,
    unit: TemperatureUnit,
) -> Result<Vec<(&'static str, String)>, String> {
    match (role, action) {
        (Role::Fan, "fan.turn_on") => match data.get("preset_mode") {
            Some(Value::String(m)) if m == "auto" => Ok(vec![("fmod", "AUTO".into())]),
            Some(Value::Null) | None => {
                if data.get("percentage").is_some_and(|p| !p.is_null()) {
                    pct_fields(data)
                } else {
                    Ok(on_fields(state))
                }
            }
            Some(_) => Err("preset_mode must be one of [\"auto\"]".into()),
        },
        (Role::Fan | Role::Climate, "fan.turn_off" | "climate.turn_off") => {
            Ok(vec![("fmod", "OFF".into())])
        }
        (Role::Climate, "climate.turn_on") => Ok(on_fields(state)),
        (Role::Fan, "fan.set_percentage") => pct_fields(data),
        (Role::Fan, "fan.oscillate") => {
            let on = data
                .get("oscillating")
                .and_then(Value::as_bool)
                .ok_or_else(|| "oscillating must be true or false".to_string())?;
            Ok(vec![("oson", if on { "ON" } else { "OFF" }.into())])
        }
        (Role::Fan, "fan.set_preset_mode") => match data.get("preset_mode").and_then(Value::as_str)
        {
            Some("auto") => Ok(vec![("fmod", "AUTO".into())]),
            _ => Err("preset_mode must be one of [\"auto\"]".into()),
        },
        (Role::Climate, "climate.set_hvac_mode") => {
            let mode = data.get("hvac_mode").and_then(Value::as_str).unwrap_or("");
            hvac_fields(mode, state)
        }
        (Role::Climate, "climate.set_temperature") => set_temperature(data, state, unit),
        (Role::NightMode, "switch.turn_on") => Ok(vec![("nmod", "ON".into())]),
        (Role::NightMode, "switch.turn_off") => Ok(vec![("nmod", "OFF".into())]),
        _ => Err(format!("{} does not support {action}", role.label())),
    }
}
