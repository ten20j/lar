//! Transient pair-setup, messages M1 to M4 (pyatv `protocols/airplay/auth/hap_transient.py`).
//! Sans-IO. Card SR writes the bodies.

use crate::Random;
use crate::SessionKey;
use crate::srp::{SrpClient, SrpClientProof, SrpServer};
use crate::tlv8::ErrorCode;

/// The PIN every transient pairing uses.
pub const TRANSIENT_PIN: &str = "3939";
/// The SRP user name of pair-setup.
pub const USERNAME: &str = "Pair-Setup";

/// Why a pairing exchange failed.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum PairingError {
    /// The other side sent an Error item.
    #[error("the device refused pairing: {}", .0.name())]
    Refused(ErrorCode),
    /// A message could not be read.
    #[error("bad pairing message: {0}")]
    Malformed(String),
    /// The other side's proof did not match.
    #[error("the device's proof does not match")]
    BadProof,
    /// A step was called at the wrong time.
    #[error("pairing step out of order")]
    OutOfOrder,
}

/// Client side. The caller POSTs each message to /pair-setup. Send, so it can move into spawn_blocking.
#[derive(Debug, Default)]
pub struct TransientClient {
    #[allow(dead_code)] // read by the bodies of card SR
    step: u8,
    #[allow(dead_code)] // read by the bodies of card SR
    client: Option<SrpClient>,
    #[allow(dead_code)] // read by the bodies of card SR
    proof: Option<SrpClientProof>,
}

impl TransientClient {
    /// A client that has sent nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// M1: Method 0, State 1, Flags 0x10, in pyatv's order.
    pub fn m1(&mut self) -> Vec<u8> {
        todo!("card SR")
    }

    /// Reads M2 (salt, B; or an Error item) and returns M3 (State 3, A, M1 proof). Heavy.
    pub fn m3(&mut self, m2: &[u8], rng: &dyn Random) -> Result<Vec<u8>, PairingError> {
        let _ = (m2, rng);
        todo!("card SR")
    }

    /// Reads M4 (the proof M2, or an Error item) and returns K.
    pub fn finish(&mut self, m4: &[u8]) -> Result<SessionKey, PairingError> {
        let _ = m4;
        todo!("card SR")
    }
}

/// Device side: for mock-airplay now, and the HomeKit accessory in Phase 7.
#[derive(Debug)]
pub struct TransientServer {
    #[allow(dead_code)] // read by the bodies of card SR
    pin: String,
    #[allow(dead_code)] // read by the bodies of card SR
    server: Option<SrpServer>,
}

impl TransientServer {
    /// A server that accepts this PIN.
    pub fn new(pin: &str) -> Self {
        Self {
            pin: pin.to_string(),
            server: None,
        }
    }

    /// Reads M1 and returns M2. Heavy.
    pub fn m2(&mut self, m1: &[u8], rng: &dyn Random) -> Result<Vec<u8>, PairingError> {
        let _ = (m1, rng);
        todo!("card SR")
    }

    /// Reads M3 and returns M4, plus K when the client's proof matched (otherwise M4 carries Error 0x02).
    pub fn m4(&mut self, m3: &[u8]) -> (Vec<u8>, Option<SessionKey>) {
        let _ = m3;
        todo!("card SR")
    }
}
