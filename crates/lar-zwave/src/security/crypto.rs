//! The crypto S2 needs: CMAC, CCM, CTR_DRBG, key derivation and X25519 (D61, card CK).

#![allow(unused_variables)] // bodies are `todo!()` until card CK

use std::fmt;

use super::NetworkKey;

/// AES-128-CMAC (RFC 4493).
pub fn aes_cmac(key: &[u8; 16], data: &[u8]) -> [u8; 16] {
    todo!("card CK")
}

/// AES-128-CCM with a 13-byte nonce and an 8-byte tag: returns ciphertext || tag.
pub fn ccm_seal(key: &[u8; 16], nonce: &[u8; 13], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    todo!("card CK")
}

/// Checks the tag and returns the plain text; `None` if the tag is wrong or the input too short.
pub fn ccm_open(key: &[u8; 16], nonce: &[u8; 13], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    todo!("card CK")
}

/// NIST SP 800-90A CTR_DRBG over AES-128, without a derivation function or reseeding.
/// Redacting `Debug`.
pub struct CtrDrbg {
    #[allow(dead_code)] // read once card CK fills the bodies
    key: [u8; 16],
    #[allow(dead_code)] // read once card CK fills the bodies
    v: [u8; 16],
}

impl CtrDrbg {
    /// Starts a generator from entropy and a personalization string.
    pub fn new(entropy: &[u8; 32], personalization: &[u8; 32]) -> Self {
        todo!("card CK")
    }

    /// Fills `out` with any number of bytes, so NIST's vectors fit.
    pub fn generate(&mut self, out: &mut [u8]) {
        todo!("card CK")
    }
}

impl fmt::Debug for CtrDrbg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CtrDrbg(…)")
    }
}

/// KeyCCM, the personalization string and KeyMPAN. Redacting `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct DerivedKeys {
    /// The key for CCM encryption.
    pub ccm: [u8; 16],
    /// The personalization string for the SPAN generator.
    pub personalization: [u8; 32],
    /// The key for multicast nonces.
    pub mpan: [u8; 16],
}

impl fmt::Debug for DerivedKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DerivedKeys(…)")
    }
}

/// CKDF-NetworkKey-Expand.
pub fn network_keys(key: &NetworkKey) -> DerivedKeys {
    todo!("card CK")
}

/// CKDF-TempExtract then CKDF-TempExpand, from the ECDH secret and both public keys
/// (`including` = the controller's, `joining` = the node's; card CK confirms the order).
pub fn temp_keys(shared: &[u8; 32], including: &[u8; 32], joining: &[u8; 32]) -> DerivedKeys {
    todo!("card CK")
}

/// CKDF-MEI-Extract then CKDF-MEI-Expand.
pub fn mix_entropy(sender_ei: &[u8; 16], receiver_ei: &[u8; 16]) -> [u8; 32] {
    todo!("card CK")
}

/// A SPAN: the generator both sides use for the next nonce. Redacting `Debug`.
pub struct Span(#[allow(dead_code)] CtrDrbg); // read once card CK fills the bodies

impl Span {
    /// Starts a SPAN from the mixed entropy and the personalization string.
    pub fn new(mei: &[u8; 32], personalization: &[u8; 32]) -> Self {
        todo!("card CK")
    }

    /// The next 13-byte nonce.
    pub fn next_nonce(&mut self) -> [u8; 13] {
        todo!("card CK")
    }
}

impl fmt::Debug for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Span(…)")
    }
}

/// An X25519 key pair from `ring`, used for one pairing.
pub struct KeyPair {
    #[allow(dead_code)] // read once card CK fills the bodies
    private: ring::agreement::EphemeralPrivateKey,
    #[allow(dead_code)] // read once card CK fills the bodies
    public: [u8; 32],
}

impl KeyPair {
    /// A new random key pair.
    pub fn generate() -> Result<Self, CryptoError> {
        todo!("card CK")
    }

    /// The public key.
    pub fn public(&self) -> [u8; 32] {
        todo!("card CK")
    }

    /// The shared secret with the other side's public key. Uses up the private key.
    pub fn agree(self, peer: &[u8; 32]) -> Result<[u8; 32], CryptoError> {
        todo!("card CK")
    }
}

impl fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyPair(…)")
    }
}

/// The PIN: the first 2 bytes of a public key as one number (shown as 5 digits).
pub fn dsk_pin(public: &[u8; 32]) -> u16 {
    todo!("card CK")
}

/// The DSK: the first 16 bytes of a public key as 8 groups of 5 digits, "12345-…".
pub fn dsk_text(public: &[u8; 32]) -> String {
    todo!("card CK")
}

/// A crypto step failed.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum CryptoError {
    /// The X25519 key exchange failed.
    #[error("X25519 failed")]
    X25519,
}
