//! SRP-6a with the 3,072-bit group of RFC 5054 appendix A, g = 5, SHA-512
//! (HAP spec, "Pair Setup"; fast-srp `src/srp.ts`). Card SR writes the bodies.

use std::fmt;

use crypto_bigint::modular::{BoxedMontyForm, BoxedMontyParams};
use crypto_bigint::{BoxedUint, Odd};
use ring::digest;

use crate::{Random, SessionKey};

/// The 3,072-bit prime of RFC 5054 appendix A, section 4, big-endian.
pub const N_3072: [u8; 384] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xC9, 0x0F, 0xDA, 0xA2, 0x21, 0x68, 0xC2, 0x34,
    0xC4, 0xC6, 0x62, 0x8B, 0x80, 0xDC, 0x1C, 0xD1, 0x29, 0x02, 0x4E, 0x08, 0x8A, 0x67, 0xCC, 0x74,
    0x02, 0x0B, 0xBE, 0xA6, 0x3B, 0x13, 0x9B, 0x22, 0x51, 0x4A, 0x08, 0x79, 0x8E, 0x34, 0x04, 0xDD,
    0xEF, 0x95, 0x19, 0xB3, 0xCD, 0x3A, 0x43, 0x1B, 0x30, 0x2B, 0x0A, 0x6D, 0xF2, 0x5F, 0x14, 0x37,
    0x4F, 0xE1, 0x35, 0x6D, 0x6D, 0x51, 0xC2, 0x45, 0xE4, 0x85, 0xB5, 0x76, 0x62, 0x5E, 0x7E, 0xC6,
    0xF4, 0x4C, 0x42, 0xE9, 0xA6, 0x37, 0xED, 0x6B, 0x0B, 0xFF, 0x5C, 0xB6, 0xF4, 0x06, 0xB7, 0xED,
    0xEE, 0x38, 0x6B, 0xFB, 0x5A, 0x89, 0x9F, 0xA5, 0xAE, 0x9F, 0x24, 0x11, 0x7C, 0x4B, 0x1F, 0xE6,
    0x49, 0x28, 0x66, 0x51, 0xEC, 0xE4, 0x5B, 0x3D, 0xC2, 0x00, 0x7C, 0xB8, 0xA1, 0x63, 0xBF, 0x05,
    0x98, 0xDA, 0x48, 0x36, 0x1C, 0x55, 0xD3, 0x9A, 0x69, 0x16, 0x3F, 0xA8, 0xFD, 0x24, 0xCF, 0x5F,
    0x83, 0x65, 0x5D, 0x23, 0xDC, 0xA3, 0xAD, 0x96, 0x1C, 0x62, 0xF3, 0x56, 0x20, 0x85, 0x52, 0xBB,
    0x9E, 0xD5, 0x29, 0x07, 0x70, 0x96, 0x96, 0x6D, 0x67, 0x0C, 0x35, 0x4E, 0x4A, 0xBC, 0x98, 0x04,
    0xF1, 0x74, 0x6C, 0x08, 0xCA, 0x18, 0x21, 0x7C, 0x32, 0x90, 0x5E, 0x46, 0x2E, 0x36, 0xCE, 0x3B,
    0xE3, 0x9E, 0x77, 0x2C, 0x18, 0x0E, 0x86, 0x03, 0x9B, 0x27, 0x83, 0xA2, 0xEC, 0x07, 0xA2, 0x8F,
    0xB5, 0xC5, 0x5D, 0xF0, 0x6F, 0x4C, 0x52, 0xC9, 0xDE, 0x2B, 0xCB, 0xF6, 0x95, 0x58, 0x17, 0x18,
    0x39, 0x95, 0x49, 0x7C, 0xEA, 0x95, 0x6A, 0xE5, 0x15, 0xD2, 0x26, 0x18, 0x98, 0xFA, 0x05, 0x10,
    0x15, 0x72, 0x8E, 0x5A, 0x8A, 0xAA, 0xC4, 0x2D, 0xAD, 0x33, 0x17, 0x0D, 0x04, 0x50, 0x7A, 0x33,
    0xA8, 0x55, 0x21, 0xAB, 0xDF, 0x1C, 0xBA, 0x64, 0xEC, 0xFB, 0x85, 0x04, 0x58, 0xDB, 0xEF, 0x0A,
    0x8A, 0xEA, 0x71, 0x57, 0x5D, 0x06, 0x0C, 0x7D, 0xB3, 0x97, 0x0F, 0x85, 0xA6, 0xE1, 0xE4, 0xC7,
    0xAB, 0xF5, 0xAE, 0x8C, 0xDB, 0x09, 0x33, 0xD7, 0x1E, 0x8C, 0x94, 0xE0, 0x4A, 0x25, 0x61, 0x9D,
    0xCE, 0xE3, 0xD2, 0x26, 0x1A, 0xD2, 0xEE, 0x6B, 0xF1, 0x2F, 0xFA, 0x06, 0xD9, 0x8A, 0x08, 0x64,
    0xD8, 0x76, 0x02, 0x73, 0x3E, 0xC8, 0x6A, 0x64, 0x52, 0x1F, 0x2B, 0x18, 0x17, 0x7B, 0x20, 0x0C,
    0xBB, 0xE1, 0x17, 0x57, 0x7A, 0x61, 0x5D, 0x6C, 0x77, 0x09, 0x88, 0xC0, 0xBA, 0xD9, 0x46, 0xE2,
    0x08, 0xE2, 0x4F, 0xA0, 0x74, 0xE5, 0xAB, 0x31, 0x43, 0xDB, 0x5B, 0xFC, 0xE0, 0xFD, 0x10, 0x8E,
    0x4B, 0x82, 0xD1, 0x20, 0xA9, 0x3A, 0xD2, 0xCA, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
];

