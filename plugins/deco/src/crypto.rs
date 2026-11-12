//! The Deco's request encryption and signing (Phase 4 plan sections 2.2 and 5.6).
//! Pure functions over bytes: no socket, no clock. Randomness comes in through [`Random`] (D56).

use std::convert::Infallible;
use std::fmt;

use aes::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
use md5::{Digest, Md5};
use rsa::{BoxedUint, Pkcs1v15Encrypt, traits::PublicKeyParts};

/// A source of random bytes (D56).
pub trait Random: Send {
    /// Fills `buf` with random bytes.
    fn fill(&mut self, buf: &mut [u8]);
}

/// `ring::rand::SystemRandom`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemRandom;

impl Random for SystemRandom {
    fn fill(&mut self, buf: &mut [u8]) {
        use ring::rand::SecureRandom;
        // `ring` fails only if the operating system's random source is broken. Carrying on with
        // predictable bytes would be worse than stopping, so this is deliberately fatal.
        ring::rand::SystemRandom::new()
            .fill(buf)
            .expect("the operating system's random source failed");
    }
}

/// Repeats a fixed byte sequence; for tests.
#[derive(Clone, Debug)]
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
    fn fill(&mut self, buf: &mut [u8]) {
        for b in buf {
            // An empty stream would divide by zero. 0x55 is an arbitrary non-zero byte (PKCS#1
            // padding draws again for every zero byte, so a stream of zeros would never end).
            *b = if self.bytes.is_empty() {
                0x55
            } else {
                let v = self.bytes[self.pos % self.bytes.len()];
                self.pos = (self.pos + 1) % self.bytes.len();
                v
            };
        }
    }
}

/// Lets `rsa` draw bytes from a [`Random`]. `rsa` wants `rand_core` 0.10's traits.
struct RngAdapter<'a>(&'a mut dyn Random);

impl rsa::rand_core::TryRng for RngAdapter<'_> {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        let mut b = [0u8; 4];
        self.0.fill(&mut b);
        Ok(u32::from_le_bytes(b))
    }

    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        let mut b = [0u8; 8];
        self.0.fill(&mut b);
        Ok(u64::from_le_bytes(b))
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        self.0.fill(dst);
        Ok(())
    }
}

impl rsa::rand_core::TryCryptoRng for RngAdapter<'_> {}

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
    pub fn from_hex(n: &str, e: &str) -> Result<RsaKey, CryptoError> {
        let n = uint_from_hex(n, "n")?;
        let e = uint_from_hex(e, "e")?;
        // The Deco's signing key is 512 bits, below the crate's default minimum of 1024. We only
        // encrypt to it, so its weakness is the Deco's choice, not ours.
        let key = rsa::PublicKey::new_with_size_limits(n, e, 512..=8192)
            .map_err(|err| CryptoError::Key(err.to_string()))?;
        let len = key.size();
        Ok(RsaKey { key, len })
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
    pub fn encrypt_hex(&self, plain: &[u8], rng: &mut dyn Random) -> Result<String, CryptoError> {
        let chunk = self.len.saturating_sub(11);
        if chunk == 0 {
            return Err(CryptoError::Key("key is too short to encrypt with".into()));
        }
        let mut rng = RngAdapter(rng);
        let mut out = String::with_capacity(plain.len().div_ceil(chunk) * 2 * self.len);
        for part in plain.chunks(chunk) {
            let cipher = self
                .key
                .encrypt(&mut rng, Pkcs1v15Encrypt, part)
                .map_err(|err| CryptoError::Key(err.to_string()))?;
            // `rsa` pads the ciphertext to the key length, so every chunk is `2 * len` digits.
            out.push_str(&hex_encode(&cipher));
        }
        Ok(out)
    }
}

