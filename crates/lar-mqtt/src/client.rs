//! The MQTT client: one connection, driven by a spawned task (card MQ2 fills in the bodies).

use crate::{ConnectOptions, Message, MqttError, QoS};

/// Connects, sends CONNECT (clean session), waits for CONNACK, then spawns the connection's driver task.
pub async fn connect(opts: ConnectOptions) -> Result<(Client, Events), MqttError> {
    let _ = opts;
    todo!("card MQ2")
}

/// Cheap to clone. Every method fails with `Closed` once the connection is gone.
#[derive(Clone)]
pub struct Client {
    _private: (),
}

impl Client {
    /// Subscribes and waits for SUBACK; `None` means the broker refused.
    pub async fn subscribe(&self, topic: &str, qos: QoS) -> Result<Option<QoS>, MqttError> {
        let _ = (topic, qos);
        todo!("card MQ2")
    }

    /// Publishes; QoS 1 waits for PUBACK.
    pub async fn publish(
        &self,
        topic: &str,
        payload: Vec<u8>,
        qos: QoS,
        retain: bool,
    ) -> Result<(), MqttError> {
        let _ = (topic, payload, qos, retain);
        todo!("card MQ2")
    }

    /// Sends DISCONNECT and closes; never fails.
    pub async fn disconnect(&self) {
        todo!("card MQ2")
    }

    /// Whether the connection has ended.
    pub fn is_closed(&self) -> bool {
        todo!("card MQ2")
    }
}

/// Incoming messages. Yields the error that ended the connection once, then `Closed` forever.
pub struct Events {
    _private: (),
}

impl Events {
    /// The next message, or the error that ended the connection.
    pub async fn recv(&mut self) -> Result<Message, MqttError> {
        todo!("card MQ2")
    }
}
