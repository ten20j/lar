//! A small MQTT client for Lar (Phase 2 plan D15): MQTT 3.1 and 3.1.1, QoS 0 and 1, plain TCP.
//!
//! Dyson heaters speak MQTT 3.1, which `rumqttc` does not, and they need only a tiny subset
//! of the protocol: connect, subscribe, publish and ping.

use std::fmt;
use std::time::Duration;

use ring::rand::SecureRandom;

pub mod packet;

mod client;

pub use client::{Client, Events, connect};

/// MQTT 3.1 ("MQIsdp", level 3) or 3.1.1 ("MQTT", level 4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Protocol {
    /// MQTT 3.1, which Dysons accept (libdyson uses it).
    #[default]
    V31,
    /// MQTT 3.1.1.
    V311,
}

impl Protocol {
    /// The protocol name in the CONNECT packet.
    pub fn name(self) -> &'static str {
        match self {
            Protocol::V31 => "MQIsdp",
            Protocol::V311 => "MQTT",
        }
    }

    /// The protocol level byte in the CONNECT packet.
    pub fn level(self) -> u8 {
        match self {
            Protocol::V31 => 3,
            Protocol::V311 => 4,
        }
    }
}

/// QoS 2 is not supported anywhere in Lar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum QoS {
    /// Fire and forget.
    AtMostOnce,
    /// Acknowledged with a PUBACK.
    AtLeastOnce,
}

/// An MQTT password. `Debug` prints `Password(<redacted>)`.
#[derive(Clone, PartialEq, Eq)]
pub struct Password(String);

impl Password {
    /// Wraps a password.
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    /// The password itself; only the CONNECT packet should need it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(<redacted>)")
    }
}

/// How to reach a broker.
#[derive(Clone, Debug)]
pub struct ConnectOptions {
    /// The broker's host name or IP address.
    pub host: String,
    /// The broker's TCP port.
    pub port: u16,
    /// The client id; MQTT 3.1 allows at most 23 characters.
    pub client_id: String,
    /// The user name, if any.
    pub username: Option<String>,
    /// The password, if any.
    pub password: Option<Password>,
    /// The protocol version to speak.
    pub protocol: Protocol,
    /// A PINGREQ goes out after this long without sending (default 60 s).
    pub keep_alive: Duration,
    /// TCP connect plus CONNACK (default 10 s).
    pub connect_timeout: Duration,
    /// PUBACK, SUBACK, UNSUBACK, PINGRESP, and each socket write (default 5 s).
    pub ack_timeout: Duration,
    /// A bigger incoming packet kills the connection (default 256 KiB).
    pub max_packet: usize,
}

impl ConnectOptions {
    /// Options with the default timeouts, MQTT 3.1 and no credentials.
    pub fn new(host: impl Into<String>, port: u16, client_id: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            port,
            client_id: client_id.into(),
            username: None,
            password: None,
            protocol: Protocol::default(),
            keep_alive: Duration::from_secs(60),
            connect_timeout: Duration::from_secs(10),
            ack_timeout: Duration::from_secs(5),
            max_packet: 256 * 1024,
        }
    }
}

/// One message from the broker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// The topic it was published to.
    pub topic: String,
    /// The payload bytes.
    pub payload: Vec<u8>,
    /// The QoS it arrived with.
    pub qos: QoS,
    /// Whether the broker flagged it as retained.
    pub retain: bool,
}

/// The CONNACK return code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectReturnCode {
    /// Connection accepted.
    Accepted,
    /// The broker doesn't speak this protocol version.
    UnacceptableProtocol,
    /// The client id was rejected.
    IdentifierRejected,
    /// The broker is unavailable.
    ServerUnavailable,
    /// The user name or password is wrong.
    BadCredentials,
    /// Not authorized.
    NotAuthorized,
    /// Any other code.
    Other(u8),
}

impl ConnectReturnCode {
    /// Decodes the byte: 0 to 5 are named, the rest are `Other`.
    pub fn from_byte(b: u8) -> Self {
        match b {
            0 => Self::Accepted,
            1 => Self::UnacceptableProtocol,
            2 => Self::IdentifierRejected,
            3 => Self::ServerUnavailable,
            4 => Self::BadCredentials,
            5 => Self::NotAuthorized,
            other => Self::Other(other),
        }
    }

