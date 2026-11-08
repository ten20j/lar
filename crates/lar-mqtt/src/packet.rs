//! MQTT packets: types, encoding, incremental decoding and topic filters (card MQ1 fills in the bodies).

use std::fmt;

use crate::{ConnectReturnCode, MqttError, Protocol, QoS};

/// The CONNECT packet. `Debug` is written by hand so the password prints as `<redacted>`.
#[derive(Clone, PartialEq, Eq)]
pub struct Connect {
    /// The protocol version.
    pub protocol: Protocol,
    /// The client id.
    pub client_id: String,
    /// Whether to start a clean session.
    pub clean_session: bool,
    /// The keep-alive interval in seconds.
    pub keep_alive_secs: u16,
    /// The user name, if any.
    pub username: Option<String>,
    /// The password bytes, if any.
    pub password: Option<Vec<u8>>,
}

impl fmt::Debug for Connect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connect")
            .field("protocol", &self.protocol)
            .field("client_id", &self.client_id)
            .field("clean_session", &self.clean_session)
            .field("keep_alive_secs", &self.keep_alive_secs)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// The PUBLISH packet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publish {
    /// Set on a re-delivery.
    pub dup: bool,
    /// The QoS.
    pub qos: QoS,
    /// The retain flag.
    pub retain: bool,
    /// The topic.
    pub topic: String,
    /// `Some` exactly when `qos` is `AtLeastOnce`.
    pub pkid: Option<u16>,
    /// The payload bytes.
    pub payload: Vec<u8>,
}

/// Every packet kind Lar speaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Packet {
    /// Client to broker: open the session.
    Connect(Connect),
    /// Broker to client: the answer to CONNECT.
    ConnAck {
        /// Whether the broker kept a session.
        session_present: bool,
        /// Accepted or why not.
        code: ConnectReturnCode,
    },
    /// A message, in either direction.
    Publish(Publish),
    /// Acknowledges a QoS 1 PUBLISH.
    PubAck {
        /// The acknowledged packet id.
        pkid: u16,
    },
    /// Client to broker: subscribe.
    Subscribe {
        /// The packet id.
        pkid: u16,
        /// Topic filters and requested QoS.
        topics: Vec<(String, QoS)>,
    },
    /// Broker to client: the answer to SUBSCRIBE.
    SubAck {
        /// The packet id.
        pkid: u16,
        /// The granted QoS per filter; `None` is 0x80, refused.
        granted: Vec<Option<QoS>>,
    },
    /// Client to broker: unsubscribe.
    Unsubscribe {
        /// The packet id.
        pkid: u16,
        /// Topic filters.
        topics: Vec<String>,
    },
    /// Broker to client: the answer to UNSUBSCRIBE.
    UnsubAck {
        /// The packet id.
        pkid: u16,
    },
    /// Keep-alive request.
    PingReq,
    /// Keep-alive answer.
    PingResp,
    /// Client to broker: goodbye.
    Disconnect,
}

impl Packet {
    /// Appends this packet's wire bytes to `out`.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), MqttError> {
        let _ = out;
        todo!("card MQ1")
    }
}

/// Incremental: keeps partial packets between calls.
pub struct Decoder {
    _max_packet: usize,
}

impl Decoder {
    /// A decoder that rejects any packet longer than `max_packet` bytes.
    pub fn new(max_packet: usize) -> Self {
        Self {
            _max_packet: max_packet,
        }
    }

    /// Appends `bytes` and returns every packet now complete; a partial one waits for the next call.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Packet>, MqttError> {
        let _ = bytes;
        todo!("card MQ1")
    }
}

/// MQTT topic filter matching with `+` (one level) and `#` (the rest, last level only).
pub fn topic_matches(filter: &str, topic: &str) -> bool {
    let _ = (filter, topic);
    todo!("card MQ1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_debug_hides_the_password() {
        let c = Connect {
            protocol: Protocol::V31,
            client_id: "c".into(),
            clean_session: true,
            keep_alive_secs: 60,
            username: Some("u".into()),
            password: Some(b"hunter2".to_vec()),
        };
        let text = format!("{c:?} {:?}", Packet::Connect(c.clone()));
        assert!(!text.contains("hunter2"), "{text}");
        assert!(!text.contains("104, 117"), "{text}");
        assert!(text.contains("<redacted>"));
    }
}