/// Reads a big-endian hex number. Odd digit counts, non-hex text and zero are refused.
fn uint_from_hex(s: &str, name: &str) -> Result<BoxedUint, CryptoError> {
    let bytes =
        hex_decode(s).ok_or_else(|| CryptoError::Key(format!("{name} is not valid hex")))?;
    if bytes.iter().all(|b| *b == 0) {
        return Err(CryptoError::Key(format!("{name} is zero")));
    }
    Ok(BoxedUint::from_be_slice_vartime(&bytes))
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() || !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    s.as_bytes()
        .chunks(2)
        .map(|p| Some((hex_val(p[0])? << 4) | hex_val(p[1])?))
        .collect()
}

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn hex_encode(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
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
    pub fn generate(rng: &mut dyn Random) -> AesKeys {
        const LOW: u64 = 1_000_000_000_000_000;
        let mut draw = || {
            let mut b = [0u8; 8];
            rng.fill(&mut b);
            // The modulo bias is below 0.3%, which does not matter for one layer of a
            // per-session key.
            (LOW + u64::from_be_bytes(b) % (9 * LOW)).to_string()
        };
        let key = draw();
        let iv = draw();
        AesKeys { key, iv }
    }

    /// Builds keys from 16-digit strings.
    pub fn from_digits(key: &str, iv: &str) -> Result<AesKeys, CryptoError> {
        for (name, v) in [("key", key), ("IV", iv)] {
            if v.len() != 16 || !v.bytes().all(|c| c.is_ascii_digit()) {
                return Err(CryptoError::Key(format!(
                    "the AES {name} must be 16 digits"
                )));
            }
        }
        Ok(AesKeys {
            key: key.to_owned(),
            iv: iv.to_owned(),
        })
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
    pub fn encrypt_b64(&self, plain: &[u8]) -> String {
        // Both strings are exactly 16 ASCII bytes (checked in `generate` and `from_digits`),
        // which is the AES-128 key and block size, so this cannot fail.
        let enc =
            cbc::Encryptor::<aes::Aes128>::new_from_slices(self.key.as_bytes(), self.iv.as_bytes())
                .expect("key and IV are 16 bytes");
        b64_encode(&enc.encrypt_padded_vec::<Pkcs7>(plain))
    }

    /// Reverses [`AesKeys::encrypt_b64`].
    pub fn decrypt_b64(&self, b64: &str) -> Result<Vec<u8>, CryptoError> {
        let raw = b64_decode(b64)?;
        let dec =
            cbc::Decryptor::<aes::Aes128>::new_from_slices(self.key.as_bytes(), self.iv.as_bytes())
                .map_err(|_| CryptoError::Decrypt)?;
        dec.decrypt_padded_vec::<Pkcs7>(&raw)
            .map_err(|_| CryptoError::Decrypt)
    }
}

/// Lowercase hex MD5.
pub fn md5_hex(data: &[u8]) -> String {
    hex_encode(&Md5::digest(data))
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard alphabet, with padding.
pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(c.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(c.get(2).copied().unwrap_or(0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(char::from(B64[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard alphabet; ignores no characters.
pub fn b64_decode(s: &str) -> Result<Vec<u8>, CryptoError> {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(4) {
        return Err(CryptoError::Base64);
    }
    let mut out = Vec::with_capacity(b.len() / 4 * 3);
    for (idx, quad) in b.chunks(4).enumerate() {
        let last = (idx + 1) * 4 == b.len();
        let pad = quad.iter().rev().take_while(|c| **c == b'=').count();
        // Padding may only end the last group, and at most two characters long.
        if pad > 2 || (pad > 0 && !last) {
            return Err(CryptoError::Base64);
        }
        let mut n = 0u32;
        for (i, c) in quad.iter().enumerate() {
            let v = if i >= 4 - pad {
                0
            } else {
                B64.iter().position(|x| x == c).ok_or(CryptoError::Base64)? as u32
            };
            n = (n << 6) | v;
        }
        out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
    }
    Ok(out)
}

/// Python's `urllib.parse.quote_plus`: keep `A-Za-z0-9_.-~`, space to `+`, everything else `%XX` (upper hex).
pub fn quote_plus(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(char::from(b));
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `k=<key>&i=<iv>&h=<h>&s=<seq + data_len>`.
pub fn sign_text(keys: &AesKeys, h: &str, seq: u64, data_len: usize) -> String {
    format!(
        "k={}&i={}&h={}&s={}",
        keys.key_digits(),
        keys.iv_digits(),
        h,
        seq + data_len as u64
    )
}
