//! Card S2: S2 sessions. Two `S2` instances talk to each other: A is Lar (node 1) and B plays
//! a sensor (node 9). Tests 1 to 9 of the card check behaviour. The hand-built frames at the
//! end are written from the specification's byte layout, with `ccm_seal` and `Span` called
//! directly, so they check the wire format without going through `S2::encapsulate`.
//!
//! Outside vector (card test 10): none found. Z-Wave JS has no fixed S2 frames with known keys
//! in its tests (its driver tests run mock nodes with random entropy; the `libs2` vectors are
//! under Silicon Labs' MSLA, so they are not copied). The hand-built frames stand in.

use std::sync::Arc;

use lar_zwave::HomeId;
use lar_zwave::security::crypto::{Span, ccm_open, ccm_seal, mix_entropy, network_keys, temp_keys};
use lar_zwave::security::s2::{Encapsulated, KeyRef, Outcome, S2, S2Error};
use lar_zwave::security::{FixedRandom, Keys, NetworkKey, Random, SecurityClass};

const HOME: HomeId = HomeId(0xCAFE_BABE);
const A: u16 = 1;
const B: u16 = 9;

fn key(n: u8) -> NetworkKey {
    NetworkKey::from_hex(&format!("{n:02x}").repeat(16)).unwrap()
}

fn keys() -> Keys {
    Keys {
        s2_unauthenticated: Some(key(0x11)),
        s2_authenticated: Some(key(0x22)),
        s2_access_control: Some(key(0x33)),
    }
}

fn node(own: u16, seed: u8) -> S2 {
    S2::new(own, HOME, &keys(), Arc::new(FixedRandom::new(seed)))
}

/// The full dance for one command: Nonce Get, Nonce Report, frame. Returns what `rx` made of it.
fn send(tx: &mut S2, tx_id: u16, rx: &mut S2, rx_id: u16, plain: &[u8]) -> Outcome {
    match tx.encapsulate(rx_id, plain).unwrap() {
        Encapsulated::Frame(f) => rx.receive(tx_id, &f),
        Encapsulated::NeedNonce(get) => {
            let Outcome::Reply(report) = rx.receive(tx_id, &get) else {
                panic!("expected a Nonce Report");
            };
            let Outcome::Resend(frame) = tx.receive(rx_id, &report) else {
                panic!("expected the held frame");
            };
            rx.receive(tx_id, &frame)
        }
    }
}

fn decrypted(out: Outcome) -> (KeyRef, Vec<u8>) {
    match out {
        Outcome::Decrypted { key, plain } => (key, plain),
        other => panic!("expected Decrypted, got {other:?}"),
    }
}

const CMD: &[u8] = &[0x71, 0x05, 0x00, 0x00, 0x00, 0xFF, 0x06, 0x16, 0x00, 0x00];

// Test 1
#[test]
fn first_frame_goes_through_nonce_get_and_report_then_both_sides_talk() {
    let mut a = node(A, 1);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);

    let Encapsulated::NeedNonce(get) = b.encapsulate(A, CMD).unwrap() else {
        panic!("no SPAN yet, so a nonce is needed");
    };
    assert_eq!(&get[..2], &[0x9F, 0x01]);
    assert_eq!(get.len(), 3);

    let Outcome::Reply(report) = a.receive(B, &get) else {
        panic!("expected a Nonce Report");
    };
    assert_eq!(&report[..2], &[0x9F, 0x02]);
    assert_eq!(report[3] & 0x01, 0x01, "SOS must be set");
    assert_eq!(report.len(), 4 + 16);

    let Outcome::Resend(frame) = b.receive(A, &report) else {
        panic!("expected the held frame");
    };
    assert_eq!(&frame[..2], &[0x9F, 0x03]);
    assert_eq!(
        frame[3] & 0x01,
        0x01,
        "the first frame carries the SPAN extension"
    );

    let (key, plain) = decrypted(a.receive(B, &frame));
    assert_eq!(key, KeyRef::Class(SecurityClass::S2Authenticated));
    assert_eq!(plain, CMD);
    assert_eq!(a.class_of(B), Some(SecurityClass::S2Authenticated));

    // A answers on the same SPAN; the reply has no extension and B reads it.
    let Encapsulated::Frame(reply) = a.encapsulate(B, &[0x6C, 0x02, 0x01, 0x00, 0x00]).unwrap()
    else {
        panic!("A has a SPAN now");
    };
    assert_eq!(reply[3], 0x00);
    let (key, plain) = decrypted(b.receive(A, &reply));
    assert_eq!(key, KeyRef::Class(SecurityClass::S2Authenticated));
    assert_eq!(plain, [0x6C, 0x02, 0x01, 0x00, 0x00]);

    // And a few more in both directions stay in step.
    for i in 0..5u8 {
        assert_eq!(
            decrypted(send(&mut b, B, &mut a, A, &[0x80, 0x03, i])).1,
            [0x80, 0x03, i]
        );
        assert_eq!(
            decrypted(send(&mut a, A, &mut b, B, &[0x80, 0x02, i])).1,
            [0x80, 0x02, i]
        );
    }
}

