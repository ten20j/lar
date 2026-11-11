//! The Deco's request encryption and signing (Phase 4 plan sections 2.2 and 5.6). Bodies: card CR.
//! Pure functions over bytes: no socket, no clock. Randomness comes in through [`Random`] (D56).

use std::fmt;

/// A source of random bytes (D56).
pub trait Random: Send {
    /// Fills `buf` with random bytes.
    fn fill(&mut self, buf: &mut [u8]);
}

/// `ring::rand::SystemRandom`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemRandom;

impl Random for SystemRandom {
    fn fill(&mut self, _buf: &mut [u8]) {
        todo!("card CR")
    }
}

/// Repeats a fixed byte sequence; for tests.
#[derive(Clone, Debug)]
#[allow(dead_code)] // the fields are read once card CR fills in `fill`
pub struct FixedRandom {
    bytes: Vec<u8>,
    pos: usize,
}

impl FixedRandom {
    /// A stream that repeats `bytes` forever.
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes, pos: 0 }
    }
}

impl Random for FixedRandom {
    fn fill(&mut self, _buf: &mut [u8]) {
        todo!("card CR")
    }
}

/// Why a crypto step failed.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CryptoError {
    /// The hex `[n, e]` did not make a usable key.
    #[error("bad RSA key: {0}")]
    Key(String),
    /// The text was not valid base64.
    #[error("bad base64")]
    Base64,
    /// AES decryption or unpadding failed.
    #[error("decryption failed")]
    Decrypt,
}

/// An RSA public key from the Deco's hex `[n, e]`.
#[allow(dead_code)] // `key` is read once card CR fills in `encrypt_hex`
pub struct RsaKey {
    key: rsa::PublicKey,
    len: usize,
}

impl fmt::Debug for RsaKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RsaKey({} bytes)", self.len)
    }
}

impl RsaKey {
    /// Reads the key from the hex strings the Deco sends.
    pub fn from_hex(_n: &str, _e: &str) -> Result<RsaKey, CryptoError> {
        todo!("card CR")
    }

    /// The key's length in bytes: 128 or 64 for Jim's Deco.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the key has no bytes (never true for a key that parsed).
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The plan's section 2.2 chunked PKCS#1 v1.5 encryption, as concatenated lowercase hex.
    pub fn encrypt_hex(&self, _plain: &[u8], _rng: &mut dyn Random) -> Result<String, CryptoError> {
        todo!("card CR")
    }
}

/// The session's AES key and IV: 16 ASCII digits each.
pub struct AesKeys {
    key: String,
    iv: String,
}

impl fmt::Debug for AesKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AesKeys(<redacted>)")
    }
}

impl AesKeys {
    /// Two random numbers, each in 10^15..10^16, so each is 16 digits with no leading zero.
    pub fn generate(_rng: &mut dyn Random) -> AesKeys {
        todo!("card CR")
    }

    /// Builds keys from 16-digit strings.
    pub fn from_digits(_key: &str, _iv: &str) -> Result<AesKeys, CryptoError> {
        todo!("card CR")
    }

    /// The key as 16 ASCII digits.
    pub fn key_digits(&self) -> &str {
        &self.key
    }

    /// The IV as 16 ASCII digits.
    pub fn iv_digits(&self) -> &str {
        &self.iv
    }

    /// AES-128-CBC with PKCS#7 padding, as base64.
    pub fn encrypt_b64(&self, _plain: &[u8]) -> String {
        todo!("card CR")
    }

    /// Reverses [`AesKeys::encrypt_b64`].
    pub fn decrypt_b64(&self, _b64: &str) -> Result<Vec<u8>, CryptoError> {
        todo!("card CR")
    }
}

/// Lowercase hex MD5.
pub fn md5_hex(_data: &[u8]) -> String {
    todo!("card CR")
}

/// Standard alphabet, with padding.
pub fn b64_encode(_data: &[u8]) -> String {
    todo!("card CR")
}

/// Standard alphabet; ignores no characters.
pub fn b64_decode(_s: &str) -> Result<Vec<u8>, CryptoError> {
    todo!("card CR")
}

/// Python's `urllib.parse.quote_plus`: keep `A-Za-z0-9_.-~`, space to `+`, everything else `%XX` (upper hex).
pub fn quote_plus(_s: &str) -> String {
    todo!("card CR")
}

/// `k=<key>&i=<iv>&h=<h>&s=<seq + data_len>`.
pub fn sign_text(_keys: &AesKeys, _h: &str, _seq: u64, _data_len: usize) -> String {
    todo!("card CR")
}
