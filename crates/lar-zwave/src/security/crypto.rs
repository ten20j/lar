//! The crypto S2 needs: CMAC, CCM, CTR_DRBG, key derivation and X25519 (D61, card CK).
//!
//! Sources: AES-CMAC is RFC 4493; AES-CCM is RFC 3610 (S2 uses a 13-byte nonce, so L = 2, and an
//! 8-byte tag); CTR_DRBG is NIST SP 800-90A rev 1 section 10.2.1, "no derivation function"
//! variant, with a counter as wide as the block (Z-Wave JS `ctr_drbg.ts` does the same).
//! The key derivation steps and constants are the Z-Wave Alliance Security 2 specification's
//! CKDF-NetworkKey-Expand, CKDF-TempExtract, CKDF-TempExpand, CKDF-MEI-Extract and
//! CKDF-MEI-Expand, cross-read against Z-Wave JS `packages/core/src/crypto/operations.ts`.

use std::fmt;

use aes::Aes128;
use aes::cipher::{BlockCipherEncrypt, KeyInit};
use ccm::Ccm;
use ccm::aead::{Aead, Payload};
use ccm::consts::{U8, U13};
use cmac::{Cmac, Mac};
use ring::agreement::{self, EphemeralPrivateKey, UnparsedPublicKey, X25519};

use super::NetworkKey;

type Aes128Ccm = Ccm<Aes128, U8, U13>;

