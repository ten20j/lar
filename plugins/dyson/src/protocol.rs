//! The Dyson 455's MQTT messages. No I/O.

use std::collections::BTreeMap;

use serde_json::Value;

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

/// One field's value: a plain string, or the new half of an `[old, new]` pair.
fn field_value(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(pair) => match pair.last() {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Merges the string-valued fields of the object at `obj` into `into`.
fn merge(into: &mut BTreeMap<String, String>, obj: &Value) {
    if let Some(map) = obj.as_object() {
        for (k, v) in map {
            if let Some(s) = field_value(v) {
                into.insert(k.clone(), s);
            }
        }
    }
}

impl DeviceState {
    /// Merges one message from the status topic. Unknown `msg` values are `Ignored`; bad JSON is an Err.
    pub fn apply(&mut self, payload: &[u8], now: jiff::Timestamp) -> Result<Applied, String> {
        let v: Value = serde_json::from_slice(payload).map_err(|e| format!("bad JSON: {e}"))?;
        let msg = v
            .get("msg")
            .and_then(Value::as_str)
            .ok_or_else(|| "message has no msg".to_string())?;
        match msg {
            "CURRENT-STATE" | "STATE-CHANGE" => {
                let ps = v
                    .get("product-state")
                    .filter(|p| p.is_object())
                    .ok_or_else(|| format!("{msg} has no product-state"))?;
                merge(&mut self.product, ps);
                self.state_seen = Some(now);
                Ok(Applied::State)
            }
            "ENVIRONMENTAL-CURRENT-SENSOR-DATA" => {
                let data = v
                    .get("data")
                    .filter(|d| d.is_object())
                    .ok_or_else(|| format!("{msg} has no data"))?;
                merge(&mut self.env, data);
                self.env_seen = Some(now);
                Ok(Applied::Environment)
            }
            _ => Ok(Applied::Ignored),
        }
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
    format!("{product_type}/{serial}/status/current")
}

/// "455/<serial>/command".
pub fn command_topic(product_type: &str, serial: &str) -> String {
    format!("{product_type}/{serial}/command")
}

/// "2026-11-08T14:45:00Z": UTC, whatever the machine's time zone.
pub fn mqtt_time(now: jiff::Timestamp) -> String {
    // A Timestamp formats in UTC, so no time zone is consulted.
    now.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn json_str(s: &str) -> String {
    // Serializing a &str cannot fail; the fallback keeps the output valid JSON anyway.
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

fn request(msg: &str, now: jiff::Timestamp) -> Vec<u8> {
    format!(
        "{{\"msg\":{},\"time\":{}}}",
        json_str(msg),
        json_str(&mqtt_time(now))
    )
    .into_bytes()
}

/// `{"msg":"REQUEST-CURRENT-STATE","time":…}`.
pub fn request_current_state(now: jiff::Timestamp) -> Vec<u8> {
    request("REQUEST-CURRENT-STATE", now)
}

/// `{"msg":"REQUEST-PRODUCT-ENVIRONMENT-CURRENT-SENSOR-DATA","time":…}`.
pub fn request_environment(now: jiff::Timestamp) -> Vec<u8> {
    request("REQUEST-PRODUCT-ENVIRONMENT-CURRENT-SENSOR-DATA", now)
}

/// {"msg":"STATE-SET","time":…,"mode-reason":"LAPP","data":{…fields}}
pub fn state_set(now: jiff::Timestamp, fields: &[(&'static str, String)]) -> Vec<u8> {
    // Built by hand so the keys keep the order the device documentation shows.
    let data = fields
        .iter()
        .map(|(k, v)| format!("{}:{}", json_str(k), json_str(v)))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"msg\":\"STATE-SET\",\"time\":{},\"mode-reason\":\"LAPP\",\"data\":{{{data}}}}}",
        json_str(&mqtt_time(now))
    )
    .into_bytes()
}
