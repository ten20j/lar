//! Card CK: the crypto S2 needs. Published vectors are in tests/fixtures/crypto/ (sources are
//! cited in each fixture file); the CTR_DRBG vectors are checked inside crypto.rs because they
//! need a reseed step the public API does not have.

use lar_zwave::security::NetworkKey;
use lar_zwave::security::crypto::{
    CtrDrbg, DerivedKeys, KeyPair, Span, aes_cmac, ccm_open, ccm_seal, dsk_pin, dsk_text,
    mix_entropy, network_keys, temp_keys,
};

fn unhex(s: &str) -> Vec<u8> {
    assert!(s.len().is_multiple_of(2));
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

fn arr<const N: usize>(s: &str) -> [u8; N] {
    unhex(s).try_into().unwrap()
}

fn rows(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| l.split(' ').collect())
}

fn hex_or_empty(s: &str) -> Vec<u8> {
    if s == "-" { Vec::new() } else { unhex(s) }
}

#[test]
fn cmac_matches_rfc_4493() {
    let text = include_str!("fixtures/crypto/rfc4493.txt");
    let mut n = 0;
    for f in rows(text) {
        let mac = aes_cmac(&arr(f[0]), &hex_or_empty(f[1]));
        assert_eq!(mac, arr::<16>(f[2]), "message {}", f[1]);
        n += 1;
    }
    assert_eq!(n, 4);
}

#[test]
fn ccm_matches_rfc_3610_packet_vectors() {
    let text = include_str!("fixtures/crypto/rfc3610.txt");
    let mut n = 0;
    for f in rows(text) {
        let key = arr::<16>(f[0]);
        let nonce = arr::<13>(f[1]);
        let hdr: usize = f[2].parse().unwrap();
        let packet = unhex(f[3]);
        let output = unhex(f[4]);
        let (aad, plain) = packet.split_at(hdr);
        let sealed = ccm_seal(&key, &nonce, aad, plain);
        // The RFC's output is header || ciphertext || tag; ours is ciphertext || tag.
        assert_eq!(sealed, output[hdr..], "seal, vector {}", n + 1);
        assert_eq!(
            ccm_open(&key, &nonce, aad, &sealed).as_deref(),
            Some(plain),
            "open, vector {}",
            n + 1
        );
        n += 1;
    }
    assert_eq!(n, 6);
}

#[test]
fn ccm_refuses_anything_changed() {
    let key = [7u8; 16];
    let nonce = [9u8; 13];
    let aad = b"header";
    let sealed = ccm_seal(&key, &nonce, aad, b"secret payload");
    assert_eq!(
        ccm_open(&key, &nonce, aad, &sealed).as_deref(),
        Some(&b"secret payload"[..])
    );
    for i in 0..sealed.len() {
        let mut bad = sealed.clone();
        bad[i] ^= 0x01;
        assert_eq!(ccm_open(&key, &nonce, aad, &bad), None, "byte {i}");
    }
    assert_eq!(ccm_open(&key, &nonce, b"headeR", &sealed), None);
    let mut other_nonce = nonce;
    other_nonce[12] ^= 1;
    assert_eq!(ccm_open(&key, &other_nonce, aad, &sealed), None);
    assert_eq!(ccm_open(&[8u8; 16], &nonce, aad, &sealed), None);
}

#[test]
fn ccm_handles_short_and_empty_input() {
    let key = [1u8; 16];
    let nonce = [2u8; 13];
    for len in 0..8 {
        assert_eq!(ccm_open(&key, &nonce, b"", &vec![0u8; len]), None);
    }
    // An empty message seals to just the 8-byte tag and opens again.
    let sealed = ccm_seal(&key, &nonce, b"aad", b"");
    assert_eq!(sealed.len(), 8);
    assert_eq!(ccm_open(&key, &nonce, b"aad", &sealed), Some(Vec::new()));
}

#[test]
fn key_derivation_matches_the_independent_implementation() {
    // These come from tests/fixtures/crypto/gen_ckdf.py, not from an outside vector.
    let text = include_str!("fixtures/crypto/ckdf.txt");
    let (mut net, mut temp, mut mei) = (0, 0, 0);
    for f in rows(text) {
        match f[0] {
            "network" => {
                let key = NetworkKey::from_hex(f[1]).unwrap();
                let got = network_keys(&key);
                assert_eq!(got.ccm, arr::<16>(f[2]));
                assert_eq!(got.personalization, arr::<32>(f[3]));
                assert_eq!(got.mpan, arr::<16>(f[4]));
                net += 1;
            }
            "temp" => {
                let got = temp_keys(&arr(f[1]), &arr(f[2]), &arr(f[3]));
                assert_eq!(got.ccm, arr::<16>(f[4]));
                assert_eq!(got.personalization, arr::<32>(f[5]));
                temp += 1;
            }
            "mei" => {
                assert_eq!(mix_entropy(&arr(f[1]), &arr(f[2])), arr::<32>(f[3]));
                mei += 1;
            }
            other => panic!("unknown row {other}"),
        }
    }
    assert_eq!((net, temp, mei), (3, 3, 3));
}

