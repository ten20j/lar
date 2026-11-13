//! ChaCha20-Poly1305 and HAP's stream framing (card HK writes the bodies).

use std::fmt;

use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};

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
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&counter.to_le_bytes());
    n
}

/// ChaCha20-Poly1305 with an explicit nonce; the result is ciphertext followed by the tag.
pub fn seal(key: &Key32, nonce: [u8; 12], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let mut buf = plain.to_vec();
    // Both calls fail only for a wrong key length (it is always 32) or a message of over 2^38 bytes.
    #[allow(clippy::expect_used)]
    less_safe(key)
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut buf,
        )
        .expect("ChaCha20-Poly1305 seals any message this crate can hold");
    buf
}

/// Opens what `seal` made.
pub fn open(
    key: &Key32,
    nonce: [u8; 12],
    aad: &[u8],
    sealed: &[u8],
) -> Result<Vec<u8>, CipherError> {
    let mut buf = sealed.to_vec();
    let plain_len = less_safe(key)
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut buf,
        )
        .map_err(|_| CipherError::Auth)?
        .len();
    buf.truncate(plain_len);
    Ok(buf)
}

/// Builds ring's key object from our 32-byte key.
fn less_safe(key: &Key32) -> LessSafeKey {
    // `UnboundKey::new` fails only when the key length is wrong; `Key32` is always 32 bytes.
    #[allow(clippy::expect_used)]
    LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, key.as_bytes()).expect("a Key32 is 32 bytes"),
    )
}

/// One direction: the counter starts at 0 and goes up by 1 per sealed or successfully opened message.
pub struct CounterCipher {
    key: Key32,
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
        self.counter
    }

    /// Seals one message and advances the counter.
    pub fn seal(&mut self, aad: &[u8], plain: &[u8]) -> Vec<u8> {
        let sealed = seal(&self.key, nonce(self.counter), aad, plain);
        self.counter += 1;
        sealed
    }

    /// Opens one message; the counter advances only on success.
    pub fn open(&mut self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, CipherError> {
        let plain = open(&self.key, nonce(self.counter), aad, sealed)?;
        self.counter += 1;
        Ok(plain)
    }
}

/// HAP's framing for a byte stream (pyatv auth/hap_session.py): blocks of at most 1,024 plain bytes,
/// each sent as its 2-byte little-endian length, then the sealed block; the length bytes are the AAD.
pub struct FramedSession {
    out: CounterCipher,
    inp: CounterCipher,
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
        let mut wire = Vec::with_capacity(plain.len() + plain.len() / FRAME_MAX * 18 + 18);
        for block in plain.chunks(FRAME_MAX) {
            // A block is at most 1,024 bytes, so its length fits in two bytes.
            let len = (block.len() as u16).to_le_bytes();
            wire.extend_from_slice(&len);
            wire.extend_from_slice(&self.out.seal(&len, block));
        }
        wire
    }

    /// Adds bytes received from the wire.
    pub fn push(&mut self, wire: &[u8]) {
        self.buffer.extend_from_slice(wire);
    }

    /// The plaintext of every complete block received so far (possibly empty).
    pub fn open_available(&mut self) -> Result<Vec<u8>, CipherError> {
        let mut plain = Vec::new();
        while let Some(&head) = self.buffer.first_chunk::<2>() {
            let len = u16::from_le_bytes(head) as usize;
            // Refuse early: waiting for a block that can never be valid would only hold memory.
            if len > FRAME_MAX {
                return Err(CipherError::FrameTooLong(len));
            }
            let total = 2 + len + TAG_LEN;
            if self.buffer.len() < total {
                break;
            }
            let block = self.inp.open(&head, &self.buffer[2..total])?;
            plain.extend_from_slice(&block);
            self.buffer.drain(..total);
        }
        Ok(plain)
    }
}