/// AES-128-CMAC (RFC 4493).
pub fn aes_cmac(key: &[u8; 16], data: &[u8]) -> [u8; 16] {
    let mut mac = Cmac::<Aes128>::new(&(*key).into());
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// AES-128-CCM with a 13-byte nonce and an 8-byte tag: returns ciphertext || tag.
pub fn ccm_seal(key: &[u8; 16], nonce: &[u8; 13], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    let cipher = Aes128Ccm::new(&(*key).into());
    // CCM with L = 2 only refuses messages over 65,535 bytes; a Z-Wave frame is under 200.
    // An empty vector would look like a valid seal, so a caller bug must be loud.
    cipher
        .encrypt(&(*nonce).into(), Payload { msg: plain, aad })
        .expect("CCM input is within the 16-bit length limit")
}

/// Checks the tag and returns the plain text; `None` if the tag is wrong or the input too short.
pub fn ccm_open(key: &[u8; 16], nonce: &[u8; 13], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    if sealed.len() < 8 {
        return None;
    }
    let cipher = Aes128Ccm::new(&(*key).into());
    cipher
        .decrypt(&(*nonce).into(), Payload { msg: sealed, aad })
        .ok()
}

/// NIST SP 800-90A CTR_DRBG over AES-128, without a derivation function or reseeding.
/// Redacting `Debug`.
pub struct CtrDrbg {
    key: [u8; 16],
    v: [u8; 16],
}

impl CtrDrbg {
    /// Starts a generator from entropy and a personalization string.
    pub fn new(entropy: &[u8; 32], personalization: &[u8; 32]) -> Self {
        // SP 800-90A 10.2.1.3.1: seed material = entropy XOR personalization; Key = V = 0.
        let mut drbg = CtrDrbg {
            key: [0; 16],
            v: [0; 16],
        };
        let mut seed = *entropy;
        for (s, p) in seed.iter_mut().zip(personalization) {
            *s ^= p;
        }
        drbg.update(Some(&seed));
        drbg
    }

    /// Fills `out` with any number of bytes, so NIST's vectors fit.
    pub fn generate(&mut self, out: &mut [u8]) {
        // SP 800-90A 10.2.1.5.1 without additional input or a reseed counter.
        for chunk in out.chunks_mut(16) {
            let block = self.next_block();
            chunk.copy_from_slice(&block[..chunk.len()]);
        }
        self.update(None);
    }

    /// V = V + 1 (mod 2^128), then E(Key, V).
    fn next_block(&mut self) -> [u8; 16] {
        self.v = u128::from_be_bytes(self.v).wrapping_add(1).to_be_bytes();
        let cipher = Aes128::new(&self.key.into());
        let mut block = self.v.into();
        cipher.encrypt_block(&mut block);
        block.into()
    }

    /// SP 800-90A 10.2.1.2: refill Key and V from two fresh blocks, XORed with `provided`.
    fn update(&mut self, provided: Option<&[u8; 32]>) {
        let mut temp = [0u8; 32];
        for chunk in temp.chunks_mut(16) {
            chunk.copy_from_slice(&self.next_block());
        }
        if let Some(data) = provided {
            for (t, d) in temp.iter_mut().zip(data) {
                *t ^= d;
            }
        }
        let (key, v) = temp.split_at(16);
        self.key.copy_from_slice(key);
        self.v.copy_from_slice(v);
    }

    /// SP 800-90A 10.2.1.4.1 without additional input. Only NIST's vectors use it; S2 never reseeds.
    #[cfg(test)]
    fn reseed(&mut self, entropy: &[u8; 32]) {
        self.update(Some(entropy));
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

/// The CKDF expand steps: T(i) = CMAC(prk, T(i-1) || constant || i), with T(0) empty.
/// NetworkKey-Expand and TempExpand differ only in the 15-byte constant. T1 is KeyCCM,
/// T2 || T3 the personalization string and T4 KeyMPAN. TempExpand has no MPAN key in the
/// specification; T4 is computed anyway so both results have one shape, and callers ignore it.
fn expand(prk: &[u8; 16], constant: &[u8; 15]) -> DerivedKeys {
    let mut t = [[0u8; 16]; 4];
    for i in 0..4 {
        let mut input = Vec::with_capacity(32);
        if i > 0 {
            input.extend_from_slice(&t[i - 1]);
        }
        input.extend_from_slice(constant);
        input.push(i as u8 + 1);
        t[i] = aes_cmac(prk, &input);
    }
    let mut personalization = [0u8; 32];
    personalization[..16].copy_from_slice(&t[1]);
    personalization[16..].copy_from_slice(&t[2]);
    DerivedKeys {
        ccm: t[0],
        personalization,
        mpan: t[3],
    }
}

/// CKDF-NetworkKey-Expand.
pub fn network_keys(key: &NetworkKey) -> DerivedKeys {
    expand(key.bytes(), &[0x55; 15])
}

/// CKDF-TempExtract then CKDF-TempExpand, from the ECDH secret and both public keys
/// (`including` = the controller's, `joining` = the node's; card CK confirms the order).
pub fn temp_keys(shared: &[u8; 32], including: &[u8; 32], joining: &[u8; 32]) -> DerivedKeys {
    // CKDF-TempExtract: PRK = CMAC(0x33 x16, ECDH secret || including key || joining key).
    // Order confirmed against Z-Wave JS `Controller.ts`: both of its inclusion paths pass the
    // including (controller) key first and the joining node's key second.
    let mut message = [0u8; 96];
    message[..32].copy_from_slice(shared);
    message[32..64].copy_from_slice(including);
    message[64..].copy_from_slice(joining);
    let prk = aes_cmac(&[0x33; 16], &message);
    // CKDF-TempExpand: constant 0x88 x15.
    expand(&prk, &[0x88; 15])
}

/// CKDF-MEI-Extract then CKDF-MEI-Expand.
pub fn mix_entropy(sender_ei: &[u8; 16], receiver_ei: &[u8; 16]) -> [u8; 32] {
    // CKDF-MEI-Extract: NoncePRK = CMAC(0x26 x16, SenderEI || ReceiverEI).
    let mut message = [0u8; 32];
    message[..16].copy_from_slice(sender_ei);
    message[16..].copy_from_slice(receiver_ei);
    let prk = aes_cmac(&[0x26; 16], &message);
    // CKDF-MEI-Expand: T1 = CMAC(PRK, 0x88x15 || 0x00 || 0x88x15 || 0x01),
    // T2 = CMAC(PRK, T1 || 0x88x15 || 0x02); MEI = T1 || T2.
    let mut first = Vec::with_capacity(32);
    first.extend_from_slice(&[0x88; 15]);
    first.push(0x00);
    first.extend_from_slice(&[0x88; 15]);
    first.push(0x01);
    let t1 = aes_cmac(&prk, &first);
    let mut second = Vec::with_capacity(32);
    second.extend_from_slice(&t1);
    second.extend_from_slice(&[0x88; 15]);
    second.push(0x02);
    let t2 = aes_cmac(&prk, &second);
    let mut mei = [0u8; 32];
    mei[..16].copy_from_slice(&t1);
    mei[16..].copy_from_slice(&t2);
    mei
}

/// A SPAN: the generator both sides use for the next nonce. Redacting `Debug`.
pub struct Span(CtrDrbg);

impl Span {
    /// Starts a SPAN from the mixed entropy and the personalization string.
    pub fn new(mei: &[u8; 32], personalization: &[u8; 32]) -> Self {
        Span(CtrDrbg::new(mei, personalization))
    }

    /// The next 13-byte nonce.
    pub fn next_nonce(&mut self) -> [u8; 13] {
        // The specification takes 16 bytes from the generator and keeps the first 13; the
        // generator moves on by one whole generate call (Z-Wave JS `Manager2.nextNonce`).
        let mut block = [0u8; 16];
        self.0.generate(&mut block);
        let mut nonce = [0u8; 13];
        nonce.copy_from_slice(&block[..13]);
        nonce
    }
}

impl fmt::Debug for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Span(…)")
    }
}

/// An X25519 key pair from `ring`, used for one pairing.
pub struct KeyPair {
    private: EphemeralPrivateKey,
    public: [u8; 32],
}

impl KeyPair {
    /// A new random key pair.
    pub fn generate() -> Result<Self, CryptoError> {
        let rng = ring::rand::SystemRandom::new();
        let private =
            EphemeralPrivateKey::generate(&X25519, &rng).map_err(|_| CryptoError::X25519)?;
        let public = private
            .compute_public_key()
            .map_err(|_| CryptoError::X25519)?;
        let public: [u8; 32] = public
            .as_ref()
            .try_into()
            .map_err(|_| CryptoError::X25519)?;
        Ok(KeyPair { private, public })
    }

    /// The public key.
    pub fn public(&self) -> [u8; 32] {
        self.public
    }

    /// The shared secret with the other side's public key. Uses up the private key.
    pub fn agree(self, peer: &[u8; 32]) -> Result<[u8; 32], CryptoError> {
        // ring refuses an all-zero result (a low-order peer key), which is what we want.
        agreement::agree_ephemeral(
            self.private,
            &UnparsedPublicKey::new(&X25519, peer),
            |secret| <[u8; 32]>::try_from(secret).map_err(|_| CryptoError::X25519),
        )
        .map_err(|_| CryptoError::X25519)?
    }
}

impl fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyPair(…)")
    }
}

