//! ChaCha20-Poly1305, the nonce, the counters and the HAP framing.

use lar_hap::Key32;
use lar_hap::cipher::{
    CipherError, CounterCipher, FRAME_MAX, FramedSession, TAG_LEN, nonce, open, seal,
};
use lar_hap::kdf::KeyPair;

fn unhex(s: &str) -> Vec<u8> {
    let s: String = s.split_whitespace().collect();
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn key(seed: u8) -> Key32 {
    Key32::from_bytes(std::array::from_fn(|i| seed.wrapping_add(i as u8)))
}

fn pair(a: u8, b: u8) -> KeyPair {
    KeyPair {
        write: key(a),
        read: key(b),
    }
}

/// RFC 8439 section 2.8.2.
const PLAIN: &[u8] = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
const AAD: &str = "50 51 52 53 c0 c1 c2 c3 c4 c5 c6 c7";
const NONCE: &str = "07 00 00 00 40 41 42 43 44 45 46 47";
const CIPHER: &str = "d3 1a 8d 34 64 8e 60 db 7b 86 af bc 53 ef 7e c2 a4 ad ed 51 29 6e 08 fe a9 e2 b5 a7 36 ee 62 d6 \
3d be a4 5e 8c a9 67 12 82 fa fb 69 da 92 72 8b 1a 71 de 0a 9e 06 0b 29 05 d6 a5 b6 7e cd 3b 36 \
92 dd bd 7f 2d 77 8b 8c 98 03 ae e3 28 09 1b 58 fa b3 24 e4 fa d6 75 94 55 85 80 8b 48 31 d7 bc \
3f f4 de f0 8e 4b 7a 9d e5 76 d2 65 86 ce c6 4b 61 16";
const TAG: &str = "1a e1 0b 59 4f 09 e2 6a 7e 90 2e cb d0 60 06 91";

fn rfc() -> (Key32, [u8; 12], Vec<u8>, Vec<u8>) {
    let k = Key32::from_bytes(std::array::from_fn(|i| 0x80 + i as u8));
    let n: [u8; 12] = unhex(NONCE).try_into().unwrap();
    let mut sealed = unhex(CIPHER);
    sealed.extend(unhex(TAG));
    (k, n, unhex(AAD), sealed)
}

#[test]
fn rfc_8439_vector_seals_and_opens() {
    let (k, n, aad, sealed) = rfc();
    assert_eq!(seal(&k, n, &aad, PLAIN), sealed);
    assert_eq!(open(&k, n, &aad, &sealed).unwrap(), PLAIN);
}

#[test]
fn one_flipped_bit_gives_auth() {
    let (k, n, aad, sealed) = rfc();
    let mut bad = sealed.clone();
    bad[5] ^= 1;
    assert_eq!(open(&k, n, &aad, &bad), Err(CipherError::Auth));
    let mut bad = sealed.clone();
    *bad.last_mut().unwrap() ^= 0x80;
    assert_eq!(open(&k, n, &aad, &bad), Err(CipherError::Auth));
    let mut bad_aad = aad.clone();
    bad_aad[0] ^= 1;
    assert_eq!(open(&k, n, &bad_aad, &sealed), Err(CipherError::Auth));
    // Too short to hold a tag.
    assert_eq!(open(&k, n, &aad, &sealed[..10]), Err(CipherError::Auth));
    assert_eq!(open(&k, n, &aad, &[]), Err(CipherError::Auth));
}

#[test]
fn nonce_is_four_zeros_then_little_endian_counter() {
    assert_eq!(nonce(1), [0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(nonce(0x0102), [0, 0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]);
    assert_eq!(nonce(0), [0; 12]);
}

#[test]
fn counter_cipher_counts_and_ignores_failures() {
    let mut a = CounterCipher::new(key(1));
    let mut b = CounterCipher::new(key(1));
    assert_eq!(a.counter(), 0);
    let sealed: Vec<Vec<u8>> = (0..3).map(|i| a.seal(b"aad", &[i; 4])).collect();
    assert_eq!(a.counter(), 3);
    // Each message used the nonce of its own counter.
    for (i, s) in sealed.iter().enumerate() {
        assert_eq!(*s, seal(&key(1), nonce(i as u64), b"aad", &[i as u8; 4]));
    }
    // Out of order fails and does not move the counter.
    assert_eq!(b.open(b"aad", &sealed[1]), Err(CipherError::Auth));
    assert_eq!(b.counter(), 0);
    for (i, s) in sealed.iter().enumerate() {
        assert_eq!(b.open(b"aad", s).unwrap(), [i as u8; 4]);
    }
    assert_eq!(b.counter(), 3);
}

#[test]
fn framing_sizes_and_length_prefix() {
    let mut s = FramedSession::new(pair(1, 2));
    assert!(s.seal(&[]).is_empty());
    let one = s.seal(&[7; 1024]);
    assert_eq!(one.len(), 2 + 1024 + 16);
    assert_eq!(one[..2], [0x00, 0x04]);
    let two = s.seal(&[7; 1025]);
    assert_eq!(two.len(), (2 + 1024 + 16) + (2 + 1 + 16));
    assert_eq!(two[..2], [0x00, 0x04]);
    assert_eq!(two[2 + 1024 + 16..][..2], [0x01, 0x00]);
    assert_eq!(FRAME_MAX, 1024);
    assert_eq!(TAG_LEN, 16);
}

#[test]
fn mirrored_sessions_round_trip() {
    let mut a = FramedSession::new(pair(1, 2));
    let mut b = FramedSession::new(pair(2, 1));
    let data: Vec<u8> = (0..5000u32).map(|i| (i % 253) as u8).collect();
    let wire = a.seal(&data);
    b.push(&wire);
    assert_eq!(b.open_available().unwrap(), data);
    assert!(b.open_available().unwrap().is_empty());
    // The other direction, and a second message on the same counters.
    let wire = b.seal(b"pong");
    a.push(&wire);
    assert_eq!(a.open_available().unwrap(), b"pong");
    let wire = a.seal(b"again");
    b.push(&wire);
    assert_eq!(b.open_available().unwrap(), b"again");
}

#[test]
fn one_byte_at_a_time_works() {
    let mut a = FramedSession::new(pair(3, 4));
    let mut b = FramedSession::new(pair(4, 3));
    let data: Vec<u8> = (0..2100u32).map(|i| i as u8).collect();
    let mut got = Vec::new();
    for byte in a.seal(&data) {
        b.push(&[byte]);
        got.extend(b.open_available().unwrap());
    }
    assert_eq!(got, data);
}

#[test]
fn changed_tag_and_long_frame_are_errors() {
    let mut a = FramedSession::new(pair(5, 6));
    let mut b = FramedSession::new(pair(6, 5));
    let mut wire = a.seal(b"hello");
    *wire.last_mut().unwrap() ^= 1;
    b.push(&wire);
    assert_eq!(b.open_available(), Err(CipherError::Auth));

    let mut c = FramedSession::new(pair(6, 5));
    c.push(&[0x01, 0x04]); // 1,025
    assert_eq!(c.open_available(), Err(CipherError::FrameTooLong(1025)));
}

#[test]
fn debug_hides_the_keys() {
    let k = key(0xAB);
    let cc = CounterCipher::new(k.clone());
    let fs = FramedSession::new(KeyPair {
        write: k.clone(),
        read: k.clone(),
    });
    let kp = KeyPair {
        write: k.clone(),
        read: k,
    };
    for text in [format!("{cc:?}"), format!("{fs:?}"), format!("{kp:?}")] {
        assert!(
            !text.contains("171") && !text.to_lowercase().contains("ab"),
            "{text}"
        );
        assert!(text.ends_with("(..)"), "{text}");
    }
}
