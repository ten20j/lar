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
    pub fn parse(_s: &str) -> Connection {
        todo!("card PA")
    }

    /// `wired`, `2.4 GHz`, `5 GHz`, `6 GHz`, or the raw text.
    pub fn label(&self) -> String {
        todo!("card PA")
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
pub fn parse_units(_result: &serde_json::Value) -> Result<Vec<DecoUnit>, ModelError> {
    todo!("card PA")
}

/// `result` of `client_list`; `unit` is the Deco it was asked for (`None` for "default").
pub fn parse_clients(
    _result: &serde_json::Value,
    _unit: Option<Mac>,
) -> Result<Vec<Client>, ModelError> {
    todo!("card PA")
}

/// base64 to UTF-8, with the fallbacks in the plan's section 2.2.
pub fn decode_name(_raw: &str) -> String {
    todo!("card PA")
}

/// `living_room` becomes `Living room`.
pub fn preset_name(_key: &str) -> String {
    todo!("card PA")
}