#[test]
fn temp_keys_depend_on_the_order_of_the_public_keys() {
    let shared = [5u8; 32];
    let a = [1u8; 32];
    let b = [2u8; 32];
    assert_ne!(temp_keys(&shared, &a, &b), temp_keys(&shared, &b, &a));
}

#[test]
fn span_nonces_are_the_first_13_bytes_of_each_generate_call() {
    let mei = [0x11u8; 32];
    let pers = [0x22u8; 32];
    let mut span = Span::new(&mei, &pers);
    let mut drbg = CtrDrbg::new(&mei, &pers);
    for _ in 0..4 {
        let mut block = [0u8; 16];
        drbg.generate(&mut block);
        assert_eq!(span.next_nonce(), block[..13]);
    }
    // Two sides with the same inputs stay in step; different inputs do not.
    let mut a = Span::new(&mei, &pers);
    let mut b = Span::new(&mei, &pers);
    let mut c = Span::new(&[0x12u8; 32], &pers);
    let (na, nb, nc) = (a.next_nonce(), b.next_nonce(), c.next_nonce());
    assert_eq!(na, nb);
    assert_ne!(na, nc);
    assert_ne!(a.next_nonce(), na);
}

#[test]
fn drbg_output_can_be_taken_in_pieces_of_any_size() {
    let (e, p) = ([3u8; 32], [4u8; 32]);
    let mut whole = CtrDrbg::new(&e, &p);
    let mut out = [0u8; 37];
    whole.generate(&mut out);
    // A partial last block is cut from a full one; the first 37 bytes of 48 agree.
    let mut again = CtrDrbg::new(&e, &p);
    let mut longer = [0u8; 48];
    again.generate(&mut longer);
    assert_eq!(out[..], longer[..37]);
}

#[test]
fn x25519_sides_agree_and_reject_a_zero_peer_key() {
    let a = KeyPair::generate().unwrap();
    let b = KeyPair::generate().unwrap();
    let (pa, pb) = (a.public(), b.public());
    assert_ne!(pa, pb);
    let sa = a.agree(&pb).unwrap();
    let sb = b.agree(&pa).unwrap();
    assert_eq!(sa, sb);
    // A peer key of all zeros gives an all-zero secret, which must be refused.
    let c = KeyPair::generate().unwrap();
    assert!(c.agree(&[0u8; 32]).is_err());
}

#[test]
fn both_sides_of_a_pairing_derive_the_same_temp_keys() {
    // The two sides of a pairing hash the same secret with the keys in the same order.
    let a = KeyPair::generate().unwrap();
    let b = KeyPair::generate().unwrap();
    let (pa, pb) = (a.public(), b.public());
    let sa = a.agree(&pb).unwrap();
    let sb = b.agree(&pa).unwrap();
    assert_eq!(temp_keys(&sa, &pa, &pb), temp_keys(&sb, &pa, &pb));
}

#[test]
fn dsk_text_and_pin_on_a_fixed_key() {
    let mut key = [0u8; 32];
    for (i, b) in key.iter_mut().enumerate() {
        *b = i as u8;
    }
    // 0x0001 = 1, 0x0203 = 515, 0x0405 = 1029, 0x0607 = 1543, 0x0809 = 2057,
    // 0x0a0b = 2571, 0x0c0d = 3085, 0x0e0f = 3599.
    assert_eq!(
        dsk_text(&key),
        "00001-00515-01029-01543-02057-02571-03085-03599"
    );
    assert_eq!(dsk_pin(&key), 1);
    key[0] = 0xff;
    key[1] = 0xff;
    assert_eq!(dsk_pin(&key), 65535);
    assert!(dsk_text(&key).starts_with("65535-"));
}

#[test]
fn debug_output_shows_no_bytes() {
    let drbg = CtrDrbg::new(&[0xabu8; 32], &[0xcdu8; 32]);
    assert_eq!(format!("{drbg:?}"), "CtrDrbg(…)");
    let keys = network_keys(&NetworkKey::from_hex("00112233445566778899aabbccddeeff").unwrap());
    assert_eq!(format!("{keys:?}"), "DerivedKeys(…)");
    let copy: DerivedKeys = keys.clone();
    assert!(!format!("{copy:#?}").contains("ccm"));
    let span = Span::new(&[1u8; 32], &[2u8; 32]);
    assert_eq!(format!("{span:?}"), "Span(…)");
    let pair = KeyPair::generate().unwrap();
    assert_eq!(format!("{pair:?}"), "KeyPair(…)");
}