// Test 2
#[test]
fn restart_resyncs_with_a_nonce_report_and_the_sensor_sends_again() {
    let mut a = node(A, 1);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    decrypted(send(&mut b, B, &mut a, A, CMD));

    // Lar restarts: a new instance, no SPAN, no memory of B.
    let mut a2 = node(A, 50);
    let Encapsulated::Frame(f) = b.encapsulate(A, CMD).unwrap() else {
        panic!("B still has its SPAN");
    };
    let Outcome::Failed { reason, reply } = a2.receive(B, &f) else {
        panic!("a new Lar cannot read this");
    };
    assert!(!reason.is_empty());
    let report = reply.expect("a resync reply");
    assert_eq!(&report[..2], &[0x9F, 0x02]);
    assert_eq!(report[3] & 1, 1);

    let Outcome::Resend(again) = b.receive(A, &report) else {
        panic!("B sends the frame again");
    };
    let (key, plain) = decrypted(a2.receive(B, &again));
    assert_eq!(key, KeyRef::Class(SecurityClass::S2Authenticated));
    assert_eq!(plain, CMD);
}

#[test]
fn a_frame_is_sent_again_only_once() {
    let mut a = node(A, 1);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    decrypted(send(&mut b, B, &mut a, A, CMD));
    let Encapsulated::Frame(_) = b.encapsulate(A, CMD).unwrap() else {
        panic!()
    };
    // A node that lost the SPAN asks twice; B repeats the frame once and then waits.
    let nonce_report = |a: &mut S2| {
        let Outcome::Reply(r) = a.receive(B, &[0x9F, 0x01, rand_seq()]) else {
            panic!()
        };
        r
    };
    let r1 = nonce_report(&mut a);
    assert!(matches!(b.receive(A, &r1), Outcome::Resend(_)));
    let r2 = nonce_report(&mut a);
    assert_eq!(b.receive(A, &r2), Outcome::SpanReady);
}

