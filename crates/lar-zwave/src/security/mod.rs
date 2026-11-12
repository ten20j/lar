//! Z-Wave security: the S2 classes, keys, random bytes (D61, D63).

pub mod bootstrap;
pub mod crypto;
pub mod s2;

use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The S2 classes this phase uses (D63).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SecurityClass {
    /// S2 Unauthenticated: encrypted, but pairing was not checked with a PIN.
    S2Unauthenticated,
    /// S2 Authenticated: pairing was checked with the device's PIN.
    S2Authenticated,
    /// S2 Access Control: for locks and doors.
    S2AccessControl,
}

impl SecurityClass {
    /// The name used in config files and `zwave-cli` output.
    pub fn name(self) -> &'static str {
        match self {
            SecurityClass::S2Unauthenticated => "s2_unauthenticated",
            SecurityClass::S2Authenticated => "s2_authenticated",
            SecurityClass::S2AccessControl => "s2_access_control",
        }
    }

    /// The class with this name, if there is one.
    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "s2_unauthenticated" => Some(SecurityClass::S2Unauthenticated),
            "s2_authenticated" => Some(SecurityClass::S2Authenticated),
            "s2_access_control" => Some(SecurityClass::S2AccessControl),
            _ => None,
        }
    }
}

/// A 128-bit network key; `Debug` prints `NetworkKey(…)`.
#[derive(Clone, PartialEq, Eq)]
pub struct NetworkKey([u8; 16]);

impl NetworkKey {
    /// Parses exactly 32 hex digits, in either case.
    pub fn from_hex(s: &str) -> Result<Self, KeyError> {
        let digits = s.as_bytes();
        if digits.len() != 32 {
            return Err(KeyError::Format);
        }
        let mut out = [0u8; 16];
        let (pairs, _) = digits.as_chunks::<2>();
        for (byte, pair) in out.iter_mut().zip(pairs) {
            let hi = hex_value(pair[0]).ok_or(KeyError::Format)?;
            let lo = hex_value(pair[1]).ok_or(KeyError::Format)?;
            *byte = (hi << 4) | lo;
        }
        Ok(NetworkKey(out))
    }

    /// 32 lower-case hex digits. Only `zwave-cli keys` calls this, to write the secrets file.
    pub fn to_hex(&self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(32);
        for b in self.0 {
            out.push(DIGITS[usize::from(b >> 4)] as char);
            out.push(DIGITS[usize::from(b & 0x0f)] as char);
        }
        out
    }

    /// The raw key bytes.
    pub fn bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// A new random key.
    pub fn generate(rng: &dyn Random) -> Self {
        let mut key = [0u8; 16];
        rng.fill(&mut key);
        NetworkKey(key)
    }
}

fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

impl fmt::Debug for NetworkKey {
    // A key must never reach a log (rule 6).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NetworkKey(…)")
    }
}

/// The keys Lar has; any may be missing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keys {
    /// The S2 Unauthenticated key.
    pub s2_unauthenticated: Option<NetworkKey>,
    /// The S2 Authenticated key.
    pub s2_authenticated: Option<NetworkKey>,
    /// The S2 Access Control key.
    pub s2_access_control: Option<NetworkKey>,
}

impl Keys {
    /// The key for a class, if Lar has it.
    pub fn get(&self, class: SecurityClass) -> Option<&NetworkKey> {
        match class {
            SecurityClass::S2Unauthenticated => self.s2_unauthenticated.as_ref(),
            SecurityClass::S2Authenticated => self.s2_authenticated.as_ref(),
            SecurityClass::S2AccessControl => self.s2_access_control.as_ref(),
        }
    }
}

/// A key text was not valid.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum KeyError {
    /// Not exactly 32 hex digits. The text never repeats the input.
    #[error("a network key must be exactly 32 hex digits")]
    Format,
}

/// Random bytes (D61). `SystemRandom` uses `ring`; tests use `FixedRandom`.
pub trait Random: Send + Sync + 'static {
    /// Fills `buf` with random bytes.
    fn fill(&self, buf: &mut [u8]);
}

/// Random bytes from the operating system, through `ring`.
pub struct SystemRandom;

impl Random for SystemRandom {
    fn fill(&self, buf: &mut [u8]) {
        use ring::rand::SecureRandom;
        // The operating system's generator only fails if the machine is broken; there is no
        // sensible way to go on without random bytes.
        ring::rand::SystemRandom::new()
            .fill(buf)
            .expect("the system random generator failed");
    }
}

/// A predictable stream for tests: byte `i` of the stream is `(seed + i) as u8`.
#[doc(hidden)]
pub struct FixedRandom {
    seed: u8,
    used: AtomicUsize,
}

impl FixedRandom {
    /// A stream that starts at `seed`.
    pub fn new(seed: u8) -> Self {
        FixedRandom {
            seed,
            used: AtomicUsize::new(0),
        }
    }
}

impl Random for FixedRandom {
    fn fill(&self, buf: &mut [u8]) {
        let start = self.used.fetch_add(buf.len(), Ordering::Relaxed);
        for (i, b) in buf.iter_mut().enumerate() {
            *b = self.seed.wrapping_add((start + i) as u8);
        }
    }
}

/// A byte count in place of the bytes, for the `Debug` of types that may hold secrets.
pub(crate) struct Redacted(pub usize);

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0)
    }
}
