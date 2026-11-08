//! Importing Dyson credentials from Home Assistant or a Wi-Fi sticker (card IM fills in the bodies). No I/O.

use std::fmt;

use lar_plugin_api::slugify;

use crate::config::{DysonConfig, TemperatureUnit};

/// A Dyson found by an import. `Debug` is written by hand: the credential prints as `<redacted>`.
#[derive(Clone, PartialEq, Eq)]
pub struct ImportedDevice {
    /// The device's name.
    pub name: String,
    /// The serial number.
    pub serial: String,
    /// The local MQTT password.
    pub credential: String,
    /// The product type, "455A" already read as "455".
    pub product_type: String,
    /// The IP address, when known.
    pub host: Option<String>,
}

impl fmt::Debug for ImportedDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImportedDevice")
            .field("name", &self.name)
            .field("serial", &self.serial)
            .field("credential", &"<redacted>")
            .field("product_type", &self.product_type)
            .field("host", &self.host)
            .finish()
    }
}

/// The first line of every file `lar import dyson` writes.
pub const HEADER: &str = "# Imported by `lar import dyson`";

/// The dyson_local devices in HA's .storage/core.config_entries, plus notes about entries skipped.
pub fn from_ha_config_entries(json: &str) -> Result<(Vec<ImportedDevice>, Vec<String>), String> {
    let _ = json;
    todo!("card IM")
}

/// A device from its Wi-Fi sticker: SSID `DYSON-<serial>-<type>`, credential = base64(SHA-512(password)).
pub fn from_wifi(
    ssid: &str,
    password: &str,
    name: &str,
    host: &str,
) -> Result<ImportedDevice, String> {
    let _ = (ssid, password, name, host);
    todo!("card IM")
}

/// The devices of an already-imported, already-parsed file, for merging.
pub fn from_config(cfg: &DysonConfig) -> Vec<ImportedDevice> {
    let _ = cfg;
    todo!("card IM")
}

/// Replaces devices with the same serial; keeps the existing order, then appends the new ones.
pub fn merge(existing: Vec<ImportedDevice>, new: Vec<ImportedDevice>) -> Vec<ImportedDevice> {
    let _ = (existing, new);
    todo!("card IM")
}

/// The secret that holds a device's credential: "dyson_<slugify(name)>_credential".
pub fn secret_name(name: &str) -> String {
    format!("dyson_{}_credential", slugify(name))
}

/// The plugin file's text and the secrets to store.
pub fn render(
    devices: &[ImportedDevice],
    unit: TemperatureUnit,
    source: &str,
    today: jiff::civil::Date,
) -> (String, Vec<(String, String)>) {
    let _ = (devices, unit, source, today);
    todo!("card IM")
}
