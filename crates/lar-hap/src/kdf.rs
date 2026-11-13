//! Key derivation (card HK writes the bodies).

use std::fmt;

use crate::{Key32, SessionKey};

/// HKDF-SHA-512 with a 32-byte output (pyatv auth/hap_srp.py, hkdf_expand).
pub fn hkdf_sha512_32(ikm: &[u8], salt: &[u8], info: &[u8]) -> Key32 {
    let _ = (ikm, salt, info);
    todo!("card HK")
}

/// The two keys of one connection, from this side's point of view. Debug redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct KeyPair {
    /// Encrypts what this side sends.
    pub write: Key32,
    /// Decrypts what this side receives.
    pub read: Key32,
}

impl fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyPair(..)")
    }
}

/// Derives both keys of a connection from the shared SRP key.
pub fn derive_pair(shared: &SessionKey, salt: &str, write_info: &str, read_info: &str) -> KeyPair {
    let _ = (shared, salt, write_info, read_info);
    todo!("card HK")
}
