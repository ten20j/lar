//! A fake Dyson 455: an MQTT 3.1/3.1.1 broker on one loopback port that behaves like the device
//! (Phase 2 plan section 5.5). It shares `lar_mqtt::packet` for framing and nothing else with the
//! plugin, so a misreading of the protocol in the plugin shows up as a failing test (card MD).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Which device to pretend to be.
#[derive(Clone, Debug)]
pub struct DeviceSpec {
    /// The serial; also the MQTT user name.
    pub serial: String,
    /// The MQTT password.
    pub credential: String,
    /// The product type, "455".
    pub product_type: String,
}

/// The simulated device's state (card MD).
struct Sim;

/// A running fake Dyson.
pub struct MockDyson {
    /// Where it listens.
    pub addr: SocketAddr,
    /// Inspect and steer the simulation.
    pub handle: Handle,
}

/// Starts a fake Dyson listening on `listen` (port 0 picks a free one).
pub async fn start(listen: SocketAddr, spec: DeviceSpec) -> std::io::Result<MockDyson> {
    let _ = (listen, spec);
    todo!("card MD")
}

impl MockDyson {
    /// Closes every client and frees the port.
    pub async fn stop(self) {
        todo!("card MD")
    }
}

/// A handle on the simulation, cheap to clone.
#[derive(Clone)]
pub struct Handle(#[allow(dead_code)] Arc<Mutex<Sim>>); // card MD fills in `Sim`

impl Handle {
    /// The product-state fields now.
    pub fn product(&self) -> BTreeMap<String, String> {
        todo!("card MD")
    }

    /// Changes a product field and sends STATE-CHANGE to subscribers.
    pub fn set_product(&self, key: &str, value: &str) {
        let _ = (key, value);
        todo!("card MD")
    }

    /// Changes an environment field; seen on the next environment request.
    pub fn set_env(&self, key: &str, value: &str) {
        let _ = (key, value);
        todo!("card MD")
    }

    /// Every JSON message received on the command topic, in order.
    pub fn commands(&self) -> Vec<serde_json::Value> {
        todo!("card MD")
    }

    /// How many clients are connected now.
    pub fn connections(&self) -> usize {
        todo!("card MD")
    }

    /// Accept STATE-SET (PUBACK) but change nothing.
    pub fn ignore_state_set(&self, on: bool) {
        let _ = on;
        todo!("card MD")
    }

    /// Answer nothing at all, PINGREQ included.
    pub fn go_silent(&self, on: bool) {
        let _ = on;
        todo!("card MD")
    }

    /// Close every client socket now.
    pub fn drop_clients(&self) {
        todo!("card MD")
    }

    /// The MQTT protocol levels CONNECT may use; default `[3, 4]`.
    pub fn set_protocols(&self, levels: &[u8]) {
        let _ = levels;
        todo!("card MD")
    }

    /// Limit simultaneous clients; over the limit gets CONNACK 3, or with `kick_oldest` the oldest is dropped.
    pub fn set_max_clients(&self, max: Option<usize>, kick_oldest: bool) {
        let _ = (max, kick_oldest);
        todo!("card MD")
    }

    /// How long a STATE-SET takes to apply; default 200 ms.
    pub fn set_apply_delay(&self, d: Duration) {
        let _ = d;
        todo!("card MD")
    }
}
