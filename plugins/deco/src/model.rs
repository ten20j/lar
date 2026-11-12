//! What the Deco reports, as plain types (Phase 4 plan section 5.4). Parsing is card PA.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A MAC address; displays as lowercase with colons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mac(pub [u8; 6]);

impl Mac {
    /// 12 hex digits, with separators `:` or `-` or none, in any case.
    pub fn parse(s: &str) -> Option<Mac> {
        let digits: Vec<u8> = s
            .trim()
            .bytes()
            .filter(|b| *b != b':' && *b != b'-')
            .collect();
        // Separators must be consistent: either none, or one after every second digit.
        let separators = s.trim().len() - digits.len();
        if digits.len() != 12 || !(separators == 0 || separators == 5) {
            return None;
        }
        let mut out = [0u8; 6];
        for (i, pair) in digits.chunks(2).enumerate() {
            let text = std::str::from_utf8(pair).ok()?;
            if !pair.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            out[i] = u8::from_str_radix(text, 16).ok()?;
        }
        Some(Mac(out))
    }
}

impl fmt::Display for Mac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = self.0;
        write!(
            f,
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5]
        )
    }
}

// Saved as text so `lar.db` and fixtures stay readable.
impl Serialize for Mac {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Mac {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Mac::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("`{text}` is not a MAC address")))
    }
}

/// How a client is connected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    /// A cable.
    Wired,
    /// Wi-Fi, 2.4 GHz.
    Band2_4,
    /// Wi-Fi, 5 GHz.
    Band5,
    /// Wi-Fi, 6 GHz.
    Band6,
    /// Anything else, as the Deco wrote it.
    Other(String),
}

impl Connection {
    /// `wired`, `band2_4`, `band5`, `band6`; anything else is `Other(s)`.
    pub fn parse(s: &str) -> Connection {
        match s {
            "wired" => Connection::Wired,
            "band2_4" => Connection::Band2_4,
            "band5" => Connection::Band5,
            "band6" => Connection::Band6,
            other => Connection::Other(other.to_string()),
        }
    }

    /// `wired`, `2.4 GHz`, `5 GHz`, `6 GHz`, or the raw text.
    pub fn label(&self) -> String {
        match self {
            Connection::Wired => "wired".to_string(),
            Connection::Band2_4 => "2.4 GHz".to_string(),
            Connection::Band5 => "5 GHz".to_string(),
            Connection::Band6 => "6 GHz".to_string(),
            Connection::Other(s) => s.clone(),
        }
    }
}

/// One Deco unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecoUnit {
    /// The unit's MAC.
    pub mac: Mac,
    /// Its display name.
    pub name: String,
    /// Its IP address, if reported.
    pub ip: Option<String>,
    /// Whether it is the main unit (the one wired to the modem).
    pub main: bool,
    /// The model, for example `X55`.
    pub model: String,
    /// The hardware version.
    pub hardware: String,
    /// The firmware version.
    pub firmware: String,
}

/// One connected device, as the Deco reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Client {
    /// The device's MAC.
    pub mac: Mac,
    /// Its name, decoded.
    pub name: String,
    /// Its IP address, if reported.
    pub ip: Option<String>,
    /// Whether the Deco says it is online.
    pub online: bool,
    /// Wired or which Wi-Fi band.
    pub connection: Connection,
    /// The Deco network it joined, for example `main` or `guest`.
    pub interface: String,
    /// The Deco unit that was asked for it; `None` when asked for "default".
    pub unit: Option<Mac>,
}

/// The answer had the wrong shape.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ModelError {
    /// What was wrong.
    #[error("{0}")]
    Shape(String),
}

