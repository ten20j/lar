//! The simulated device's state and the JSON it speaks. Written from the protocol notes in the
//! Phase 2 plan (section 2.2), not from the plugin's code, so a plugin misreading shows up in tests.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lar_mqtt::QoS;
use lar_mqtt::packet::{Packet, Publish};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::DeviceSpec;

/// What the simulation tells one client's task to do.
pub(crate) enum Outbound {
    /// Write this packet to the socket.
    Packet(Packet),
    /// Close the socket now.
    Close,
}

/// One connected client, as the simulation sees it.
pub(crate) struct ClientEntry {
    /// Unique per connection; the oldest has the smallest.
    pub id: u64,
    /// How to reach its task.
    pub tx: UnboundedSender<Outbound>,
    /// Whether it subscribed to the status topic.
    pub subscribed: bool,
}

/// The simulated device's state.
pub(crate) struct Sim {
    pub spec: DeviceSpec,
    pub product: BTreeMap<String, String>,
    pub env: BTreeMap<String, String>,
    pub commands: Vec<Value>,
    pub ignore_state_set: bool,
    pub silent: bool,
    pub protocols: Vec<u8>,
    pub max_clients: Option<usize>,
    pub kick_oldest: bool,
    pub apply_delay: Duration,
    pub clients: Vec<ClientEntry>,
    pub next_id: u64,
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

impl Sim {
    /// A device in its initial state (plan section 5.5).
    pub fn new(spec: DeviceSpec) -> Self {
        let product = map(&[
            ("fmod", "FAN"),
            ("fnsp", "0004"),
            ("oson", "OFF"),
            ("nmod", "OFF"),
            ("hmod", "HEAT"),
            ("hsta", "HEAT"),
            ("hmax", "2950"),
            ("tilt", "OK"),
            ("ffoc", "OFF"),
            ("rhtm", "ON"),
            ("qtar", "0003"),
            ("filf", "3500"),
            ("ercd", "NONE"),
            ("wacd", "NONE"),
        ]);
        let env = map(&[
            ("tact", "2930"),
            ("hact", "0045"),
            ("pact", "0002"),
            ("vact", "0001"),
            ("sltm", "OFF"),
        ]);
        Self {
            spec,
            product,
            env,
            commands: Vec::new(),
            ignore_state_set: false,
            silent: false,
            protocols: vec![3, 4],
            max_clients: None,
            kick_oldest: false,
            apply_delay: Duration::from_millis(200),
            clients: Vec::new(),
            next_id: 0,
        }
    }

    /// The topic the device publishes on.
    pub fn status_topic(&self) -> String {
        format!(
            "{}/{}/status/current",
            self.spec.product_type, self.spec.serial
        )
    }

    /// The topic the device listens on.
    pub fn command_topic(&self) -> String {
        format!("{}/{}/command", self.spec.product_type, self.spec.serial)
    }

    /// `hsta` follows the other fields, as on the real heater.
    fn recompute_hsta(&mut self) {
        let heating = self.product.get("fmod").is_some_and(|m| m != "OFF")
            && self.product.get("hmod").is_some_and(|m| m == "HEAT")
            && match (
                self.env.get("tact").and_then(|t| t.parse::<i32>().ok()),
                self.product.get("hmax").and_then(|t| t.parse::<i32>().ok()),
            ) {
                (Some(t), Some(max)) => t < max,
                _ => false,
            };
        let v = if heating { "HEAT" } else { "OFF" };
        self.product.insert("hsta".to_string(), v.to_string());
    }

    /// Queues a status-topic message to every subscribed client.
    fn publish_status(&self, body: &Value) {
        let payload = body.to_string().into_bytes();
        let topic = self.status_topic();
        for c in self.clients.iter().filter(|c| c.subscribed) {
            // A closed receiver only means that client is going away.
            let _ = c.tx.send(Outbound::Packet(Packet::Publish(Publish {
                dup: false,
                qos: QoS::AtMostOnce,
                retain: false,
                topic: topic.clone(),
                pkid: None,
                payload: payload.clone(),
            })));
        }
    }

    /// Applies product changes, recomputes `hsta` and sends STATE-CHANGE with every field as `[old, new]`.
    /// Unless `always`, nothing is sent when nothing changed.
    pub fn apply(&mut self, changes: &[(String, String)], always: bool) {
        let old = self.product.clone();
        for (k, v) in changes {
            self.product.insert(k.clone(), v.clone());
        }
        self.recompute_hsta();
        if !always && self.product == old {
            return;
        }
        let pairs: serde_json::Map<String, Value> = self
            .product
            .iter()
            .map(|(k, new)| {
                let was = old.get(k).unwrap_or(new);
                (k.clone(), json!([was, new]))
            })
            .collect();
        let body = json!({
            "msg": "STATE-CHANGE",
            "time": utc_now(),
            "mode-reason": "LAPP",
            "state-reason": "MODE",
            "product-state": pairs,
        });
        self.publish_status(&body);
    }

    /// Changes an environment field; `hsta` depends on `tact`.
    pub fn set_env(&mut self, key: &str, value: &str) {
        self.env.insert(key.to_string(), value.to_string());
        self.apply(&[], false);
    }

    /// The `CURRENT-STATE` message.
    pub fn current_state(&self) -> Value {
        json!({
            "msg": "CURRENT-STATE",
            "time": utc_now(),
            "mode-reason": "LAPP",
            "state-reason": "MODE",
            "product-state": self.product,
        })
    }

    /// The `ENVIRONMENTAL-CURRENT-SENSOR-DATA` message.
    pub fn environment(&self) -> Value {
        json!({
            "msg": "ENVIRONMENTAL-CURRENT-SENSOR-DATA",
            "time": utc_now(),
            "data": self.env,
        })
    }

    /// Queues the answer to a request on the command topic; unknown messages get none.
    pub fn answer_request(&self, msg: &str) {
        match msg {
            "REQUEST-CURRENT-STATE" => self.publish_status(&self.current_state()),
            "REQUEST-PRODUCT-ENVIRONMENT-CURRENT-SENSOR-DATA" => {
                self.publish_status(&self.environment());
            }
            _ => {}
        }
    }

    /// Closes every client now.
    pub fn drop_clients(&mut self) {
        for c in self.clients.drain(..) {
            let _ = c.tx.send(Outbound::Close);
        }
    }
}

/// The current UTC time as `%Y-%m-%dT%H:%M:%SZ`.
pub(crate) fn utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format_utc(secs)
}

/// Formats Unix seconds as `%Y-%m-%dT%H:%M:%SZ` (Howard Hinnant's civil-from-days algorithm).
fn format_utc(secs: u64) -> String {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::format_utc;

    #[test]
    fn formats_known_instants() {
        assert_eq!(format_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_utc(1_794_149_100), "2026-11-08T14:45:00Z");
        assert_eq!(format_utc(951_782_400), "2000-02-29T00:00:00Z");
    }
}
