//! The Dyson 455's MQTT messages (card DM fills in the bodies). No I/O.

use std::collections::BTreeMap;

/// The raw Dyson codes last reported. STATE-CHANGE's [old, new] pairs keep the new value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceState {
    /// From `product-state`.
    pub product: BTreeMap<String, String>,
    /// From ENVIRONMENTAL-CURRENT-SENSOR-DATA's `data`.
    pub env: BTreeMap<String, String>,
    /// Last CURRENT-STATE or STATE-CHANGE.
    pub state_seen: Option<jiff::Timestamp>,
    /// Last environment message.
    pub env_seen: Option<jiff::Timestamp>,
}

/// What a status message turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    /// CURRENT-STATE or STATE-CHANGE.
    State,
    /// ENVIRONMENTAL-CURRENT-SENSOR-DATA.
    Environment,
    /// Any other `msg`.
    Ignored,
}

impl DeviceState {
    /// Merges one message from the status topic. Unknown `msg` values are `Ignored`; bad JSON is an Err.
    pub fn apply(&mut self, payload: &[u8], now: jiff::Timestamp) -> Result<Applied, String> {
        let _ = (payload, now);
        todo!("card DM")
    }

    /// One raw product-state code.
    pub fn product(&self, key: &str) -> Option<&str> {
        self.product.get(key).map(String::as_str)
    }

    /// One raw environment code.
    pub fn env(&self, key: &str) -> Option<&str> {
        self.env.get(key).map(String::as_str)
    }
}

/// "455/<serial>/status/current".
pub fn status_topic(product_type: &str, serial: &str) -> String {
    let _ = (product_type, serial);
    todo!("card DM")
}

/// "455/<serial>/command".
pub fn command_topic(product_type: &str, serial: &str) -> String {
    let _ = (product_type, serial);
    todo!("card DM")
}

/// "2026-11-08T14:45:00Z": UTC, whatever the machine's time zone.
pub fn mqtt_time(now: jiff::Timestamp) -> String {
    let _ = now;
    todo!("card DM")
}

/// `{"msg":"REQUEST-CURRENT-STATE","time":…}`.
pub fn request_current_state(now: jiff::Timestamp) -> Vec<u8> {
    let _ = now;
    todo!("card DM")
}

/// `{"msg":"REQUEST-PRODUCT-ENVIRONMENT-CURRENT-SENSOR-DATA","time":…}`.
pub fn request_environment(now: jiff::Timestamp) -> Vec<u8> {
    let _ = now;
    todo!("card DM")
}

/// {"msg":"STATE-SET","time":…,"mode-reason":"LAPP","data":{…fields}}
pub fn state_set(now: jiff::Timestamp, fields: &[(&'static str, String)]) -> Vec<u8> {
    let _ = (now, fields);
    todo!("card DM")
}