/// The generator.
pub const G: u8 = 5;

/// Width of N in bytes: every PAD() goes to this length.
const N_LEN: usize = 384;
/// Width of N in bits: the precision of every value that lives mod N.
const N_BITS: u32 = 3072;
/// Precision of the exponent a + u*x, which is at most 1,025 bits.
const EXP_BITS: u32 = 1152;
/// Bits of a SHA-512 output, used as an exponent (x and u).
const HASH_BITS: u32 = 512;

/// Why an SRP step failed.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum SrpError {
    /// The other side's public key is 0 modulo N.
    #[error("the other side's public key is invalid")]
    BadPublic,
    /// M1 or M2 did not match.
    #[error("the proof does not match")]
    BadProof,
    /// A value had the wrong number of bytes.
    #[error("{0} has the wrong length")]
    Length(&'static str),
}

/// SHA-512 over the concatenation of `parts`.
fn sha512(parts: &[&[u8]]) -> [u8; 64] {
    let mut ctx = digest::Context::new(&digest::SHA512);
    for part in parts {
        ctx.update(part);
    }
    let mut out = [0u8; 64];
    out.copy_from_slice(ctx.finish().as_ref());
    out
}

/// Left-pads `bytes` with zeros to the width of N. Callers have checked `bytes.len() <= N_LEN`.
fn pad(bytes: &[u8]) -> [u8; N_LEN] {
    let mut out = [0u8; N_LEN];
    let start = N_LEN.saturating_sub(bytes.len());
    let take = bytes.len().min(N_LEN);
    out[start..].copy_from_slice(&bytes[bytes.len() - take..]);
    out
}

/// A big-endian integer of the given precision. Callers have checked that it fits.
fn uint(bytes: &[u8], bits: u32) -> BoxedUint {
    BoxedUint::from_be_slice_truncated(bytes, bits)
}

/// Bits needed to hold a private value of `len` bytes (at least 64).
fn private_bits(len: usize) -> u32 {
    // A private value is at most a few hundred bytes, so the cast cannot overflow.
    (len.max(8) * 8) as u32
}

/// The group: N in Montgomery form parameters, plus g and the multiplier k.
struct Group {
    n: BoxedUint,
    params: BoxedMontyParams,
    g: BoxedMontyForm,
    k: BoxedUint,
}

impl Group {
    fn new() -> Self {
        let n = uint(&N_3072, N_BITS);
        // N is odd, so this cannot fail.
        let odd = Odd::new(n.clone()).into_option();
        let odd = odd.unwrap_or_else(|| unreachable!("the RFC 5054 prime is odd"));
        // N is public, so the variable-time setup is fine and faster.
        let params = BoxedMontyParams::new_vartime(odd);
        let g = BoxedMontyForm::new(uint(&[G], N_BITS), &params);
        // k = H(N | PAD(g)) (fast-srp srp.ts, getk)
        let k = sha512(&[&N_3072, &pad(&[G])]);
        Self {
            n,
            params,
            g,
            k: uint(&k, N_BITS),
        }
    }

    fn form(&self, v: &BoxedUint) -> BoxedMontyForm {
        BoxedMontyForm::new(v.clone(), &self.params)
    }

