//! Transient pair-setup, messages M1 to M4, client against server.

use lar_hap::pairing::{PairingError, TRANSIENT_PIN, TransientClient, TransientServer};
use lar_hap::tlv8::{ErrorCode, Tlv8, tag};
use lar_hap::{FixedRandom, SessionKey};

/// Runs M1 to M4 and returns the client's K, the server's K and the wire messages.
fn exchange() -> (SessionKey, SessionKey, [Vec<u8>; 4]) {
    let mut client = TransientClient::new();
    let mut server = TransientServer::new(TRANSIENT_PIN);
    let m1 = client.m1();
    let m2 = server.m2(&m1, &FixedRandom::new(100)).unwrap();
    let m3 = client.m3(&m2, &FixedRandom::new(1)).unwrap();
    let (m4, server_key) = server.m4(&m3);
    let client_key = client.finish(&m4).unwrap();
    (client_key, server_key.unwrap(), [m1, m2, m3, m4])
}

#[test]
fn m1_is_exactly_method_state_flags() {
    let mut client = TransientClient::new();
    assert_eq!(
        client.m1(),
        [0x00, 0x01, 0x00, 0x06, 0x01, 0x01, 0x13, 0x01, 0x10]
    );
}

#[test]
fn a_full_exchange_gives_both_sides_the_same_k() {
    let (client_key, server_key, [_, m2, m3, m4]) = exchange();
    assert_eq!(client_key, server_key);
    assert_eq!(client_key.as_bytes().len(), 64);

    // M2 = State 2, Salt (16), PublicKey B (384 = 255 + 129).
    let m2 = Tlv8::decode(&m2).unwrap();
    assert_eq!(m2.state(), Some(2));
    assert_eq!(m2.get(tag::SALT).map(<[u8]>::len), Some(16));
    assert_eq!(m2.get(tag::PUBLIC_KEY).map(<[u8]>::len), Some(384));

    // M3 goes out as State 3, then A as 255 + 129 bytes, then the 64-byte proof.
    assert_eq!(m3[..3], [0x06, 0x01, 0x03]);
    assert_eq!(m3[3..5], [0x03, 0xFF]);
    assert_eq!(m3[5 + 255..5 + 255 + 2], [0x03, 0x81]);
    let m3 = Tlv8::decode(&m3).unwrap();
    assert_eq!(m3.get(tag::PUBLIC_KEY).map(<[u8]>::len), Some(384));
    assert_eq!(m3.get(tag::PROOF).map(<[u8]>::len), Some(64));

    let m4 = Tlv8::decode(&m4).unwrap();
    assert_eq!(m4.state(), Some(4));
    assert_eq!(m4.get(tag::PROOF).map(<[u8]>::len), Some(64));
}

#[test]
fn an_error_in_m2_is_refused_with_its_code() {
    let mut client = TransientClient::new();
    client.m1();
    let err = client
        .m3(&[0x07, 0x01, 0x02], &FixedRandom::new(1))
        .unwrap_err();
    assert_eq!(err, PairingError::Refused(ErrorCode::Authentication));
}

#[test]
fn an_m4_with_a_changed_proof_is_a_bad_proof() {
    let mut client = TransientClient::new();
    let mut server = TransientServer::new(TRANSIENT_PIN);
    let m1 = client.m1();
    let m2 = server.m2(&m1, &FixedRandom::new(100)).unwrap();
    let m3 = client.m3(&m2, &FixedRandom::new(1)).unwrap();
    let (m4, _) = server.m4(&m3);
    let tlv = Tlv8::decode(&m4).unwrap();
    let mut proof = tlv.get(tag::PROOF).unwrap().to_vec();
    proof[10] ^= 0x01;
    let bad = Tlv8::new()
        .with(tag::STATE, [4u8])
        .with(tag::PROOF, proof)
        .encode();
    assert_eq!(client.finish(&bad).unwrap_err(), PairingError::BadProof);
}