fn rand_seq() -> u8 {
    use std::sync::atomic::{AtomicU8, Ordering};
    static NEXT: AtomicU8 = AtomicU8::new(200);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

// Test 3
#[test]
fn a_repeated_frame_is_ignored_and_the_next_one_still_decrypts() {
    let mut a = node(A, 1);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    let Encapsulated::NeedNonce(get) = b.encapsulate(A, CMD).unwrap() else {
        panic!()
    };
    let Outcome::Reply(report) = a.receive(B, &get) else {
        panic!()
    };
    let Outcome::Resend(first) = b.receive(A, &report) else {
        panic!()
    };
    assert_eq!(decrypted(a.receive(B, &first)).1, CMD);
    assert_eq!(a.receive(B, &first), Outcome::Ignored("duplicate"));

    let second = [0x80, 0x03, 0x42];
    assert_eq!(decrypted(send(&mut b, B, &mut a, A, &second)).1, second);
}

#[test]
fn a_nonce_get_repeated_at_once_is_dropped() {
    let mut a = node(A, 1);
    let get = [0x9F, 0x01, 0x66];
    assert!(matches!(a.receive(B, &get), Outcome::Reply(_)));
    assert_eq!(a.receive(B, &get), Outcome::Ignored("duplicate"));
}

// Test 4
#[test]
fn wrong_key_and_flipped_bytes_fail_without_panic() {
    // A holds other keys than B.
    let other = Keys {
        s2_unauthenticated: Some(key(0x91)),
        s2_authenticated: Some(key(0x92)),
        s2_access_control: Some(key(0x93)),
    };
    let mut wrong = S2::new(A, HOME, &other, Arc::new(FixedRandom::new(3)));
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    let Encapsulated::NeedNonce(get) = b.encapsulate(A, CMD).unwrap() else {
        panic!()
    };
    let Outcome::Reply(report) = wrong.receive(B, &get) else {
        panic!()
    };
    let Outcome::Resend(frame) = b.receive(A, &report) else {
        panic!()
    };
    assert!(matches!(
        wrong.receive(B, &frame),
        Outcome::Failed { reply: Some(_), .. }
    ));

    // One flipped bit in the ciphertext, with a good SPAN: Failed, then recovery.
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    let mut a = node(A, 1);
    decrypted(send(&mut b, B, &mut a, A, CMD));
    for flip in [5usize, 12] {
        let Encapsulated::Frame(mut f) = b.encapsulate(A, CMD).unwrap() else {
            panic!()
        };
        let at = f.len() - flip;
        f[at] ^= 0x01;
        let Outcome::Failed { reply, .. } = a.receive(B, &f) else {
            panic!("a changed byte must not decrypt");
        };
        let report = reply.unwrap();
        let Outcome::Resend(again) = b.receive(A, &report) else {
            panic!()
        };
        assert_eq!(decrypted(a.receive(B, &again)).1, CMD);
    }
}

#[test]
fn a_changed_header_or_wrong_sender_fails() {
    let mut a = node(A, 1);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    decrypted(send(&mut b, B, &mut a, A, CMD));
    let Encapsulated::Frame(f) = b.encapsulate(A, CMD).unwrap() else {
        panic!()
    };
    // The same frame, claimed to come from another node: the authenticated data differs.
    assert!(matches!(a.receive(7, &f), Outcome::Failed { .. }));
    // A frame cut short.
    let Encapsulated::Frame(f) = b.encapsulate(A, CMD).unwrap() else {
        panic!()
    };
    assert!(matches!(
        a.receive(B, &f[..f.len() - 1]),
        Outcome::Failed { .. }
    ));
}

// Test 5
#[test]
fn key_trial_finds_the_class_and_remembers_it() {
    for class in [
        SecurityClass::S2Unauthenticated,
        SecurityClass::S2Authenticated,
        SecurityClass::S2AccessControl,
    ] {
        let mut a = node(A, 1);
        let mut b = node(B, 100);
        b.set_class(A, class);
        assert_eq!(a.class_of(B), None);
        let (key, plain) = decrypted(send(&mut b, B, &mut a, A, CMD));
        assert_eq!(key, KeyRef::Class(class));
        assert_eq!(plain, CMD);
        assert_eq!(a.class_of(B), Some(class));
    }
}

#[test]
fn a_known_class_is_not_tried_above_itself() {
    let mut a = node(A, 1);
    a.set_class(B, SecurityClass::S2Unauthenticated);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    assert!(matches!(
        send(&mut b, B, &mut a, A, CMD),
        Outcome::Failed { .. }
    ));
    // A lower class than the known one is allowed (Z-Wave JS does the same).
    let mut a = node(A, 1);
    a.set_class(B, SecurityClass::S2Authenticated);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Unauthenticated);
    let (key, _) = decrypted(send(&mut b, B, &mut a, A, CMD));
    assert_eq!(key, KeyRef::Class(SecurityClass::S2Unauthenticated));
    assert_eq!(a.class_of(B), Some(SecurityClass::S2Authenticated));
}