    /// g^e mod N, with `e` of at most `bits` bits, as 384 big-endian bytes.
    fn g_pow(&self, e: &BoxedUint, bits: u32) -> BoxedMontyForm {
        self.g.pow_bounded_exp(e, bits)
    }

    /// Reads a public key off the wire: at most 384 bytes, and in 1..N-1.
    fn parse_public(&self, bytes: &[u8], what: &'static str) -> Result<BoxedUint, SrpError> {
        if bytes.len() > N_LEN {
            return Err(SrpError::Length(what));
        }
        let v = uint(bytes, N_BITS);
        if bool::from(v.is_zero()) || v >= self.n {
            return Err(SrpError::BadPublic);
        }
        Ok(v)
    }
}

/// Big-endian bytes of a value mod N, always 384 of them.
fn be384(v: &BoxedUint) -> Vec<u8> {
    v.to_be_bytes().to_vec()
}

/// x = H(s | H(I | ":" | P)) (fast-srp srp.ts, getx).
fn secret_x(salt: &[u8], user: &[u8], password: &[u8]) -> [u8; 64] {
    let inner = sha512(&[user, b":", password]);
    sha512(&[salt, &inner])
}

/// u = H(PAD(A) | PAD(B)) (fast-srp srp.ts, getu). Both keys are padded here.
fn scramble(a: &[u8], b: &[u8]) -> [u8; 64] {
    sha512(&[&pad(a), &pad(b)])
}

/// K = H(PAD(S)) (fast-srp srp.ts, getK; S leaves `client_getS` padded to N's width).
fn session_key(s: &BoxedUint) -> SessionKey {
    SessionKey::from_bytes(sha512(&[&be384(s)]).to_vec())
}

/// M1 = H(H(N) xor H(g) | H(I) | s | A | B | K) (fast-srp srp.ts, getM1). A and B are hashed
/// exactly as they went over the wire (fast-srp keeps the caller's buffers, unpadded).
fn proof_m1(user: &[u8], salt: &[u8], a: &[u8], b: &[u8], key: &SessionKey) -> [u8; 64] {
    let mut hn = sha512(&[&N_3072]);
    let hg = sha512(&[&[G]]);
    for (x, y) in hn.iter_mut().zip(hg.iter()) {
        *x ^= y;
    }
    let hu = sha512(&[user]);
    sha512(&[&hn, &hu, salt, a, b, key.as_bytes()])
}

/// M2 = H(A | M1 | K) (fast-srp srp.ts, getM2).
fn proof_m2(a: &[u8], m1: &[u8], key: &SessionKey) -> [u8; 64] {
    sha512(&[a, m1, key.as_bytes()])
}

/// Compares two proofs without stopping at the first difference.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The client's side of SRP: the private value a and the public value A.
pub struct SrpClient {
    a: Vec<u8>,
    a_public: Vec<u8>,
}

impl fmt::Debug for SrpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SrpClient(..)")
    }
}

impl SrpClient {
    /// a = 32 random bytes, A = g^a mod N. One 3,072-bit modpow: call it off the async runtime.
    pub fn new(rng: &dyn Random) -> Self {
        let mut a = [0u8; 32];
        rng.fill(&mut a);
        Self::with_private(&a)
    }

    /// A client with a chosen private value, for test vectors.
    #[doc(hidden)]
    pub fn with_private(a: &[u8]) -> Self {
        let group = Group::new();
        let bits = private_bits(a.len());
        let a_public = be384(&group.g_pow(&uint(a, bits), bits).retrieve());
        Self {
            a: a.to_vec(),
            a_public,
        }
    }

    /// A, 384 bytes big-endian.
    pub fn public(&self) -> Vec<u8> {
        self.a_public.clone()
    }

