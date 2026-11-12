//! S2 sessions: SPANs, nonces and encapsulation for each node (D64, card S2).

#![allow(unused_variables)] // bodies are `todo!()` until card S2

use std::fmt;
use std::sync::Arc;

use super::crypto::DerivedKeys;
use super::{Keys, Random, Redacted, SecurityClass};
use crate::{HomeId, NodeId};

/// Which key a node's S2 frames use right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRef {
    /// One of the three network keys.
    Class(SecurityClass),
    /// The temporary key of a pairing in progress.
    Temp,
}

/// What [`S2::receive`] decided. `Debug` shows lengths, not bytes (nonces and plain text are secret).
#[derive(PartialEq)]
pub enum Outcome {
    /// Decrypted: the inner command and the key that worked.
    Decrypted {
        /// The key that worked.
        key: KeyRef,
        /// The inner command.
        plain: Vec<u8>,
    },
    /// Send this back (a Nonce Report); nothing else happens.
    Reply(Vec<u8>),
    /// A Nonce Report made a SPAN for a frame Lar was holding or had sent: send this.
    Resend(Vec<u8>),
    /// A Nonce Report made a SPAN; nothing was waiting.
    SpanReady,
    /// An S2 command that is never encrypted (KEX Get/Report/Set/Fail, Public Key Report): pass it on.
    NotEncrypted(Vec<u8>),
    /// A duplicate, an unknown critical extension, or a frame too short to read.
    Ignored(&'static str),
    /// Could not decrypt; `reply`, if any, resyncs the node (a Nonce Report with SOS).
    Failed {
        /// Why, for the log.
        reason: String,
        /// A Nonce Report to send to the node.
        reply: Option<Vec<u8>>,
    },
}

impl fmt::Debug for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Outcome::Decrypted { key, plain } => f
                .debug_struct("Decrypted")
                .field("key", key)
                .field("plain", &Redacted(plain.len()))
                .finish(),
            Outcome::Reply(b) => f.debug_tuple("Reply").field(&Redacted(b.len())).finish(),
            Outcome::Resend(b) => f.debug_tuple("Resend").field(&Redacted(b.len())).finish(),
            Outcome::SpanReady => f.write_str("SpanReady"),
            Outcome::NotEncrypted(b) => f
                .debug_tuple("NotEncrypted")
                .field(&Redacted(b.len()))
                .finish(),
            Outcome::Ignored(why) => f.debug_tuple("Ignored").field(why).finish(),
            Outcome::Failed { reason, reply } => f
                .debug_struct("Failed")
                .field("reason", reason)
                .field("reply", &reply.as_ref().map(|r| Redacted(r.len())))
                .finish(),
        }
    }
}

/// What [`S2::encapsulate`] made.
#[derive(Debug, PartialEq)]
pub enum Encapsulated {
    /// An encrypted frame, ready to send.
    Frame(Vec<u8>),
    /// No SPAN yet: send this Nonce Get; the frame waits inside.
    NeedNonce(Vec<u8>),
}

/// All S2 state of one node (Lar's controller, or a `SimNode` playing a sensor).
pub struct S2 {
    #[allow(dead_code)] // the fields are read once card S2 fills the bodies
    own: NodeId,
    #[allow(dead_code)]
    home: HomeId,
    #[allow(dead_code)]
    keys: Keys,
    #[allow(dead_code)]
    rng: Arc<dyn Random>,
    #[allow(dead_code)]
    temp: Vec<(NodeId, DerivedKeys)>,
}

impl S2 {
    /// A fresh S2 layer with no sessions.
    pub fn new(own: NodeId, home: HomeId, keys: &Keys, rng: Arc<dyn Random>) -> Self {
        todo!("card S2")
    }

    /// D63: a known class; plain reports from this node are dropped from now on.
    pub fn set_class(&mut self, node: NodeId, class: SecurityClass) {
        todo!("card S2")
    }

    /// The class set with [`S2::set_class`], if any.
    pub fn class_of(&self, node: NodeId) -> Option<SecurityClass> {
        todo!("card S2")
    }

    /// During pairing: use this key with `node` from now on. Forgets the node's SPAN.
    pub fn use_key(&mut self, node: NodeId, key: KeyRef) {
        todo!("card S2")
    }

    /// Sets or clears the temporary keys of a pairing.
    pub fn set_temp_keys(&mut self, node: NodeId, keys: Option<DerivedKeys>) {
        todo!("card S2")
    }

    /// Handles one Security 2 command (CC 0x9F) from `from`.
    pub fn receive(&mut self, from: NodeId, frame: &[u8]) -> Outcome {
        todo!("card S2")
    }

    /// Encrypts `plain` for `to` with its current key.
    pub fn encapsulate(&mut self, to: NodeId, plain: &[u8]) -> Result<Encapsulated, S2Error> {
        todo!("card S2")
    }
}

/// Why a frame could not be encrypted.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum S2Error {
    /// Lar has no key for this node.
    #[error("no key for node {0}")]
    NoKey(NodeId),
    /// The payload does not fit in one frame.
    #[error("payload too long")]
    TooLong,
}