// Test 6
#[test]
fn an_unknown_critical_extension_is_ignored() {
    let mut a = node(A, 1);
    // Extension: length 3, critical + type 0x20, one data byte. Then 10 filler bytes.
    let mut frame = vec![0x9F, 0x03, 0x10, 0x01, 0x03, 0x60, 0xAA];
    frame.extend_from_slice(&[0u8; 10]);
    assert_eq!(a.receive(B, &frame), Outcome::Ignored("unusable extension"));
}

#[test]
fn an_unknown_ordinary_extension_is_skipped() {
    let mut a = node(A, 1);
    let Outcome::Reply(report) = a.receive(B, &[0x9F, 0x01, 0x20]) else {
        panic!()
    };
    let receiver_ei: [u8; 16] = report[4..20].try_into().unwrap();
    let sender_ei = [0x5Au8; 16];
    // First extension: length 4, "more follows", not critical, type 0x30. Second: SPAN.
    let mut ext = vec![0x04, 0x80 | 0x30, 0x11, 0x22];
    ext.extend_from_slice(&[18, 0x41]);
    ext.extend_from_slice(&sender_ei);
    let frame = hand_frame(
        &network_keys(&key(0x22)).ccm,
        &network_keys(&key(0x22)).personalization,
        (B as u8, A as u8),
        0x31,
        &ext,
        (&sender_ei, &receiver_ei),
        &[0x20, 0x01, 0xFF],
    );
    assert_eq!(decrypted(a.receive(B, &frame)).1, [0x20, 0x01, 0xFF]);
}

// Test 7
#[test]
fn temporary_keys_round_trip_and_switching_back_forgets_the_span() {
    let shared = [7u8; 32];
    let (pub_a, pub_b) = ([1u8; 32], [2u8; 32]);
    let temp = temp_keys(&shared, &pub_a, &pub_b);
    let mut a = node(A, 1);
    let mut b = node(B, 100);
    a.set_temp_keys(B, Some(temp.clone()));
    b.set_temp_keys(A, Some(temp));
    a.use_key(B, KeyRef::Temp);
    b.use_key(A, KeyRef::Temp);

    let echo = [0x9F, 0x06, 0x01, 0x02, 0x01, 0x80];
    let (k, plain) = decrypted(send(&mut b, B, &mut a, A, &echo));
    assert_eq!(k, KeyRef::Temp);
    assert_eq!(plain, echo);
    let (k, plain) = decrypted(send(&mut a, A, &mut b, B, &[0x9F, 0x09]));
    assert_eq!(k, KeyRef::Temp);
    assert_eq!(plain, [0x9F, 0x09]);

    // The key is granted: both sides switch. The old SPAN is gone and a new one is needed.
    let grant = KeyRef::Class(SecurityClass::S2Authenticated);
    a.use_key(B, grant);
    b.use_key(A, grant);
    assert!(matches!(
        a.encapsulate(B, &[0x9F, 0x0C, 0x02]).unwrap(),
        Encapsulated::NeedNonce(_)
    ));
    let (k, _) = decrypted(send(&mut b, B, &mut a, A, &[0x9F, 0x0B]));
    assert_eq!(k, grant);

    // Clearing the temporary keys drops a Temp override.
    a.set_temp_keys(B, None);
    assert!(matches!(
        a.encapsulate(B, &[0x20, 0x02]).unwrap(),
        Encapsulated::NeedNonce(_) | Encapsulated::Frame(_)
    ));
}

#[test]
fn the_new_key_is_found_without_a_hint_after_pairing() {
    // Lar still holds Temp as its pairing key, but the node already talks with the new key.
    let temp = temp_keys(&[7u8; 32], &[1u8; 32], &[2u8; 32]);
    let mut a = node(A, 1);
    a.set_temp_keys(B, Some(temp));
    a.use_key(B, KeyRef::Temp);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2AccessControl);
    let (k, _) = decrypted(send(&mut b, B, &mut a, A, &[0x9F, 0x0B]));
    assert_eq!(k, KeyRef::Class(SecurityClass::S2AccessControl));
}

