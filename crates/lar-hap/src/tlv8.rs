//! TLV8, the tag-length-value encoding of the HomeKit Accessory Protocol specification
//! (chapter "TLV8"; pyatv `auth/hap_tlv8.py`).
//!
//! Each item is a tag byte, a length byte and up to 255 value bytes. A longer value is split into
//! consecutive items with the same tag.

use std::fmt;

/// The tags of the pairing messages (HAP spec, "Pair Setup").
pub mod tag {
    /// Pairing method.
    pub const METHOD: u8 = 0x00;
    /// Pairing identifier.
    pub const IDENTIFIER: u8 = 0x01;
    /// SRP salt.
    pub const SALT: u8 = 0x02;
    /// A public key.
    pub const PUBLIC_KEY: u8 = 0x03;
    /// An SRP proof.
    pub const PROOF: u8 = 0x04;
    /// An encrypted sub-message.
    pub const ENCRYPTED_DATA: u8 = 0x05;
    /// The step of the exchange.
    pub const STATE: u8 = 0x06;
    /// An error code.
    pub const ERROR: u8 = 0x07;
    /// Seconds to wait before retrying.
    pub const RETRY_DELAY: u8 = 0x08;
    /// A signature.
    pub const SIGNATURE: u8 = 0x0A;
    /// Pairing flags.
    pub const FLAGS: u8 = 0x13;
}

/// The "transient" pairing flag: pair now, keep nothing.
pub const FLAG_TRANSIENT: u8 = 0x10;

/// The codes of an Error item (HAP spec, table "Error Codes").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    /// Code 1.
    Unknown,
    /// Code 2: the proof or PIN was wrong.
    Authentication,
    /// Code 3: too many attempts; wait.
    Backoff,
    /// Code 4: the device can't hold more pairings.
    MaxPeers,
    /// Code 5: too many failed attempts.
    MaxTries,
    /// Code 6: pairing isn't available.
    Unavailable,
    /// Code 7: the device is busy pairing with someone else.
    Busy,
    /// Any other code.
    Other(u8),
}

impl ErrorCode {
    /// Maps the code byte of an Error item.
    pub fn from_byte(b: u8) -> Self {
        match b {
            1 => Self::Unknown,
            2 => Self::Authentication,
            3 => Self::Backoff,
            4 => Self::MaxPeers,
            5 => Self::MaxTries,
            6 => Self::Unavailable,
            7 => Self::Busy,
            other => Self::Other(other),
        }
    }

    /// A short lowercase name for messages.
    pub fn name(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Authentication => "authentication",
            Self::Backoff => "backoff",
            Self::MaxPeers => "max peers",
            Self::MaxTries => "max tries",
            Self::Unavailable => "unavailable",
            Self::Busy => "busy",
            Self::Other(_) => "other",
        }
    }
}

/// Ordered items; Debug shows tags and lengths only, never values.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Tlv8 {
    items: Vec<(u8, Vec<u8>)>,
}

impl Tlv8 {
    /// An empty message.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends an item.
    pub fn with(mut self, tag: u8, value: impl Into<Vec<u8>>) -> Self {
        self.items.push((tag, value.into()));
        self
    }

    /// The first item with this tag.
    pub fn get(&self, tag: u8) -> Option<&[u8]> {
        self.items
            .iter()
            .find(|(t, _)| *t == tag)
            .map(|(_, v)| v.as_slice())
    }

    /// The State item's first byte.
    pub fn state(&self) -> Option<u8> {
        self.get(tag::STATE).and_then(|v| v.first().copied())
    }

    /// The Error item, if there is one.
    pub fn error(&self) -> Option<ErrorCode> {
        self.get(tag::ERROR)
            .and_then(|v| v.first().copied())
            .map(ErrorCode::from_byte)
    }

    /// Values over 255 bytes become consecutive items of the same tag (255, 255, …, rest).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (tag, value) in &self.items {
            if value.is_empty() {
                out.extend([*tag, 0]);
                continue;
            }
            for chunk in value.chunks(255) {
                out.push(*tag);
                // A chunk is at most 255 bytes, so the length fits a byte.
                out.push(chunk.len() as u8);
                out.extend_from_slice(chunk);
            }
        }
        out
    }

    /// Joins consecutive items of the same tag back into one value.
    pub fn decode(bytes: &[u8]) -> Result<Tlv8, TlvError> {
        let mut items: Vec<(u8, Vec<u8>)> = Vec::new();
        let mut rest = bytes;
        while let Some((&tag, after_tag)) = rest.split_first() {
            let Some((&len, after_len)) = after_tag.split_first() else {
                return Err(TlvError::Short { tag });
            };
            let len = usize::from(len);
            if after_len.len() < len {
                return Err(TlvError::Short { tag });
            }
            let (value, tail) = after_len.split_at(len);
            match items.last_mut() {
                Some((last_tag, last_value)) if *last_tag == tag => {
                    last_value.extend_from_slice(value)
                }
                _ => items.push((tag, value.to_vec())),
            }
            rest = tail;
        }
        Ok(Tlv8 { items })
    }
}

impl fmt::Debug for Tlv8 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut list = f.debug_list();
        for (tag, value) in &self.items {
            list.entry(&format_args!("{tag:#04x}:{}B", value.len()));
        }
        list.finish()
    }
}

/// Why a TLV8 message could not be read.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum TlvError {
    /// An item's header or value runs past the end of the message.
    #[error("TLV item {tag:#04x} is cut short")]
    Short {
        /// The tag of the item that was cut off.
        tag: u8,
    },
}
