//! The contents of `plugins/dyson.yaml`. Doc comments here become the settings form's help text.

use std::collections::HashSet;
use std::fmt;

use lar_plugin_api::{PluginError, slugify};
use schemars::JsonSchema;
use serde::Deserialize;

fn thirty() -> u64 {
    30
}

fn type_455() -> String {
    "455".to_string()
}

fn port_1883() -> u16 {
    1883
}

/// The contents of `plugins/dyson.yaml`.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DysonConfig {
    /// The Dysons Lar controls.
    pub devices: Vec<DeviceConfig>,
    /// The unit for temperatures in entity states and in `climate.set_temperature`.
    #[serde(default)]
    pub temperature_unit: TemperatureUnit,
    /// How often to ask each Dyson for its sensor readings, in seconds (at least 10).
    #[serde(default = "thirty")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub environment_interval_secs: u64,
    /// The MQTT version the Dysons speak. Home Assistant's Dyson integration uses 3.1.
    #[serde(default)]
    #[schemars(extend("x-lar-advanced" = true))]
    pub mqtt_version: MqttVersion,
}

/// One Dyson.
#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeviceConfig {
    /// What Lar calls it. Entity ids come from it: "Office" gives `climate.office`.
    pub name: String,
    /// The serial number, as on the sticker: AB1-US-ABC1234A.
    pub serial: String,
    /// The device's local MQTT password (Home Assistant's `credential`).
    #[schemars(extend("writeOnly" = true))]
    pub credential: String,
    /// The product type. Only "455" (Pure Hot+Cool Link) is supported.
    #[serde(default = "type_455")]
    pub product_type: String,
    /// The Dyson's IP address or host name. Reserve a fixed address for it in the router.
    pub host: String,
    /// The device's MQTT port.
    #[serde(default = "port_1883")]
    #[schemars(extend("x-lar-advanced" = true))]
    pub port: u16,
}

impl fmt::Debug for DeviceConfig {
    // The credential must never reach a log or a trace.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceConfig")
            .field("name", &self.name)
            .field("serial", &self.serial)
            .field("credential", &"<redacted>")
            .field("product_type", &self.product_type)
            .field("host", &self.host)
            .field("port", &self.port)
            .finish()
    }
}

/// Celsius or Fahrenheit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TemperatureUnit {
    /// Degrees Celsius.
    #[default]
    Celsius,
    /// Degrees Fahrenheit.
    Fahrenheit,
}

impl TemperatureUnit {
    /// "°C" or "°F".
    pub fn symbol(self) -> &'static str {
        match self {
            TemperatureUnit::Celsius => "°C",
            TemperatureUnit::Fahrenheit => "°F",
        }
    }
}

/// The MQTT protocol version.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
pub enum MqttVersion {
    /// MQTT 3.1, which libdyson uses.
    #[default]
    #[serde(rename = "3.1")]
    V31,
    /// MQTT 3.1.1.
    #[serde(rename = "3.1.1")]
    V311,
}

impl MqttVersion {
    /// The matching `lar-mqtt` protocol.
    pub fn protocol(self) -> lar_mqtt::Protocol {
        match self {
            MqttVersion::V31 => lar_mqtt::Protocol::V31,
            MqttVersion::V311 => lar_mqtt::Protocol::V311,
        }
    }
}

fn bad(msg: String) -> PluginError {
    PluginError::Config(msg)
}

/// `AB1-US-ABC1234A`: three of [0-9A-Z], two of [A-Z], eight of [0-9A-Z], dash separated.
pub(crate) fn serial_ok(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let alnum = |c: char| c.is_ascii_digit() || c.is_ascii_uppercase();
    matches!(parts.as_slice(), [a, b, c]
        if a.chars().count() == 3 && a.chars().all(alnum)
        && b.chars().count() == 2 && b.chars().all(|c| c.is_ascii_uppercase())
        && c.chars().count() == 8 && c.chars().all(alnum))
}

/// "455A" becomes "455": three digits and one trailing capital letter lose the letter.
pub(crate) fn normalize_type(t: &str) -> String {
    let t = t.trim();
    let b = t.as_bytes();
    if b.len() == 4 && b[..3].iter().all(u8::is_ascii_digit) && b[3].is_ascii_uppercase() {
        t[..3].to_string()
    } else {
        t.to_string()
    }
}

