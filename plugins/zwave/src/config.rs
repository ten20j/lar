//! The contents of `plugins/zwave.yaml` (D67, D70, D71). Doc comments here become the settings
//! form's help text.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::PathBuf;

use lar_plugin_api::slugify;
use lar_zwave::security::{Keys, NetworkKey, SecurityClass};
use lar_zwave::{ControllerConfig, Timings};
use schemars::JsonSchema;
use serde::Deserialize;

fn default_quiet() -> f64 {
    25.0
}

fn default_outage() -> u64 {
    120
}

fn default_radio_silent() -> u64 {
    120
}

/// The contents of `plugins/zwave.yaml`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ZwaveConfig {
    /// The stick's serial port, for example `/dev/cu.usbserial-5A490391011`.
    pub port: String,
    /// The S2 network keys, normally `!secret` references made by `zwave-cli keys`.
    #[serde(default)]
    pub keys: KeysConfig,
    /// Hours of silence before a node's entities become unavailable (default 25).
    #[serde(default = "default_quiet")]
    pub quiet_after_hours: f64,
    /// Seconds without the stick before every entity becomes unavailable (default 120).
    #[serde(default = "default_outage")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub outage_secs: u64,
    /// Minutes in which no sensor at all is heard before Lar restarts the stick's radio with a
    /// soft reset and reports the stick down (default 120, D125). Sensors report about once an
    /// hour, so silence from all of them means the stick stopped hearing.
    #[serde(default = "default_radio_silent")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub radio_silent_after_minutes: u64,
    /// The sensors Lar makes entities for.
    #[serde(default)]
    pub nodes: Vec<NodeConfig>,
}

/// The three S2 keys, each 32 hex digits. `Debug` never shows them.
#[derive(Clone, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeysConfig {
    /// The S2 Access Control key.
    #[schemars(extend("writeOnly" = true))]
    pub s2_access_control: Option<String>,
    /// The S2 Authenticated key.
    #[schemars(extend("writeOnly" = true))]
    pub s2_authenticated: Option<String>,
    /// The S2 Unauthenticated key.
    #[schemars(extend("writeOnly" = true))]
    pub s2_unauthenticated: Option<String>,
}

impl fmt::Debug for KeysConfig {
    // Keys must never reach a log (rule 6).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mark = |k: &Option<String>| k.as_ref().map(|_| "<redacted>");
        f.debug_struct("KeysConfig")
            .field("s2_access_control", &mark(&self.s2_access_control))
            .field("s2_authenticated", &mark(&self.s2_authenticated))
            .field("s2_unauthenticated", &mark(&self.s2_unauthenticated))
            .finish()
    }
}

/// One sensor.
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NodeConfig {
    /// The node id the stick gave it when it was paired (2 to 232).
    pub id: u16,
    /// What Lar calls it. The entity ids come from it: "Front door" gives `binary_sensor.front_door`.
    pub name: String,
    /// `contact` (a door or window contact) or `leak` (a flood and freeze sensor).
    pub kind: Kind,
    /// The S2 class the sensor was paired with. If left out, the driver tries each key.
    pub security: Option<Security>,
    /// Hours of silence before this sensor becomes unavailable; the default is the plugin's.
    pub quiet_after_hours: Option<f64>,
}

/// What a sensor is.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A door or window contact sensor.
    Contact,
    /// A flood and freeze sensor.
    Leak,
}

/// An S2 security class.
#[derive(Clone, Copy, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Security {
    /// S2 Unauthenticated.
    S2Unauthenticated,
    /// S2 Authenticated.
    S2Authenticated,
    /// S2 Access Control.
    S2AccessControl,
}

impl From<Security> for SecurityClass {
    fn from(s: Security) -> Self {
        match s {
            Security::S2Unauthenticated => SecurityClass::S2Unauthenticated,
            Security::S2Authenticated => SecurityClass::S2Authenticated,
            Security::S2AccessControl => SecurityClass::S2AccessControl,
        }
    }
}

fn hours_ok(hours: f64) -> bool {
    hours.is_finite() && hours > 0.0
}

fn parse_key(field: &str, text: &Option<String>) -> Result<Option<NetworkKey>, String> {
    match text {
        None => Ok(None),
        // The text of a key is never repeated in an error.
        Some(t) => NetworkKey::from_hex(t.trim())
            .map(Some)
            .map_err(|e| format!("{field}: {e}")),
    }
}

/// Parses the keys; checks ids 2..=232 and unique, names non-empty with unique slugs, hours and
/// seconds > 0. Messages name the field: "nodes[1].id: 233 is not a node id (2 to 232)".
pub fn validate(cfg: &ZwaveConfig) -> Result<ControllerConfig, String> {
    if cfg.port.trim().is_empty() {
        return Err("port must not be empty".into());
    }
    if !hours_ok(cfg.quiet_after_hours) {
        return Err("quiet_after_hours must be a number greater than 0".into());
    }
    if cfg.outage_secs == 0 {
        return Err("outage_secs must be greater than 0".into());
    }
    if cfg.radio_silent_after_minutes == 0 {
        return Err("radio_silent_after_minutes must be greater than 0".into());
    }
    let keys = Keys {
        s2_access_control: parse_key("keys.s2_access_control", &cfg.keys.s2_access_control)?,
        s2_authenticated: parse_key("keys.s2_authenticated", &cfg.keys.s2_authenticated)?,
        s2_unauthenticated: parse_key("keys.s2_unauthenticated", &cfg.keys.s2_unauthenticated)?,
    };

    let mut ids: HashMap<u16, usize> = HashMap::new();
    let mut slugs: HashMap<String, usize> = HashMap::new();
    let mut security = BTreeMap::new();
    for (i, n) in cfg.nodes.iter().enumerate() {
        if !(2..=232).contains(&n.id) {
            return Err(format!(
                "nodes[{i}].id: {} is not a node id (2 to 232)",
                n.id
            ));
        }
        if let Some(&other) = ids.get(&n.id) {
            return Err(format!(
                "nodes[{i}].id: {} is already used by nodes[{other}]",
                n.id
            ));
        }
        ids.insert(n.id, i);
        if n.name.trim().is_empty() {
            return Err(format!("nodes[{i}].name must not be empty"));
        }
        let slug = slugify(&n.name);
        if slugs.insert(slug.clone(), i).is_some() {
            return Err(format!(
                "nodes[{i}].name: another node has the same entity name `{slug}`"
            ));
        }
        if let Some(h) = n.quiet_after_hours
            && !hours_ok(h)
        {
            return Err(format!(
                "nodes[{i}].quiet_after_hours must be a number greater than 0"
            ));
        }
        if let Some(s) = n.security {
            security.insert(n.id, SecurityClass::from(s));
        }
    }
    Ok(ControllerConfig {
        port: PathBuf::from(cfg.port.trim()),
        keys,
        security,
        timings: Timings::default(),
    })
}