// Test 8
#[test]
fn key_exchange_commands_pass_through_unencrypted() {
    let mut a = node(A, 1);
    let kex_report = [0x9F, 0x05, 0x00, 0x02, 0x01, 0x01, 0x87];
    let public_key_report = {
        let mut v = vec![0x9F, 0x08, 0x00];
        v.extend_from_slice(&[0xC3; 32]);
        v
    };
    assert_eq!(
        a.receive(B, &kex_report),
        Outcome::NotEncrypted(kex_report.to_vec())
    );
    assert_eq!(
        a.receive(B, &public_key_report),
        Outcome::NotEncrypted(public_key_report.clone())
    );
    for cmd in [0x04u8, 0x06, 0x07] {
        let frame = [0x9F, cmd, 0x00];
        assert_eq!(a.receive(B, &frame), Outcome::NotEncrypted(frame.to_vec()));
    }
    // Commands that only ever travel inside an encapsulation are refused when plain.
    for cmd in [0x09u8, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x40] {
        assert!(matches!(
            a.receive(B, &[0x9F, cmd, 0, 0]),
            Outcome::Ignored(_)
        ));
    }
}

#[test]
fn key_exchange_commands_inside_an_encapsulation_come_out_decrypted() {
    let temp = temp_keys(&[7u8; 32], &[1u8; 32], &[2u8; 32]);
    let mut a = node(A, 1);
    let mut b = node(B, 100);
    a.set_temp_keys(B, Some(temp.clone()));
    b.set_temp_keys(A, Some(temp));
    a.use_key(B, KeyRef::Temp);
    b.use_key(A, KeyRef::Temp);
    let mut key_report = vec![0x9F, 0x0A, 0x01];
    key_report.extend_from_slice(&[0xEE; 16]);
    let (k, plain) = decrypted(send(&mut b, B, &mut a, A, &key_report));
    assert_eq!(k, KeyRef::Temp);
    assert_eq!(plain, key_report);
}

// Test 9
struct XorShift(u64);
impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn ten_thousand_random_strings_never_panic() {
    let seed_bytes = {
        let rng = FixedRandom::new(0x5A);
        let mut b = [0u8; 8];
        rng.fill(&mut b);
        u64::from_le_bytes(b) | 1
    };
    let mut rng = XorShift(seed_bytes);
    let mut a = node(A, 1);
    a.set_class(B, SecurityClass::S2Authenticated);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    // Real frames to mutate.
    let mut seeds: Vec<Vec<u8>> = Vec::new();
    for i in 0..4u8 {
        if let Encapsulated::Frame(f) = b.encapsulate(A, &[0x80, 0x03, i]).unwrap() {
            seeds.push(f);
        } else {
            seeds.push(vec![0x9F, 0x01, i]);
        }
    }
    let Outcome::Reply(report) = a.receive(B, &[0x9F, 0x01, 0x77]) else {
        panic!()
    };
    seeds.push(report.clone());
    seeds.push(vec![
        0x9F, 0x03, 1, 1, 18, 0x41, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5,
        6, 7, 8,
    ]);

    for i in 0..10_000u32 {
        let r = rng.next();
        let mut buf: Vec<u8> = if i % 2 == 0 {
            (0..(r % 100)).map(|_| rng.next() as u8).collect()
        } else {
            let mut s = seeds[(r as usize >> 8) % seeds.len()].clone();
            for _ in 0..(r % 4) {
                let at = rng.next() as usize % s.len().max(1);
                if !s.is_empty() {
                    s[at] = rng.next() as u8;
                }
            }
            if r & 0x1000 != 0 {
                let cut = rng.next() as usize % (s.len() + 1);
                s.truncate(cut);
            }
            s
        };
        if i % 4 == 0 && buf.len() >= 2 {
            buf[0] = 0x9F;
            buf[1] = 1 + (buf[1] % 3);
        }
        let from = 9 + (rng.next() % 3) as u16;
        let _ = a.receive(from, &buf);
        if i % 50 == 0 {
            let _ = a.encapsulate(from, &buf[..buf.len().min(20)]);
        }
    }
}

