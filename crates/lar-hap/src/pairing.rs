//! Transient pair-setup, messages M1 to M4 (pyatv `protocols/airplay/auth/hap_transient.py`).
//! Sans-IO.

use crate::Random;
use crate::SessionKey;
use crate::srp::{SrpClient, SrpClientProof, SrpError, SrpServer};
use crate::tlv8::{ErrorCode, FLAG_TRANSIENT, Tlv8, tag};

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

/// Reads one message: bad TLV8 is `Malformed`, an Error item is `Refused`, and a State other than
/// `want` is `OutOfOrder`. The Error check comes first because a refusal carries the same State.
fn read_message(bytes: &[u8], want: u8) -> Result<Tlv8, PairingError> {
    let tlv = Tlv8::decode(bytes).map_err(|e| PairingError::Malformed(e.to_string()))?;
    if let Some(code) = tlv.error() {
        return Err(PairingError::Refused(code));
    }
    if tlv.state() != Some(want) {
        return Err(PairingError::OutOfOrder);
    }
    Ok(tlv)
}

/// A required item, or `Malformed` naming it.
fn require<'a>(tlv: &'a Tlv8, which: u8, name: &str) -> Result<&'a [u8], PairingError> {
    tlv.get(which)
        .ok_or_else(|| PairingError::Malformed(format!("the {name} is missing")))
}

fn srp_failure(e: SrpError) -> PairingError {
    match e {
        SrpError::BadProof => PairingError::BadProof,
        other => PairingError::Malformed(other.to_string()),
    }
}

/// Client side. The caller POSTs each message to /pair-setup. Send, so it can move into spawn_blocking.
#[derive(Debug, Default)]
pub struct TransientClient {
    /// 0 = new, 1 = M1 made, 2 = M3 made.
    step: u8,
    client: Option<SrpClient>,
    proof: Option<SrpClientProof>,
}

impl TransientClient {
    /// A client that has sent nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// M1: Method 0, State 1, Flags 0x10, in pyatv's order.
    pub fn m1(&mut self) -> Vec<u8> {
        self.step = 1;
        self.client = None;
        self.proof = None;
        Tlv8::new()
            .with(tag::METHOD, [0u8])
            .with(tag::STATE, [1u8])
            .with(tag::FLAGS, [FLAG_TRANSIENT])
            .encode()
    }

    /// Reads M2 (salt, B; or an Error item) and returns M3 (State 3, A, M1 proof). Heavy.
    pub fn m3(&mut self, m2: &[u8], rng: &dyn Random) -> Result<Vec<u8>, PairingError> {
        if self.step != 1 {
            return Err(PairingError::OutOfOrder);
        }
        let tlv = read_message(m2, 2)?;
        let salt = require(&tlv, tag::SALT, "salt")?;
        let server_public = require(&tlv, tag::PUBLIC_KEY, "public key")?;
        let client = SrpClient::new(rng);
        let proof = client
            .process(
                USERNAME.as_bytes(),
                TRANSIENT_PIN.as_bytes(),
                salt,
                server_public,
            )
            .map_err(srp_failure)?;
        let m3 = Tlv8::new()
            .with(tag::STATE, [3u8])
            .with(tag::PUBLIC_KEY, client.public())
            .with(tag::PROOF, proof.m1())
            .encode();
        self.client = Some(client);
        self.proof = Some(proof);
        self.step = 2;
        Ok(m3)
    }

    /// Reads M4 (the proof M2, or an Error item) and returns K.
    pub fn finish(&mut self, m4: &[u8]) -> Result<SessionKey, PairingError> {
        if self.step != 2 {
            return Err(PairingError::OutOfOrder);
        }
        let tlv = read_message(m4, 4)?;
        let m2 = require(&tlv, tag::PROOF, "proof")?;
        let proof = self.proof.take().ok_or(PairingError::OutOfOrder)?;
        self.step = 0;
        proof.verify_server(m2).map_err(srp_failure)
    }
}

/// Device side: for mock-airplay now, and the HomeKit accessory in Phase 7.
#[derive(Debug)]
pub struct TransientServer {
    pin: String,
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
        read_message(m1, 1)?;
        let server = SrpServer::new(rng, USERNAME.as_bytes(), self.pin.as_bytes());
        let m2 = Tlv8::new()
            .with(tag::STATE, [2u8])
            .with(tag::SALT, server.salt())
            .with(tag::PUBLIC_KEY, server.public())
            .encode();
        self.server = Some(server);
        Ok(m2)
    }

    /// Reads M3 and returns M4, plus K when the client's proof matched (otherwise M4 carries Error 0x02).
    pub fn m4(&mut self, m3: &[u8]) -> (Vec<u8>, Option<SessionKey>) {
        let refuse = |code: u8| {
            Tlv8::new()
                .with(tag::STATE, [4u8])
                .with(tag::ERROR, [code])
                .encode()
        };
        // One attempt per M2: the server is spent whether or not the proof matches.
        let Some(server) = self.server.take() else {
            return (refuse(0x01), None);
        };
        let Ok(tlv) = read_message(m3, 3) else {
            return (refuse(0x01), None);
        };
        let (Some(a), Some(m1)) = (tlv.get(tag::PUBLIC_KEY), tlv.get(tag::PROOF)) else {
            return (refuse(0x01), None);
        };
        match server.verify_client(a, m1) {
            Ok((key, m2)) => {
                let m4 = Tlv8::new()
                    .with(tag::STATE, [4u8])
                    .with(tag::PROOF, m2)
                    .encode();
                (m4, Some(key))
            }
            Err(_) => (refuse(0x02), None),
        }
    }
}
