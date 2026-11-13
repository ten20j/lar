//! Key derivation (card HK writes the bodies).

use std::fmt;

use crate::{Key32, SessionKey};

/// HKDF-SHA-512 with a 32-byte output (pyatv auth/hap_srp.py, hkdf_expand).
pub fn hkdf_sha512_32(ikm: &[u8], salt: &[u8], info: &[u8]) -> Key32 {
    // ring's `Okm::fill` fails only when the output is longer than 255 hash blocks; 32 bytes never is.
    let mut out = [0u8; 32];
    #[allow(clippy::expect_used)]
    ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA512, salt)
        .extract(ikm)
        .expand(&[info], Len32)
        .and_then(|okm| okm.fill(&mut out))
        .expect("32 bytes is a legal HKDF-SHA-512 output length");
    Key32::from_bytes(out)
}

/// Tells ring the output is 32 bytes.
struct Len32;

impl ring::hkdf::KeyType for Len32 {
    fn len(&self) -> usize {
        32
    }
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
    KeyPair {
        write: hkdf_sha512_32(shared.as_bytes(), salt.as_bytes(), write_info.as_bytes()),
        read: hkdf_sha512_32(shared.as_bytes(), salt.as_bytes(), read_info.as_bytes()),
    }
}