#[test]
fn steps_out_of_order_are_refused() {
    let mut client = TransientClient::new();
    assert_eq!(
        client.finish(&[0x06, 0x01, 0x04]).unwrap_err(),
        PairingError::OutOfOrder
    );
    assert_eq!(
        client
            .m3(&[0x06, 0x01, 0x02], &FixedRandom::new(1))
            .unwrap_err(),
        PairingError::OutOfOrder
    );
    client.m1();
    // M2 with State 4 is the wrong message at this point.
    let wrong = Tlv8::new().with(tag::STATE, [4u8]).encode();
    assert_eq!(
        client.m3(&wrong, &FixedRandom::new(1)).unwrap_err(),
        PairingError::OutOfOrder
    );
    // Cut-short bytes are malformed, not a panic.
    assert!(matches!(
        client.m3(&[0x06, 0x05, 0x02], &FixedRandom::new(1)),
        Err(PairingError::Malformed(_))
    ));
    // An M2 without the salt and key is malformed too.
    let bare = Tlv8::new().with(tag::STATE, [2u8]).encode();
    assert!(matches!(
        client.m3(&bare, &FixedRandom::new(1)),
        Err(PairingError::Malformed(_))
    ));
}

#[test]
fn a_server_given_a_wrong_m1_proof_answers_error_2_and_no_key() {
    let mut client = TransientClient::new();
    let mut server = TransientServer::new(TRANSIENT_PIN);
    let m1 = client.m1();
    let m2 = server.m2(&m1, &FixedRandom::new(100)).unwrap();
    let m3 = Tlv8::decode(&client.m3(&m2, &FixedRandom::new(1)).unwrap()).unwrap();
    let mut proof = m3.get(tag::PROOF).unwrap().to_vec();
    proof[0] ^= 0xFF;
    let bad = Tlv8::new()
        .with(tag::STATE, [3u8])
        .with(tag::PUBLIC_KEY, m3.get(tag::PUBLIC_KEY).unwrap())
        .with(tag::PROOF, proof)
        .encode();
    let (m4, key) = server.m4(&bad);
    assert!(key.is_none());
    assert_eq!(m4, [0x06, 0x01, 0x04, 0x07, 0x01, 0x02]);
    assert_eq!(
        client.finish(&m4).unwrap_err(),
        PairingError::Refused(ErrorCode::Authentication)
    );
}

#[test]
fn a_client_with_the_wrong_pin_is_refused() {
    let mut client = TransientClient::new();
    let mut server = TransientServer::new("1234");
    let m1 = client.m1();
    let m2 = server.m2(&m1, &FixedRandom::new(100)).unwrap();
    let m3 = client.m3(&m2, &FixedRandom::new(1)).unwrap();
    let (_, key) = server.m4(&m3);
    assert!(key.is_none());
}

#[test]
fn debug_output_of_the_pairing_types_shows_no_key_bytes() {
    let mut client = TransientClient::new();
    let mut server = TransientServer::new(TRANSIENT_PIN);
    let m1 = client.m1();
    let m2 = server.m2(&m1, &FixedRandom::new(100)).unwrap();
    let shown_server = format!("{server:?}");
    let m3 = client.m3(&m2, &FixedRandom::new(1)).unwrap();
    let shown_client = format!("{client:?}");
    let (m4, key) = server.m4(&m3);
    let key = key.unwrap();
    client.finish(&m4).unwrap();
    for s in [&shown_client, &shown_server, &format!("{key:?}")] {
        assert!(!s.contains('['), "no byte lists in {s}");
        assert!(!s.contains("2, 3, 4"), "{s}");
    }
    assert!(shown_client.contains("SrpClient(..)"), "{shown_client}");
    assert!(
        shown_client.contains("SrpClientProof(..)"),
        "{shown_client}"
    );
    assert!(shown_server.contains("SrpServer(..)"), "{shown_server}");
}
