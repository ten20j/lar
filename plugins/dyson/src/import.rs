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
    // The parse error is not echoed: this file holds credentials and parser messages can quote input.
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("not valid JSON (line {})", e.line()))?;
    let entries = root
        .pointer("/data/entries")
        .and_then(|v| v.as_array())
        .ok_or("no data.entries list: this doesn't look like HA's core.config_entries")?;
    let text = |v: &serde_json::Value, k: &str| -> Option<String> {
        v.get(k)
            .and_then(|x| x.as_str())
            .map(|x| x.trim().to_string())
    };
    let mut devices = Vec::new();
    let mut notes = Vec::new();
    for entry in entries {
        if entry.get("domain").and_then(|d| d.as_str()) != Some("dyson_local") {
            continue;
        }
        let title = text(entry, "title").unwrap_or_default();
        let Some(data) = entry.get("data") else {
            notes.push(format!(
                "skipped dyson_local entry \"{title}\": it has no data"
            ));
            continue;
        };
        if data.get("auth").is_some() {
            notes.push(format!(
                "skipped dyson_local entry \"{title}\": it is a MyDyson cloud account, not a device"
            ));
            continue;
        }
        let (Some(serial), Some(credential)) = (
            text(data, "serial").filter(|s| !s.is_empty()),
            text(data, "credential").filter(|s| !s.is_empty()),
        ) else {
            notes.push(format!(
                "skipped dyson_local entry \"{title}\": it has no serial and credential"
            ));
            continue;
        };
        let device_type = text(data, "device_type").unwrap_or_default();
        let product_type = normalize_type(&device_type);
        if product_type != "455" {
            notes.push(format!(
                "skipped {serial}: product type {device_type:?} is not supported (only 455)"
            ));
            continue;
        }
        let name = text(data, "name")
            .filter(|n| !n.is_empty())
            .or_else(|| Some(title.clone()).filter(|n| !n.is_empty()))
            .unwrap_or_else(|| serial.clone());
        if entry.get("disabled_by").is_some_and(|d| !d.is_null()) {
            notes.push(format!("{name} ({serial}) is disabled in Home Assistant"));
        }
        let host = text(data, "host").filter(|h| !h.is_empty());
        devices.push(ImportedDevice {
            name,
            serial,
            credential,
            product_type,
            host,
        });
    }
    if devices.is_empty() {
        return Err("no dyson_local devices found in the config entries".into());
    }
    Ok((devices, notes))
}

/// `AB1-US-ABC1234A`: the same rule as `config::validate`, which keeps its copy private.
fn serial_ok(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let alnum = |c: char| c.is_ascii_digit() || c.is_ascii_uppercase();
    matches!(parts.as_slice(), [a, b, c]
        if a.chars().count() == 3 && a.chars().all(alnum)
        && b.chars().count() == 2 && b.chars().all(|c| c.is_ascii_uppercase())
        && c.chars().count() == 8 && c.chars().all(alnum))
}

/// "455A" becomes "455": three digits and one trailing capital letter lose the letter.
fn normalize_type(t: &str) -> String {
    let t = t.trim();
    let b = t.as_bytes();
    if b.len() == 4 && b[..3].iter().all(u8::is_ascii_digit) && b[3].is_ascii_uppercase() {
        t[..3].to_string()
    } else {
        t.to_string()
    }
}

/// Standard-alphabet, padded base64, written by hand to avoid a new crate.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let n = (u32::from(chunk[0]) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A device from its Wi-Fi sticker: SSID `DYSON-<serial>-<type>`, credential = base64(SHA-512(password)).
pub fn from_wifi(
    ssid: &str,
    password: &str,
    name: &str,
    host: &str,
) -> Result<ImportedDevice, String> {
    let bad_ssid = || {
        format!(
            "Wi-Fi name \"{}\" is not of the form DYSON-<serial>-<type>, like DYSON-AB1-US-ABC1234A-455",
            ssid.trim()
        )
    };
    let rest = ssid.trim().strip_prefix("DYSON-").ok_or_else(bad_ssid)?;
    let (serial, device_type) = rest.rsplit_once('-').ok_or_else(bad_ssid)?;
    let tb = device_type.as_bytes();
    let type_ok = (tb.len() == 3 || (tb.len() == 4 && tb[3].is_ascii_uppercase()))
        && tb[..3].iter().all(u8::is_ascii_digit);
    if !serial_ok(serial) || !type_ok {
        return Err(bad_ssid());
    }
    let name = name.trim();
    if name.is_empty() {
        return Err("the name must not be empty".into());
    }
    let host = host.trim();
    if host.is_empty() {
        return Err("the host must not be empty".into());
    }
    if password.is_empty() {
        return Err("the Wi-Fi password must not be empty".into());
    }
    let digest = ring::digest::digest(&ring::digest::SHA512, password.as_bytes());
    Ok(ImportedDevice {
        name: name.to_string(),
        serial: serial.to_string(),
        credential: base64(digest.as_ref()),
        product_type: normalize_type(device_type),
        host: Some(host.to_string()),
    })
}

/// The devices of an already-imported, already-parsed file, for merging.
pub fn from_config(cfg: &DysonConfig) -> Vec<ImportedDevice> {
    cfg.devices
        .iter()
        .map(|d| ImportedDevice {
            name: d.name.clone(),
            serial: d.serial.clone(),
            credential: d.credential.clone(),
            product_type: d.product_type.clone(),
            host: Some(d.host.clone()).filter(|h| !h.is_empty()),
        })
        .collect()
}

/// Replaces devices with the same serial; keeps the existing order, then appends the new ones.
pub fn merge(existing: Vec<ImportedDevice>, new: Vec<ImportedDevice>) -> Vec<ImportedDevice> {
    let mut out = existing;
    for n in new {
        match out.iter_mut().find(|d| d.serial == n.serial) {
            Some(slot) => *slot = n,
            None => out.push(n),
        }
    }
    out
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
    // serde_json's string escaping is valid YAML double-quoted escaping too.
    let q = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    let unit = match unit {
        TemperatureUnit::Celsius => "celsius",
        TemperatureUnit::Fahrenheit => "fahrenheit",
    };
    let mut text = format!(
        "{HEADER} from {source} on {today}.\n\
         # Lar's web UI edits this file as text. The credentials are in secrets.yaml.\n\
         temperature_unit: {unit}\n\
         devices:\n"
    );
    let mut secrets = Vec::new();
    for d in devices {
        let secret = secret_name(&d.name);
        text.push_str(&format!("  - name: {}\n", q(&d.name)));
        text.push_str(&format!("    serial: {}\n", q(&d.serial)));
        text.push_str(&format!("    credential: !secret {secret}\n"));
        text.push_str(&format!("    product_type: {}\n", q(&d.product_type)));
        match &d.host {
            Some(h) => text.push_str(&format!("    host: {}\n", q(h))),
            None => text.push_str("    host: \"\"  # TODO: the Dyson's IP address\n"),
        }
        secrets.push((secret, d.credential.clone()));
    }
    (text, secrets)
}