/// Normalizes in place ("455A" becomes "455"; name, serial and host are trimmed), then checks the rules below.
pub fn validate(cfg: &mut DysonConfig) -> Result<(), PluginError> {
    if cfg.devices.is_empty() {
        return Err(bad("devices must list at least one Dyson".into()));
    }
    let mut slugs = HashSet::new();
    let mut serials = HashSet::new();
    for (i, d) in cfg.devices.iter_mut().enumerate() {
        d.name = d.name.trim().to_string();
        d.serial = d.serial.trim().to_string();
        d.host = d.host.trim().to_string();
        d.product_type = normalize_type(&d.product_type);
        let n = d.name.clone();
        if n.is_empty() {
            return Err(bad(format!("devices[{i}]: name must not be empty")));
        }
        let slug = slugify(&n);
        if !slugs.insert(slug.clone()) {
            return Err(bad(format!(
                "devices[{i}] ({n}): another device has the same entity prefix `{slug}`"
            )));
        }
        if !serial_ok(&d.serial) {
            return Err(bad(format!(
                "devices[{i}] ({n}): serial \"{}\" doesn't look like a Dyson serial (AB1-US-ABC1234A)",
                d.serial
            )));
        }
        if !serials.insert(d.serial.clone()) {
            return Err(bad(format!(
                "devices[{i}] ({n}): serial {} is listed twice",
                d.serial
            )));
        }
        if d.product_type != "455" {
            return Err(bad(format!(
                "devices[{i}] ({n}): product type {} is not supported yet; Lar supports the Pure Hot+Cool Link (455)",
                d.product_type
            )));
        }
        if d.credential.trim().is_empty() {
            return Err(bad(format!(
                "devices[{i}] ({n}): credential must not be empty"
            )));
        }
        if d.host.is_empty() || d.host.contains("://") || d.host.contains(char::is_whitespace) {
            return Err(bad(format!(
                "devices[{i}] ({n}): host must be the Dyson's IP address or host name (reserve one for it in the router)"
            )));
        }
        if d.port == 0 {
            return Err(bad(format!("devices[{i}] ({n}): port must not be 0")));
        }
    }
    if cfg.environment_interval_secs < 10 {
        return Err(bad("environment_interval_secs must be at least 10".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "s3cr3t-credential";

    fn device(name: &str, serial: &str) -> DeviceConfig {
        DeviceConfig {
            name: name.into(),
            serial: serial.into(),
            credential: SECRET.into(),
            product_type: "455".into(),
            host: "192.168.68.61".into(),
            port: 1883,
        }
    }

    fn good() -> DysonConfig {
        DysonConfig {
            devices: vec![
                device("Evelyn's Room", "AB1-US-ABC1234A"),
                device("Office", "CD2-GB-XYZ98765"),
            ],
            temperature_unit: TemperatureUnit::Celsius,
            environment_interval_secs: 30,
            mqtt_version: MqttVersion::V31,
        }
    }

    fn err_of(mutate: impl FnOnce(&mut DysonConfig)) -> String {
        let mut cfg = good();
        mutate(&mut cfg);
        let msg = validate(&mut cfg).unwrap_err().to_string();
        assert!(!msg.contains(SECRET), "credential leaked: {msg}");
        msg
    }

    #[test]
    fn a_good_config_passes_and_is_normalized() {
        let mut cfg = good();
        cfg.devices[0].name = "  Evelyn's Room ".into();
        cfg.devices[0].serial = " AB1-US-ABC1234A ".into();
        cfg.devices[0].host = " 10.0.0.1 ".into();
        cfg.devices[0].product_type = "455A".into();
        validate(&mut cfg).unwrap();
        let d = &cfg.devices[0];
        assert_eq!(
            (d.name.as_str(), d.serial.as_str(), d.host.as_str()),
            ("Evelyn's Room", "AB1-US-ABC1234A", "10.0.0.1")
        );
        assert_eq!(d.product_type, "455");
    }

    #[test]
    fn no_devices() {
        assert_eq!(
            err_of(|c| c.devices.clear()),
            "config: devices must list at least one Dyson"
        );
    }

    #[test]
    fn empty_name() {
        assert_eq!(
            err_of(|c| c.devices[1].name = "  ".into()),
            "config: devices[1]: name must not be empty"
        );
    }

    #[test]
    fn duplicate_prefix() {
        assert_eq!(
            err_of(|c| c.devices[1].name = "EVELYN S ROOM".into()),
            "config: devices[1] (EVELYN S ROOM): another device has the same entity prefix `evelyn_s_room`"
        );
    }

    #[test]
    fn bad_serials() {
        for bad_serial in [
            "ab1-us-abc1234a",
            "AB1-US-ABC1234",
            "AB1-U5-ABC1234A",
            "AB1US-ABC1234A",
            "",
        ] {
            assert_eq!(
                err_of(|c| c.devices[1].serial = bad_serial.into()),
                format!(
                    "config: devices[1] (Office): serial \"{bad_serial}\" doesn't look like a Dyson serial (AB1-US-ABC1234A)"
                )
            );
        }
    }

    #[test]
    fn duplicate_serial() {
        assert_eq!(
            err_of(|c| c.devices[1].serial = "AB1-US-ABC1234A".into()),
            "config: devices[1] (Office): serial AB1-US-ABC1234A is listed twice"
        );
    }

    #[test]
    fn unsupported_product_type() {
        assert_eq!(
            err_of(|c| c.devices[1].product_type = "358".into()),
            "config: devices[1] (Office): product type 358 is not supported yet; Lar supports the Pure Hot+Cool Link (455)"
        );
    }

    #[test]
    fn empty_credential() {
        assert_eq!(
            err_of(|c| c.devices[0].credential = " ".into()),
            "config: devices[0] (Evelyn's Room): credential must not be empty"
        );
    }

    #[test]
    fn bad_hosts() {
        for host in ["", "http://10.0.0.1", "10.0.0.1 x"] {
            assert_eq!(
                err_of(|c| c.devices[1].host = host.into()),
                "config: devices[1] (Office): host must be the Dyson's IP address or host name (reserve one for it in the router)"
            );
        }
    }

    #[test]
    fn zero_port() {
        assert_eq!(
            err_of(|c| c.devices[1].port = 0),
            "config: devices[1] (Office): port must not be 0"
        );
    }

    #[test]
    fn interval_too_short() {
        assert_eq!(
            err_of(|c| c.environment_interval_secs = 9),
            "config: environment_interval_secs must be at least 10"
        );
    }

    #[test]
    fn device_debug_hides_the_credential() {
        let text = format!("{:?}", good());
        assert!(!text.contains(SECRET), "{text}");
        assert!(text.contains("<redacted>"));
    }

    #[test]
    fn units_and_versions() {
        assert_eq!(TemperatureUnit::Celsius.symbol(), "°C");
        assert_eq!(TemperatureUnit::Fahrenheit.symbol(), "°F");
        assert_eq!(MqttVersion::default().protocol(), lar_mqtt::Protocol::V31);
        assert_eq!(MqttVersion::V311.protocol(), lar_mqtt::Protocol::V311);
    }

    #[test]
    fn yaml_defaults_parse() {
        let text = "temperature_unit: fahrenheit\nmqtt_version: \"3.1.1\"\ndevices:\n  - name: a\n    serial: AB1-US-ABC1234A\n    credential: c\n    host: h\n";
        let cfg: DysonConfig = serde_saphyr_free_parse(text);
        assert_eq!(cfg.temperature_unit, TemperatureUnit::Fahrenheit);
        assert_eq!(cfg.mqtt_version, MqttVersion::V311);
        assert_eq!(cfg.environment_interval_secs, 30);
        assert_eq!(cfg.devices[0].product_type, "455");
        assert_eq!(cfg.devices[0].port, 1883);
    }

    /// Parses through `PluginConfig`, the way the real plugin does.
    fn serde_saphyr_free_parse(text: &str) -> DysonConfig {
        lar_plugin_api::PluginConfig {
            path: "plugins/dyson.yaml".into(),
            text: text.into(),
            redact: vec![],
        }
        .parse()
        .unwrap()
    }
}