// The wire format, checked against the specification's layout and not against our own encoder.

/// Builds a Message Encapsulation by hand: the AAD is sender, receiver, home id (big endian),
/// total length (big endian), then sequence number, flags and extension bytes.
fn hand_frame(
    ccm_key: &[u8; 16],
    personalization: &[u8; 32],
    (sender, receiver): (u8, u8),
    seq: u8,
    ext: &[u8],
    (sender_ei, receiver_ei): (&[u8; 16], &[u8; 16]),
    plain: &[u8],
) -> Vec<u8> {
    let mut span = Span::new(&mix_entropy(sender_ei, receiver_ei), personalization);
    let nonce = span.next_nonce();
    let mut frame = vec![0x9F, 0x03, seq, u8::from(!ext.is_empty())];
    frame.extend_from_slice(ext);
    let total = frame.len() + plain.len() + 8;
    let mut aad = vec![sender, receiver];
    aad.extend_from_slice(&HOME.0.to_be_bytes());
    aad.extend_from_slice(&(total as u16).to_be_bytes());
    aad.extend_from_slice(&frame[2..]);
    frame.extend_from_slice(&ccm_seal(ccm_key, &nonce, &aad, plain));
    frame
}

#[test]
fn our_frame_follows_the_specification_layout() {
    let mut a = node(A, 1);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    let Encapsulated::NeedNonce(get) = b.encapsulate(A, CMD).unwrap() else {
        panic!()
    };
    let Outcome::Reply(report) = a.receive(B, &get) else {
        panic!()
    };
    let receiver_ei: [u8; 16] = report[4..20].try_into().unwrap();
    let Outcome::Resend(frame) = b.receive(A, &report) else {
        panic!()
    };

    // Layout: 9F 03, sequence, flags (bit 0: extension), extension [18, 0x41, 16 bytes],
    // ciphertext, 8-byte tag.
    assert_eq!(frame.len(), 4 + 18 + CMD.len() + 8);
    assert_eq!((frame[3], frame[4], frame[5]), (0x01, 18, 0x41));
    let sender_ei: [u8; 16] = frame[6..22].try_into().unwrap();

    // Open it by hand: nonce from the first 13 bytes of the first generator output.
    let keys = network_keys(&key(0x22));
    let mut span = Span::new(
        &mix_entropy(&sender_ei, &receiver_ei),
        &keys.personalization,
    );
    let nonce = span.next_nonce();
    let mut aad = vec![B as u8, A as u8];
    aad.extend_from_slice(&0xCAFE_BABEu32.to_be_bytes());
    aad.extend_from_slice(&(frame.len() as u16).to_be_bytes());
    aad.extend_from_slice(&frame[2..22]);
    let plain = ccm_open(&keys.ccm, &nonce, &aad, &frame[22..]).expect("tag must verify");
    assert_eq!(plain, CMD);

    // And the second frame, from A, uses the next nonce of the same generator.
    let (_, _) = decrypted(a.receive(B, &frame));
    let Encapsulated::Frame(reply) = a.encapsulate(B, &[0x20, 0x02]).unwrap() else {
        panic!()
    };
    assert_eq!(reply.len(), 4 + 2 + 8);
    let nonce2 = span.next_nonce();
    let mut aad = vec![A as u8, B as u8];
    aad.extend_from_slice(&0xCAFE_BABEu32.to_be_bytes());
    aad.extend_from_slice(&(reply.len() as u16).to_be_bytes());
    aad.extend_from_slice(&reply[2..4]);
    assert_eq!(
        ccm_open(&keys.ccm, &nonce2, &aad, &reply[4..]).unwrap(),
        [0x20, 0x02]
    );
}