    /// u, x, S, K and M1 from the server's salt and B (two modpows).
    pub fn process(
        &self,
        user: &[u8],
        password: &[u8],
        salt: &[u8],
        server_public: &[u8],
    ) -> Result<SrpClientProof, SrpError> {
        let group = Group::new();
        let b_num = group.parse_public(server_public, "the server's public key")?;
        let x = secret_x(salt, user, password);
        let u = scramble(&self.a_public, server_public);
        let x_num = uint(&x, HASH_BITS);
        // S = (B - k*g^x)^(a + u*x) mod N; the exponent is not reduced (fast-srp client_getS).
        let gx = group.g_pow(&x_num, HASH_BITS);
        let kgx = group.form(&group.k).mul(&gx);
        let base = group.form(&b_num).sub(&kgx);
        if bool::from(base.is_zero()) {
            return Err(SrpError::BadPublic);
        }
        let ux = uint(&u, EXP_BITS).wrapping_mul(uint(&x, EXP_BITS));
        let exp = uint(&self.a, EXP_BITS).wrapping_add(&ux);
        let s = base.pow_bounded_exp(&exp, 1025).retrieve();
        let key = session_key(&s);
        let m1 = proof_m1(user, salt, &self.a_public, server_public, &key);
        let expected_m2 = proof_m2(&self.a_public, &m1, &key);
        Ok(SrpClientProof {
            key,
            m1,
            expected_m2,
        })
    }
}

/// What the client holds between sending M1 and reading M2.
pub struct SrpClientProof {
    key: SessionKey,
    m1: [u8; 64],
    expected_m2: [u8; 64],
}

impl fmt::Debug for SrpClientProof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SrpClientProof(..)")
    }
}

impl SrpClientProof {
    /// The client's proof M1.
    pub fn m1(&self) -> [u8; 64] {
        self.m1
    }

    /// Checks M2 = H(A | M1 | K) in constant time and hands out K.
    pub fn verify_server(self, m2: &[u8]) -> Result<SessionKey, SrpError> {
        if m2.len() != 64 {
            return Err(SrpError::Length("M2"));
        }
        if !same(m2, &self.expected_m2) {
            return Err(SrpError::BadProof);
        }
        Ok(self.key)
    }
}

/// The device's side of SRP: the verifier v, the private value b and the public value B.
pub struct SrpServer {
    b: Vec<u8>,
    b_public: Vec<u8>,
    verifier: Vec<u8>,
    salt: Vec<u8>,
    user: Vec<u8>,
}

impl fmt::Debug for SrpServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SrpServer(..)")
    }
}

impl SrpServer {
    /// A 16-byte salt and a 32-byte b from `rng`.
    pub fn new(rng: &dyn Random, user: &[u8], password: &[u8]) -> Self {
        let mut salt = [0u8; 16];
        rng.fill(&mut salt);
        let mut b = [0u8; 32];
        rng.fill(&mut b);
        Self::with_private(user, password, &salt, &b)
    }

    /// A server with chosen salt and private value, for test vectors.
    #[doc(hidden)]
    pub fn with_private(user: &[u8], password: &[u8], salt: &[u8], b: &[u8]) -> Self {
        let group = Group::new();
        // v = g^x; B = (k*v + g^b) mod N
        let x = uint(&secret_x(salt, user, password), HASH_BITS);
        let v = group.g_pow(&x, HASH_BITS);
        let bits = private_bits(b.len());
        let gb = group.g_pow(&uint(b, bits), bits);
        let b_public = group.form(&group.k).mul(&v).add(&gb).retrieve();
        Self {
            b: b.to_vec(),
            b_public: be384(&b_public),
            verifier: be384(&v.retrieve()),
            salt: salt.to_vec(),
            user: user.to_vec(),
        }
    }

    /// The salt.
    pub fn salt(&self) -> &[u8] {
        &self.salt
    }

    /// B, 384 bytes big-endian.
    pub fn public(&self) -> Vec<u8> {
        self.b_public.clone()
    }

    /// Checks the client's M1; returns K and M2.
    pub fn verify_client(
        &self,
        client_public: &[u8],
        m1: &[u8],
    ) -> Result<(SessionKey, [u8; 64]), SrpError> {
        let group = Group::new();
        let a_num = group.parse_public(client_public, "the client's public key")?;
        if m1.len() != 64 {
            return Err(SrpError::Length("M1"));
        }
        let u = uint(&scramble(client_public, &self.b_public), HASH_BITS);
        // S = (A * v^u)^b mod N (fast-srp server_getS)
        let v = group.form(&uint(&self.verifier, N_BITS));
        let base = group.form(&a_num).mul(&v.pow_bounded_exp(&u, HASH_BITS));
        let bits = private_bits(self.b.len());
        let s = base.pow_bounded_exp(&uint(&self.b, bits), bits).retrieve();
        let key = session_key(&s);
        let expected = proof_m1(&self.user, &self.salt, client_public, &self.b_public, &key);
        if !same(m1, &expected) {
            return Err(SrpError::BadProof);
        }
        let m2 = proof_m2(client_public, &expected, &key);
        Ok((key, m2))
    }
}