/// The PIN: the first 2 bytes of a public key as one number (shown as 5 digits).
pub fn dsk_pin(public: &[u8; 32]) -> u16 {
    u16::from_be_bytes([public[0], public[1]])
}

/// The DSK: the first 16 bytes of a public key as 8 groups of 5 digits, "12345-…".
pub fn dsk_text(public: &[u8; 32]) -> String {
    let groups: Vec<String> = public[..16]
        .chunks(2)
        .map(|pair| format!("{:05}", u16::from_be_bytes([pair[0], pair[1]])))
        .collect();
    groups.join("-")
}

/// A crypto step failed.
#[derive(Clone, Debug, thiserror::Error, PartialEq)]
pub enum CryptoError {
    /// The X25519 key exchange failed.
    #[error("X25519 failed")]
    X25519,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex<const N: usize>(s: &str) -> [u8; N] {
        let bytes: Vec<u8> = (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        bytes.try_into().unwrap()
    }

    // The vector set needs a reseed step that the public API (S2 never reseeds) lacks, so
    // this test sits here, beside the private helper, and not in tests/crypto.rs.
    #[test]
    fn ctr_drbg_matches_nist_cavp_vectors() {
        let text = include_str!("../../tests/fixtures/crypto/ctr_drbg.txt");
        let mut seen = 0;
        for line in text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
        {
            let f: Vec<&str> = line.split(' ').collect();
            let mut drbg = CtrDrbg::new(&unhex(f[1]), &unhex(f[2]));
            drbg.reseed(&unhex(f[3]));
            let mut first = [0u8; 64];
            drbg.generate(&mut first);
            let mut second = [0u8; 64];
            drbg.generate(&mut second);
            assert_eq!(second, unhex::<64>(f[4]), "COUNT {}", f[0]);
            seen += 1;
        }
        assert!(seen >= 5);
    }
}