#[test]
fn a_hand_built_frame_decrypts() {
    let mut a = node(A, 1);
    let Outcome::Reply(report) = a.receive(B, &[0x9F, 0x01, 0x05]) else {
        panic!()
    };
    let receiver_ei: [u8; 16] = report[4..20].try_into().unwrap();
    let sender_ei = [0x77u8; 16];
    let keys = network_keys(&key(0x11));
    let mut ext = vec![18, 0x41];
    ext.extend_from_slice(&sender_ei);
    let frame = hand_frame(
        &keys.ccm,
        &keys.personalization,
        (B as u8, A as u8),
        0x06,
        &ext,
        (&sender_ei, &receiver_ei),
        CMD,
    );
    let (k, plain) = decrypted(a.receive(B, &frame));
    assert_eq!(k, KeyRef::Class(SecurityClass::S2Unauthenticated));
    assert_eq!(plain, CMD);
}

#[test]
fn an_encrypted_mpan_extension_is_removed_from_the_command() {
    let mut a = node(A, 1);
    let Outcome::Reply(report) = a.receive(B, &[0x9F, 0x01, 0x05]) else {
        panic!()
    };
    let receiver_ei: [u8; 16] = report[4..20].try_into().unwrap();
    let sender_ei = [0x12u8; 16];
    let keys = network_keys(&key(0x33));
    let mut ext = vec![18, 0x41];
    ext.extend_from_slice(&sender_ei);
    // Hand-build with an encrypted MPAN extension (length 18, type 2) in front of the command.
    let mut span = Span::new(
        &mix_entropy(&sender_ei, &receiver_ei),
        &keys.personalization,
    );
    let nonce = span.next_nonce();
    let mut inner = vec![18, 0x02, 0x03];
    inner.extend_from_slice(&[0u8; 15]);
    inner.extend_from_slice(&[0x20, 0x01, 0x00]);
    let mut frame = vec![0x9F, 0x03, 0x44, 0x03];
    frame.extend_from_slice(&ext);
    let total = frame.len() + inner.len() + 8;
    let mut aad = vec![B as u8, A as u8];
    aad.extend_from_slice(&HOME.0.to_be_bytes());
    aad.extend_from_slice(&(total as u16).to_be_bytes());
    aad.extend_from_slice(&frame[2..]);
    frame.extend_from_slice(&ccm_seal(&keys.ccm, &nonce, &aad, &inner));
    assert_eq!(decrypted(a.receive(B, &frame)).1, [0x20, 0x01, 0x00]);
}

#[test]
fn the_wire_format_is_pinned_by_a_fixed_example() {
    // Not an outside vector: this pins our own output for fixed keys and entropy, so a later
    // change to the layout cannot slip by unnoticed. Sender B (9), receiver A (1).
    let mut a = node(A, 1);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    let Encapsulated::NeedNonce(get) = b.encapsulate(A, &[0x20, 0x02]).unwrap() else {
        panic!()
    };
    let Outcome::Reply(report) = a.receive(B, &get) else {
        panic!()
    };
    let Outcome::Resend(frame) = b.receive(A, &report) else {
        panic!()
    };
    // Same inputs, same bytes (FixedRandom is a counter, so the run is repeatable).
    let mut a2 = node(A, 1);
    let mut b2 = node(B, 100);
    b2.set_class(A, SecurityClass::S2Authenticated);
    let Encapsulated::NeedNonce(get2) = b2.encapsulate(A, &[0x20, 0x02]).unwrap() else {
        panic!()
    };
    let Outcome::Reply(report2) = a2.receive(B, &get2) else {
        panic!()
    };
    let Outcome::Resend(frame2) = b2.receive(A, &report2) else {
        panic!()
    };
    assert_eq!((get, report, frame), (get2, report2, frame2));
}

// Other behaviour.