    /// The wire byte.
    pub fn to_byte(self) -> u8 {
        match self {
            Self::Accepted => 0,
            Self::UnacceptableProtocol => 1,
            Self::IdentifierRejected => 2,
            Self::ServerUnavailable => 3,
            Self::BadCredentials => 4,
            Self::NotAuthorized => 5,
            Self::Other(b) => b,
        }
    }
}

/// Why an MQTT operation failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MqttError {
    /// A socket error.
    #[error("connection failed: {0}")]
    Io(String),
    /// "CONNACK", "PUBACK", "SUBACK", "UNSUBACK", "PINGRESP" or "write".
    #[error("timed out waiting for {0}")]
    Timeout(&'static str),
    /// The broker answered CONNECT with a non-zero code.
    #[error("the broker refused the connection: {0:?}")]
    Refused(ConnectReturnCode),
    /// The broker sent something invalid, or we were asked to send something invalid.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The connection is gone.
    #[error("connection closed")]
    Closed,
}

/// `prefix` (cut to 15 characters) plus random lowercase hex from `ring::rand::SystemRandom`,
/// 23 characters in all, which is MQTT 3.1's limit.
pub fn random_client_id(prefix: &str) -> String {
    const TOTAL: usize = 23;
    let mut id: String = prefix.chars().take(15).collect();
    let need = TOTAL - id.chars().count();
    let mut bytes = [0u8; TOTAL];
    // A failing system RNG is not recoverable here; zeros still give a valid (if repeated) id.
    let _ = ring::rand::SystemRandom::new().fill(&mut bytes);
    for b in bytes.iter().take(need) {
        id.push(char::from_digit(u32::from(b & 0x0f), 16).unwrap_or('0'));
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_id_is_23_chars_with_prefix_and_hex() {
        let a = random_client_id("lar-");
        let b = random_client_id("lar-");
        assert_eq!(a.len(), 23);
        assert!(a.starts_with("lar-"));
        assert!(
            a[4..]
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
        );
        assert_ne!(a, b);
    }

    #[test]
    fn long_prefix_is_cut_to_15() {
        let id = random_client_id("abcdefghijklmnopqrst");
        assert_eq!(id.len(), 23);
        assert!(id.starts_with("abcdefghijklmno"));
        assert!(!id.starts_with("abcdefghijklmnop"));
    }

    #[test]
    fn protocol_names_and_levels() {
        assert_eq!(Protocol::V31.name(), "MQIsdp");
        assert_eq!(Protocol::V31.level(), 3);
        assert_eq!(Protocol::V311.name(), "MQTT");
        assert_eq!(Protocol::V311.level(), 4);
        assert_eq!(Protocol::default(), Protocol::V31);
    }

    #[test]
    fn return_codes_round_trip() {
        for b in [0u8, 1, 2, 3, 4, 5, 9] {
            assert_eq!(ConnectReturnCode::from_byte(b).to_byte(), b);
        }
        assert_eq!(ConnectReturnCode::from_byte(9), ConnectReturnCode::Other(9));
        assert_eq!(
            ConnectReturnCode::from_byte(4),
            ConnectReturnCode::BadCredentials
        );
    }

    #[test]
    fn password_debug_is_redacted() {
        let p = Password::new("hunter2");
        assert_eq!(format!("{p:?}"), "Password(<redacted>)");
        let mut o = ConnectOptions::new("h", 1883, "c");
        o.password = Some(p);
        assert!(!format!("{o:?}").contains("hunter2"));
    }

    #[test]
    fn option_defaults() {
        let o = ConnectOptions::new("h", 1883, "c");
        assert_eq!(o.keep_alive, Duration::from_secs(60));
        assert_eq!(o.connect_timeout, Duration::from_secs(10));
        assert_eq!(o.ack_timeout, Duration::from_secs(5));
        assert_eq!(o.max_packet, 256 * 1024);
    }
}
