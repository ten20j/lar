//! SRP-6a: the HomeKit test vectors of fast-srp, agreement between the two sides, and bad input.

use std::collections::HashMap;

use lar_hap::srp::{G, N_3072, SrpClient, SrpError, SrpServer};
use lar_hap::{FixedRandom, SessionKey};
use ring::digest;

const VECTORS: &str = include_str!("fixtures/srp/hap_vectors.txt");

fn hex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

fn vectors() -> HashMap<String, Vec<u8>> {
    VECTORS
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let (name, value) = l.split_once('=').unwrap();
            (name.trim().to_string(), hex(value.trim()))
        })
        .collect()
}

fn sha512(parts: &[&[u8]]) -> Vec<u8> {
    let mut ctx = digest::Context::new(&digest::SHA512);
    for p in parts {
        ctx.update(p);
    }
    ctx.finish().as_ref().to_vec()
}

fn pad384(v: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 384 - v.len()];
    out.extend_from_slice(v);
    out
}

#[test]
fn the_vector_file_has_every_value_at_its_expected_width() {
    let v = vectors();
    for name in ["N", "A", "B", "v", "S"] {
        assert_eq!(v[name].len(), 384, "{name}");
    }
    for name in ["k", "x", "u", "K", "M1"] {
        assert_eq!(v[name].len(), 64, "{name}");
    }
    assert_eq!(v["g"], [5]);
}

#[test]
fn hap_vectors_match_for_both_sides() {
    let v = vectors();
    let (user, password) = (b"alice".as_slice(), b"password123".as_slice());

    // The intermediate values that the public API does not show are checked from the formulas, so
    // the vectors still pin them down: k, x and u, and K = H(S).
    let k = sha512(&[&N_3072, &pad384(&[G])]);
    assert_eq!(k, v["k"], "k");
    let x = sha512(&[&v["s"], &sha512(&[user, b":", password])]);
    assert_eq!(x, v["x"], "x");
    let u = sha512(&[&pad384(&v["A"]), &pad384(&v["B"])]);
    assert_eq!(u, v["u"], "u");
    assert_eq!(sha512(&[&v["S"]]), v["K"], "K = H(S)");

    // Client: A from a; M1 and K from B (which also proves S, u and x on that side).
    let client = SrpClient::with_private(&v["a"]);
    assert_eq!(client.public(), v["A"], "A");
    let proof = client.process(user, password, &v["s"], &v["B"]).unwrap();
    assert_eq!(proof.m1().to_vec(), v["M1"], "M1");

    // Server: B from b and the verifier (v is g^x, so B proves v and k), then M1 and K from A.
    let server = SrpServer::with_private(user, password, &v["s"], &v["b"]);
    assert_eq!(server.public(), v["B"], "B");
    let (server_key, m2) = server.verify_client(&v["A"], &v["M1"]).unwrap();
    assert_eq!(server_key.as_bytes(), v["K"].as_slice(), "server K");

    // M2 = H(A | M1 | K) checks on both sides.
    assert_eq!(m2.to_vec(), sha512(&[&v["A"], &v["M1"], &v["K"]]), "M2");
    let client_key = proof.verify_server(&m2).unwrap();
    assert_eq!(client_key.as_bytes(), v["K"].as_slice(), "client K");
}

#[test]
fn n_3072_matches_rfc_5054_appendix_a() {
    // An independent copy, typed from RFC 5054 appendix A, the 3072-bit group.
    let rfc = "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74\
020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F14374FE1356D\
6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7EDEE386BFB5A899FA5\
AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8\
FD24CF5F83655D23DCA3AD961C62F356208552BB9ED529077096966D670C354E4ABC9804\
F1746C08CA18217C32905E462E36CE3BE39E772C180E86039B2783A2EC07A28FB5C55DF0\
6F4C52C9DE2BCBF6955817183995497CEA956AE515D2261898FA051015728E5A8AAAC42D\
AD33170D04507A33A85521ABDF1CBA64ECFB850458DBEF0A8AEA71575D060C7DB3970F85\
A6E1E4C7ABF5AE8CDB0933D71E8C94E04A25619DCEE3D2261AD2EE6BF12FFA06D98A0864\
D87602733EC86A64521F2B18177B200CBBE117577A615D6C770988C0BAD946E208E24FA0\
74E5AB3143DB5BFCE0FD108E4B82D120A93AD2CAFFFFFFFFFFFFFFFF";
    assert_eq!(N_3072.to_vec(), hex(rfc));
    assert_eq!(N_3072.to_vec(), vectors()["N"]);
    assert_eq!(G, 5);
}

