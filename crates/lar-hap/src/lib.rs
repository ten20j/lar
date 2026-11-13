//! HomeKit Accessory Protocol (HAP) building blocks, shared by the AirPlay sender (Phase 6) and the
//! HomeKit accessory (Phase 7): TLV8, HKDF, ChaCha20-Poly1305 framing, SRP-6a and transient pairing.
//!
//! Everything here is sans-IO. Secrets live in types with a redacting `Debug`.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

pub mod cipher;
pub mod kdf;
pub mod pairing;
pub mod srp;
pub mod tlv8;

/// Random bytes: `SystemRandom` in production, `FixedRandom` in tests.
pub trait Random: Send + Sync {
    /// Overwrites `buf` with random bytes.
    fn fill(&self, buf: &mut [u8]);
}

/// `ring::rand::SystemRandom`. Its fill fails only when the OS has no random source.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemRandom;

impl Random for SystemRandom {
    fn fill(&self, buf: &mut [u8]) {
        use ring::rand::SecureRandom;
        // Without an OS random source nothing secure can happen, so stopping is the only safe choice.
        #[allow(clippy::expect_used)]
        ring::rand::SystemRandom::new()
            .fill(buf)
            .expect("the operating system has no random source");
    }
}

/// Byte n of the whole stream, across calls, is (seed + n) as u8. Tests only.
#[doc(hidden)]
pub struct FixedRandom {
    seed: u8,
    position: AtomicU64,
}

impl FixedRandom {
    /// A stream that starts at `seed` and counts up, wrapping at 256.
    pub fn new(seed: u8) -> Self {
        Self {
            seed,
            position: AtomicU64::new(0),
        }
    }
}

impl Random for FixedRandom {
    fn fill(&self, buf: &mut [u8]) {
        let start = self.position.fetch_add(buf.len() as u64, Ordering::SeqCst);
        for (i, byte) in buf.iter_mut().enumerate() {
            // Truncation to a byte is the point: the stream wraps at 256.
            *byte = self.seed.wrapping_add((start + i as u64) as u8);
        }
    }
}

/// The SRP session key K (64 bytes). Debug prints "SessionKey(..)".
#[derive(Clone, PartialEq, Eq)]
pub struct SessionKey(Vec<u8>);

impl SessionKey {
    /// Wraps the bytes of K.
    pub fn from_bytes(b: Vec<u8>) -> Self {
        Self(b)
    }

    /// The bytes of K.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for SessionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionKey(..)")
    }
}

/// A 32-byte symmetric key. Debug prints "Key32(..)".
#[derive(Clone, PartialEq, Eq)]
pub struct Key32([u8; 32]);

impl Key32 {
    /// Wraps 32 key bytes.
    pub fn from_bytes(b: [u8; 32]) -> Self {
        Self(b)
    }

    /// The key bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for Key32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key32(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_random_counts_on_across_calls() {
        let rng = FixedRandom::new(5);
        let mut a = [0u8; 3];
        rng.fill(&mut a);
        assert_eq!(a, [5, 6, 7]);
        let mut b = [0u8; 2];
        rng.fill(&mut b);
        assert_eq!(b, [8, 9]);
    }

    #[test]
    fn fixed_random_wraps_at_256() {
        let rng = FixedRandom::new(254);
        let mut a = [0u8; 4];
        rng.fill(&mut a);
        assert_eq!(a, [254, 255, 0, 1]);
    }

    #[test]
    fn system_random_fills() {
        let mut a = [0u8; 32];
        SystemRandom.fill(&mut a);
        assert_ne!(a, [0u8; 32]);
    }

    #[test]
    fn secrets_do_not_print_their_bytes() {
        let key = Key32::from_bytes([0xAB; 32]);
        assert_eq!(format!("{key:?}"), "Key32(..)");
        let session = SessionKey::from_bytes(vec![0xCD; 64]);
        assert_eq!(format!("{session:?}"), "SessionKey(..)");
        let pair = kdf::KeyPair {
            write: key.clone(),
            read: key,
        };
        let text = format!("{pair:?}");
        assert!(!text.to_lowercase().contains("ab"), "{text}");
        assert!(!text.contains("171"), "{text}");
    }

    #[test]
    fn n_3072_is_the_rfc_5054_group() {
        let n = srp::N_3072;
        assert_eq!(n.len(), 384);
        // The top bit is set: it is a full 3,072-bit number.
        assert_eq!(n[0] & 0x80, 0x80);
        // RFC 5054 appendix A, section 4: it starts FFFFFFFF FFFFFFFF C90FDAA2 ...
        assert_eq!(
            n[..12],
            [
                0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xC9, 0x0F, 0xDA, 0xA2
            ]
        );
        // ... and ends ... A93AD2CA FFFFFFFF FFFFFFFF.
        assert_eq!(
            n[372..],
            [
                0xA9, 0x3A, 0xD2, 0xCA, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF
            ]
        );
        // It is odd, as every safe prime is.
        assert_eq!(n[383] & 1, 1);
    }
}
