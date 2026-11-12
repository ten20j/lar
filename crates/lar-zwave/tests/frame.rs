//! Tests for Serial API frames and the decoder (card FR).

use lar_zwave::serial::frame::{ACK, CAN, Decoder, Frame, FrameType, NAK, SOF, Token};

fn drain(d: &mut Decoder) -> Vec<Token> {
    std::iter::from_fn(|| d.next_token()).collect()
}

/// A Get Version request, byte for byte: 0xFF ^ 03 ^ 00 ^ 15 = 0xE9.
const GET_VERSION: [u8; 5] = [0x01, 0x03, 0x00, 0x15, 0xE9];

#[test]
fn get_version_encodes_exactly() {
    assert_eq!(Frame::request(0x15, vec![]).encode(), GET_VERSION);
}

#[test]
fn a_response_with_payload_encodes_type_and_checksum() {
    let f = Frame {
        kind: FrameType::Response,
        func: 0x20,
        payload: vec![0xAA, 0xBB, 0xCC, 0xDD, 0x01],
    };
    let bytes = f.encode();
    assert_eq!(&bytes[..4], &[SOF, 0x08, 0x01, 0x20]);
    let x = bytes[1..bytes.len() - 1].iter().fold(0xFFu8, |a, b| a ^ b);
    assert_eq!(*bytes.last().unwrap(), x);
}

#[test]
fn single_bytes_are_ack_nak_can() {
    let mut d = Decoder::default();
    d.push(&[ACK, NAK, CAN]);
    assert_eq!(drain(&mut d), vec![Token::Ack, Token::Nak, Token::Can]);
    assert_eq!(d.skipped(), 0);
}

#[test]
fn a_frame_split_over_three_pushes() {
    let mut d = Decoder::default();
    d.push(&GET_VERSION[..1]);
    assert_eq!(d.next_token(), None);
    assert!(d.has_partial());
    d.push(&GET_VERSION[1..3]);
    assert_eq!(d.next_token(), None);
    assert!(d.has_partial());
    d.push(&GET_VERSION[3..]);
    assert_eq!(
        d.next_token(),
        Some(Token::Frame(Frame::request(0x15, vec![])))
    );
    assert!(!d.has_partial());
    assert_eq!(d.next_token(), None);
}

#[test]
fn two_frames_in_one_push() {
    let second = Frame {
        kind: FrameType::Response,
        func: 0x15,
        payload: b"Z-Wave 7.21\0\x07".to_vec(),
    };
    let mut bytes = GET_VERSION.to_vec();
    bytes.push(ACK);
    bytes.extend(second.encode());
    let mut d = Decoder::default();
    d.push(&bytes);
    assert_eq!(
        drain(&mut d),
        vec![
            Token::Frame(Frame::request(0x15, vec![])),
            Token::Ack,
            Token::Frame(second)
        ]
    );
}

#[test]
fn garbage_before_a_sof_is_skipped_and_counted() {
    let mut d = Decoder::default();
    d.push(&[0x55, 0xAA, 0x00]);
    d.push(&GET_VERSION);
    assert_eq!(
        drain(&mut d),
        vec![Token::Frame(Frame::request(0x15, vec![]))]
    );
    assert_eq!(d.skipped(), 3);
}

#[test]
fn a_bad_checksum_is_reported_and_the_next_frame_still_decodes() {
    let mut bad = GET_VERSION;
    bad[4] ^= 0x01;
    let mut d = Decoder::default();
    d.push(&bad);
    d.push(&GET_VERSION);
    assert_eq!(
        drain(&mut d),
        vec![
            Token::BadChecksum,
            Token::Frame(Frame::request(0x15, vec![]))
        ]
    );
}

#[test]
fn a_len_below_three_is_skipped() {
    let mut d = Decoder::default();
    // SOF with LEN 2 is noise; the real frame follows at once.
    d.push(&[SOF, 0x02]);
    d.push(&GET_VERSION);
    assert_eq!(
        drain(&mut d),
        vec![Token::Frame(Frame::request(0x15, vec![]))]
    );
    // The SOF and the LEN byte that followed it.
    assert_eq!(d.skipped(), 2);
}

#[test]
fn a_good_checksum_on_an_impossible_type_is_noise() {
    // TYPE 0x07 is neither request nor response; the checksum is right, so only TYPE tells.
    let mut raw = vec![SOF, 0x03, 0x07, 0x15];
    raw.push(raw[1..].iter().fold(0xFFu8, |a, b| a ^ b));
    let mut d = Decoder::default();
    d.push(&raw);
    d.push(&GET_VERSION);
    let tokens = drain(&mut d);
    assert_eq!(
        tokens.last(),
        Some(&Token::Frame(Frame::request(0x15, vec![])))
    );
    assert!(d.skipped() >= 1);
}

#[test]
fn clear_partial_forgets_half_a_frame() {
    let mut d = Decoder::default();
    d.push(&GET_VERSION[..3]);
    assert!(d.has_partial());
    d.clear_partial();
    assert!(!d.has_partial());
    d.push(&GET_VERSION);
    assert_eq!(
        d.next_token(),
        Some(Token::Frame(Frame::request(0x15, vec![])))
    );
}

#[test]
fn clear_partial_keeps_a_complete_frame() {
    let mut d = Decoder::default();
    d.push(&GET_VERSION);
    d.clear_partial();
    assert!(d.next_token().is_some());
}

#[test]
fn encode_then_decode_round_trips() {
    for n in [0usize, 1, 50, 252] {
        let f = Frame {
            kind: FrameType::Response,
            func: 0x13,
            payload: (0..n).map(|i| i as u8).collect(),
        };
        let mut d = Decoder::default();
        d.push(&f.encode());
        assert_eq!(d.next_token(), Some(Token::Frame(f)));
    }
}

#[test]
fn an_oversize_payload_is_cut_not_a_panic() {
    let f = Frame::request(0x13, vec![7; 400]);
    let mut d = Decoder::default();
    d.push(&f.encode());
    match d.next_token() {
        Some(Token::Frame(g)) => assert_eq!(g.payload.len(), 252),
        other => panic!("{other:?}"),
    }
}

#[test]
fn random_bytes_never_panic() {
    // A cheap deterministic stream; the point is only that nothing panics or loops.
    let mut x: u32 = 12345;
    let mut d = Decoder::default();
    for _ in 0..2000 {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        d.push(&[(x >> 24) as u8]);
        while d.next_token().is_some() {}
        d.has_partial();
    }
}
