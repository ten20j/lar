//! Finding speakers: a small mDNS / DNS-SD client for `_airplay._tcp`. Card DS writes the bodies.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use crate::AirPlayError;

/// One speaker, as its DNS-SD records describe it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeakerInfo {
    /// The instance name, for example "Living Room".
    pub name: String,
    /// The SRV target, for example "Living-Room.local".
    pub host: String,
    /// Its addresses.
    pub addrs: Vec<IpAddr>,
    /// The AirPlay port.
    pub port: u16,
    /// The `deviceid` TXT entry.
    pub device_id: String,
    /// The `model` TXT entry.
    pub model: String,
    /// The `osvers` entry.
    pub os_version: Option<String>,
    /// The `srcvers` entry.
    pub source_version: Option<String>,
    /// The `features` entry as one 64-bit number.
    pub features: u64,
    /// The `flags` entry.
    pub flags: u32,
    /// The `acl` entry.
    pub acl: Option<u32>,
}

impl SpeakerInfo {
    /// Feature bit 38 or 48.
    pub fn airplay2(&self) -> bool {
        todo!("card DS")
    }

    /// Feature bit 43 or 48.
    pub fn transient_pairing(&self) -> bool {
        todo!("card DS")
    }

    /// Flags 0x8 or 0x200.
    pub fn pin_required(&self) -> bool {
        todo!("card DS")
    }

    /// Flags 0x80, or pw=true.
    pub fn password_required(&self) -> bool {
        todo!("card DS")
    }

    /// acl == 1.
    pub fn home_only(&self) -> bool {
        todo!("card DS")
    }

    /// Ok, or the first reason in D80's order, in words a user understands.
    pub fn usable(&self) -> Result<(), String> {
        todo!("card DS")
    }

    /// The model starts with "AudioAccessory".
    pub fn is_homepod(&self) -> bool {
        todo!("card DS")
    }

    /// Flags bit 17; unconfirmed until L1.
    pub fn session_active(&self) -> bool {
        todo!("card DS")
    }
}

/// "0xLOW,0xHIGH" or "0xVALUE" (pyatv utils.parse_features).
pub fn parse_features(text: &str) -> Option<u64> {
    let _ = text;
    todo!("card DS")
}

/// One PTR question, id 0, no flags.
pub fn query(service: &str) -> Vec<u8> {
    let _ = service;
    todo!("card DS")
}

/// One DNS resource record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    /// A pointer from a service to an instance.
    Ptr {
        /// The service name.
        name: String,
        /// The instance name.
        target: String,
    },
    /// Where an instance listens.
    Srv {
        /// The instance name.
        name: String,
        /// The port.
        port: u16,
        /// The host name.
        target: String,
    },
    /// Key-value text.
    Txt {
        /// The instance name.
        name: String,
        /// The entries.
        entries: Vec<(String, String)>,
    },
    /// An IPv4 address.
    A {
        /// The host name.
        name: String,
        /// The address.
        addr: Ipv4Addr,
    },
    /// An IPv6 address.
    Aaaa {
        /// The host name.
        name: String,
        /// The address.
        addr: Ipv6Addr,
    },
    /// A record type this client ignores.
    Other {
        /// The record's name.
        name: String,
        /// Its type code.
        rtype: u16,
    },
}

/// Every record in every section; name compression handled; loops and overruns are errors.
pub fn parse_message(bytes: &[u8]) -> Result<Vec<Record>, DnsError> {
    let _ = bytes;
    todo!("card DS")
}

/// Joins PTR → SRV, TXT → A by name, without regard to case.
pub fn speakers(records: &[Record]) -> Vec<SpeakerInfo> {
    let _ = records;
    todo!("card DS")
}

/// D84: three sends to 224.0.0.251:5353 from an ordinary port, answers collected for `timeout`.
pub async fn discover(timeout: Duration) -> Result<Vec<SpeakerInfo>, AirPlayError> {
    let _ = timeout;
    todo!("card DS")
}

/// The same, sent to `dest` (a fake responder on 127.0.0.1 in tests).
pub async fn discover_via(
    dest: SocketAddr,
    timeout: Duration,
) -> Result<Vec<SpeakerInfo>, AirPlayError> {
    let _ = (dest, timeout);
    todo!("card DS")
}

/// Why a DNS message could not be read.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum DnsError {
    /// The message is cut short, loops, or is otherwise invalid.
    #[error("DNS message: {0}")]
    Malformed(&'static str),
}