/// `result` of `device_list`. A unit without a valid `mac` is skipped (logged at debug).
pub fn parse_units(result: &serde_json::Value) -> Result<Vec<DecoUnit>, ModelError> {
    let list = result
        .get("device_list")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ModelError::Shape("no device_list".to_string()))?;
    let mut units = Vec::with_capacity(list.len());
    for item in list {
        let Some(mac) = text(item, "mac").and_then(Mac::parse) else {
            tracing::debug!("skipping a Deco unit without a valid MAC");
            continue;
        };
        let custom = text(item, "custom_nickname")
            .map(decode_name)
            .filter(|n| !n.is_empty());
        let preset = text(item, "nickname")
            .map(preset_name)
            .filter(|n| !n.is_empty());
        units.push(DecoUnit {
            mac,
            name: custom.or(preset).unwrap_or_else(|| mac.to_string()),
            ip: valid_ip(item, "device_ip"),
            main: text(item, "role") == Some("master"),
            model: text(item, "device_model").unwrap_or_default().to_string(),
            hardware: text(item, "hardware_ver").unwrap_or_default().to_string(),
            firmware: text(item, "software_ver").unwrap_or_default().to_string(),
        });
    }
    Ok(units)
}

/// `result` of `client_list`; `unit` is the Deco it was asked for (`None` for "default").
pub fn parse_clients(
    result: &serde_json::Value,
    unit: Option<Mac>,
) -> Result<Vec<Client>, ModelError> {
    let list = result
        .get("client_list")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ModelError::Shape("no client_list".to_string()))?;
    let mut clients = Vec::with_capacity(list.len());
    for item in list {
        let Some(mac) = text(item, "mac").and_then(Mac::parse) else {
            tracing::debug!("skipping a client without a valid MAC");
            continue;
        };
        clients.push(Client {
            mac,
            name: text(item, "name").map(decode_name).unwrap_or_default(),
            ip: valid_ip(item, "ip"),
            // The Deco may leave `online` out; a listed client is then taken as online.
            online: item.get("online").and_then(|v| v.as_bool()).unwrap_or(true),
            connection: Connection::parse(text(item, "connection_type").unwrap_or_default()),
            interface: text(item, "interface").unwrap_or_default().to_string(),
            unit,
        });
    }
    Ok(clients)
}

/// A string field of a JSON object, if present.
fn text<'a>(item: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    item.get(key).and_then(|v| v.as_str())
}

/// An IP field kept only when it parses as IPv4 or IPv6 (the Deco writes `UNKNOWN`).
fn valid_ip(item: &serde_json::Value, key: &str) -> Option<String> {
    text(item, key)
        .map(str::trim)
        .filter(|s| s.parse::<std::net::IpAddr>().is_ok())
        .map(str::to_string)
}

/// base64 to UTF-8, with the fallbacks in the plan's section 2.2.
pub fn decode_name(raw: &str) -> String {
    let decoded = base64_decode(raw)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        // Real names have no control characters; random bytes that happen to be UTF-8 often do.
        .filter(|s| !s.chars().any(char::is_control));
    let name = decoded.unwrap_or_else(|| raw.to_string());
    match name
        .strip_prefix("<Error Decoding ")
        .and_then(|rest| rest.strip_suffix('>'))
    {
        Some(inner) => inner.to_string(),
        None => name,
    }
}

/// `living_room` becomes `Living room`.
pub fn preset_name(key: &str) -> String {
    let spaced = key.replace('_', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Strict standard base64 (padding required). A small private decoder: this card may not add a
/// dependency, and `crypto.rs` belongs to another card.
fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.trim().as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return None;
    }
    let value = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some(u32::from(b - b'A')),
            b'a'..=b'z' => Some(u32::from(b - b'a') + 26),
            b'0'..=b'9' => Some(u32::from(b - b'0') + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let last = bytes.len() / 4 - 1;
    for (i, quad) in bytes.chunks(4).enumerate() {
        let pad = quad.iter().rev().take_while(|b| **b == b'=').count();
        if pad > 2 || (pad > 0 && i != last) {
            return None;
        }
        let mut acc = 0u32;
        for b in &quad[..4 - pad] {
            acc = (acc << 6) | value(*b)?;
        }
        acc <<= 6 * pad as u32;
        let triple = acc.to_be_bytes();
        out.extend_from_slice(&triple[1..4 - pad]);
    }
    Some(out)
}
