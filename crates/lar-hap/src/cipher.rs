//! ChaCha20-Poly1305 and HAP's stream framing (card HK writes the bodies).

use std::fmt;

use crate::Key32;
use crate::kdf::KeyPair;

/// The length of the Poly1305 tag.
pub const TAG_LEN: usize = 16;
/// The most plain bytes in one framed block.
pub const FRAME_MAX: usize = 1024;

/// Why a sealed message could not be opened or built.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum CipherError {
    /// The tag did not match.
    #[error("authentication failed")]
    Auth,
    /// A block announced more than `FRAME_MAX` bytes.
    #[error("frame of {0} bytes is over 1,024")]
    FrameTooLong(usize),
}

/// 4 zero bytes, then the counter as 8 bytes little-endian (pyatv support/chacha20.py).
pub fn nonce(counter: u64) -> [u8; 12] {
    let _ = counter;
    todo!("card HK")
}

/// ChaCha20-Poly1305 with an explicit nonce; the result is ciphertext followed by the tag.
pub fn seal(key: &Key32, nonce: [u8; 12], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let _ = (key, nonce, aad, plain);
    todo!("card HK")
}

/// Opens what `seal` made.
pub fn open(
    key: &Key32,
    nonce: [u8; 12],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Vec<u8>, CipherError> {
    let _ = (key, nonce, aad, sealed);
    todo!("card HK")
}

/// One direction: the counter starts at 0 and goes up by 1 per sealed or successfully opened message.
pub struct CounterCipher {
    #[allow(dead_code)] // read by the bodies of card HK
    key: Key32,
    #[allow(dead_code)] // read by the bodies of card HK
    counter: u64,
}

impl fmt::Debug for CounterCipher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CounterCipher(..)")
    }
}

impl CounterCipher {
    /// A cipher whose counter is 0.
    pub fn new(key: Key32) -> Self {
        Self { key, counter: 0 }
    }

    /// The nonce counter the next message will use.
    pub fn counter(&self) -> u64 {
        todo!("card HK")
    }

    /// Seals one message and advances the counter.
    pub fn seal(&mut self, aad: &[u8], plain: &[u8]) -> Vec<u8> {
        let _ = (aad, plain);
        todo!("card HK")
    }

    /// Opens one message; the counter advances only on success.
    pub fn open(&mut self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, CipherError> {
        let _ = (aad, sealed);
        todo!("card HK")
    }
}

/// HAP's framing for a byte stream (pyatv auth/hap_session.py): blocks of at most 1,024 plain bytes,
/// each sent as its 2-byte little-endian length, then the sealed block; the length bytes are the AAD.
pub struct FramedSession {
    #[allow(dead_code)] // read by the bodies of card HK
    out: CounterCipher,
    #[allow(dead_code)] // read by the bodies of card HK
    inp: CounterCipher,
    #[allow(dead_code)] // read by the bodies of card HK
    buffer: Vec<u8>,
}

impl fmt::Debug for FramedSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FramedSession(..)")
    }
}

impl FramedSession {
    /// A session that writes with `keys.write` and reads with `keys.read`.
    pub fn new(keys: KeyPair) -> Self {
        Self {
            out: CounterCipher::new(keys.write),
            inp: CounterCipher::new(keys.read),
            buffer: Vec::new(),
        }
    }

    /// Frames and seals `plain` for the wire.
    pub fn seal(&mut self, plain: &[u8]) -> Vec<u8> {
        let _ = plain;
        todo!("card HK")
    }

    /// Adds bytes received from the wire.
    pub fn push(&mut self, wire: &[u8]) {
        let _ = wire;
        todo!("card HK")
    }

    /// The plaintext of every complete block received so far (possibly empty).
    pub fn open_available(&mut self) -> Result<Vec<u8>, CipherError> {
        todo!("card HK")
    }
}