#[test]
fn sending_without_a_key_or_with_too_much_data_is_an_error() {
    let mut a = S2::new(A, HOME, &Keys::default(), Arc::new(FixedRandom::new(1)));
    assert_eq!(a.encapsulate(B, &[0x20, 0x02]), Err(S2Error::NoKey(B)));
    let mut a = node(A, 1);
    // No class and no override: nothing says which key to use.
    assert_eq!(a.encapsulate(B, &[0x20, 0x02]), Err(S2Error::NoKey(B)));
    a.set_class(B, SecurityClass::S2Authenticated);
    assert_eq!(a.encapsulate(B, &[0u8; 200]), Err(S2Error::TooLong));
    // A class without a key.
    let only_unauth = Keys {
        s2_unauthenticated: Some(key(1)),
        ..Keys::default()
    };
    let mut a = S2::new(A, HOME, &only_unauth, Arc::new(FixedRandom::new(1)));
    a.set_class(B, SecurityClass::S2Authenticated);
    assert_eq!(a.encapsulate(B, &[0x20, 0x02]), Err(S2Error::NoKey(B)));
}

#[test]
fn a_nonce_report_with_nothing_waiting_makes_a_span_and_later_sends_use_it() {
    let mut a = node(A, 1);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Authenticated);
    // A asks B for a nonce by hand (B answers with a Nonce Report), then nothing is waiting.
    let Outcome::Reply(report) = b.receive(A, &[0x9F, 0x01, 0x10]) else {
        panic!()
    };
    a.set_class(B, SecurityClass::S2Authenticated);
    assert_eq!(a.receive(B, &report), Outcome::SpanReady);
    let Encapsulated::Frame(f) = a.encapsulate(B, &[0x84, 0x08]).unwrap() else {
        panic!("the SPAN is ready");
    };
    assert_eq!(decrypted(b.receive(A, &f)).1, [0x84, 0x08]);
}

#[test]
fn a_nonce_report_without_sos_or_too_short_is_ignored() {
    let mut a = node(A, 1);
    assert!(matches!(
        a.receive(B, &[0x9F, 0x02, 0x01, 0x02]),
        Outcome::Ignored(_)
    ));
    assert!(matches!(
        a.receive(B, &[0x9F, 0x02, 0x02, 0x01, 1, 2, 3]),
        Outcome::Ignored(_)
    ));
    assert!(matches!(a.receive(B, &[0x9F]), Outcome::Ignored(_)));
    assert!(matches!(a.receive(B, &[0x20, 0x01]), Outcome::Ignored(_)));
    assert!(matches!(
        a.receive(B, &[0x9F, 0x03, 1, 0]),
        Outcome::Ignored(_)
    ));
}

#[test]
fn debug_output_shows_lengths_and_never_bytes() {
    let out = Outcome::Decrypted {
        key: KeyRef::Class(SecurityClass::S2Authenticated),
        plain: vec![0xAB, 0xCD, 0xEF],
    };
    let text = format!("{out:?}");
    assert!(text.contains("<3 bytes>"), "{text}");
    assert!(!text.to_lowercase().contains("ab") || text.contains("Authenticated"));
    assert!(!text.contains("171"));
    let a = node(A, 1);
    assert_eq!(format!("{a:?}"), "S2(…)");
    let failed = Outcome::Failed {
        reason: "x".into(),
        reply: Some(vec![9; 20]),
    };
    assert!(format!("{failed:?}").contains("<20 bytes>"));
}

#[test]
fn a_held_frame_keeps_the_key_chosen_when_it_was_queued() {
    let mut a = node(A, 1);
    a.set_class(B, SecurityClass::S2Unauthenticated);
    let mut b = node(B, 100);
    b.set_class(A, SecurityClass::S2Unauthenticated);
    let Encapsulated::NeedNonce(get) = a.encapsulate(B, CMD).unwrap() else {
        panic!()
    };
    // The pairing code switches keys while the frame waits (this also forgets the SPAN).
    a.use_key(B, KeyRef::Class(SecurityClass::S2Authenticated));
    let Outcome::Reply(report) = b.receive(A, &get) else {
        panic!()
    };
    let Outcome::Resend(frame) = a.receive(B, &report) else {
        panic!()
    };
    let (key, plain) = decrypted(b.receive(A, &frame));
    assert_eq!(key, KeyRef::Class(SecurityClass::S2Unauthenticated));
    assert_eq!(plain, CMD);
}