#[test]
fn random_client_and_server_agree_on_k() {
    let client = SrpClient::new(&FixedRandom::new(1));
    let server = SrpServer::new(&FixedRandom::new(100), b"Pair-Setup", b"3939");
    assert_eq!(server.salt().len(), 16);
    assert_eq!(client.public().len(), 384);
    assert_eq!(server.public().len(), 384);
    let proof = client
        .process(b"Pair-Setup", b"3939", server.salt(), &server.public())
        .unwrap();
    let (server_key, m2) = server.verify_client(&client.public(), &proof.m1()).unwrap();
    let client_key = proof.verify_server(&m2).unwrap();
    assert_eq!(client_key, server_key);
    assert_eq!(client_key.as_bytes().len(), 64);
}

#[test]
fn a_wrong_password_is_a_bad_proof_and_a_wrong_m2_is_too() {
    let client = SrpClient::new(&FixedRandom::new(1));
    let server = SrpServer::new(&FixedRandom::new(100), b"Pair-Setup", b"3939");
    let proof = client
        .process(b"Pair-Setup", b"0000", server.salt(), &server.public())
        .unwrap();
    assert_eq!(
        server
            .verify_client(&client.public(), &proof.m1())
            .unwrap_err(),
        SrpError::BadProof
    );

    // A proof of the right length but wrong content fails on the client too.
    let good = client
        .process(b"Pair-Setup", b"3939", server.salt(), &server.public())
        .unwrap();
    assert_eq!(
        good.verify_server(&[7u8; 64]).unwrap_err(),
        SrpError::BadProof
    );
    let again = client
        .process(b"Pair-Setup", b"3939", server.salt(), &server.public())
        .unwrap();
    assert_eq!(
        again.verify_server(&[7u8; 63]).unwrap_err(),
        SrpError::Length("M2")
    );
}

#[test]
fn bad_public_keys_are_refused_and_a_short_one_is_accepted() {
    let client = SrpClient::new(&FixedRandom::new(1));
    let server = SrpServer::new(&FixedRandom::new(100), b"u", b"p");
    let salt = server.salt().to_vec();
    let process = |b: &[u8]| client.process(b"u", b"p", &salt, b).map(|_| ());

    assert_eq!(process(&[0u8; 384]), Err(SrpError::BadPublic));
    assert_eq!(process(&[]), Err(SrpError::BadPublic));
    assert_eq!(process(&N_3072), Err(SrpError::BadPublic));
    assert_eq!(
        process(&[1u8; 385]),
        Err(SrpError::Length("the server's public key"))
    );

    // 383 bytes: the leading zero byte of B was dropped on the wire.
    let mut short = vec![0x01u8];
    short.extend(std::iter::repeat_n(0xAB, 382));
    assert_eq!(short.len(), 383);
    assert_eq!(process(&short), Ok(()));
    // The same value written with its zero byte is the same B.
    let padded = pad384(&short);
    assert_eq!(process(&padded), Ok(()));

    // The server refuses the same kinds of A.
    let m1 = [0u8; 64];
    assert_eq!(
        server.verify_client(&[0u8; 384], &m1).unwrap_err(),
        SrpError::BadPublic
    );
    assert_eq!(
        server.verify_client(&N_3072, &m1).unwrap_err(),
        SrpError::BadPublic
    );
    assert_eq!(
        server.verify_client(&[1u8; 385], &m1).unwrap_err(),
        SrpError::Length("the client's public key")
    );
}

#[test]
fn debug_output_shows_no_key_bytes() {
    let client = SrpClient::with_private(&[0x42; 32]);
    let server = SrpServer::with_private(b"u", b"p", &[0x17; 16], &[0x99; 32]);
    let proof = client
        .process(b"u", b"p", server.salt(), &server.public())
        .unwrap();
    let shown = [
        format!("{client:?}"),
        format!("{server:?}"),
        format!("{proof:?}"),
        format!("{:?}", SessionKey::from_bytes(vec![0xEE; 64])),
    ];
    for s in &shown {
        assert!(
            !s.contains("42") && !s.to_lowercase().contains("ee") && !s.contains("99"),
            "{s}"
        );
        assert!(s.ends_with("(..)"), "{s}");
    }
}

/// Run with `--release`: `SrpClient::new` plus `process` should take under 100 ms on the M1.
#[test]
#[ignore = "timing only; run with --release"]
fn srp_speed() {
    let server = SrpServer::new(&FixedRandom::new(100), b"Pair-Setup", b"3939");
    let start = std::time::Instant::now();
    let client = SrpClient::new(&FixedRandom::new(1));
    client
        .process(b"Pair-Setup", b"3939", server.salt(), &server.public())
        .unwrap();
    let took = start.elapsed();
    println!("SrpClient::new + process: {took:?}");
    assert!(took.as_millis() < 100, "{took:?}");
}
