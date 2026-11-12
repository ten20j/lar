//! Network keys, security class names and the test random source (card F0).

use lar_zwave::security::{FixedRandom, KeyError, Keys, NetworkKey, Random, SecurityClass};
use lar_zwave::{HomeId, Timings};

const HEX: &str = "00112233445566778899aabbccddeeff";

#[test]
fn a_key_round_trips_through_hex() {
    let key = NetworkKey::from_hex(HEX).unwrap();
    assert_eq!(key.to_hex(), HEX);
    assert_eq!(key.bytes()[0], 0x00);
    assert_eq!(key.bytes()[15], 0xff);
    let upper = NetworkKey::from_hex(&HEX.to_uppercase()).unwrap();
    assert_eq!(upper, key);
}

#[test]
fn bad_key_text_is_refused() {
    for bad in ["", &HEX[..31], &format!("{HEX}0"), &HEX.replace('0', "g")] {
        assert_eq!(NetworkKey::from_hex(bad), Err(KeyError::Format), "{bad}");
    }
    // Multi-byte characters must not panic.
    assert_eq!(NetworkKey::from_hex(&"é".repeat(16)), Err(KeyError::Format));
}

#[test]
fn debug_shows_no_key_bytes() {
    let key = NetworkKey::from_hex(HEX).unwrap();
    let keys = Keys {
        s2_authenticated: Some(key.clone()),
        ..Keys::default()
    };
    for text in [format!("{key:?}"), format!("{keys:?}")] {
        assert!(text.contains("NetworkKey(…)"), "{text}");
        assert!(
            !text.contains("0011") && !text.contains("17") && !text.contains("255"),
            "{text}"
        );
    }
}

#[test]
fn fixed_random_gives_the_same_stream_twice() {
    let (a, b) = (FixedRandom::new(7), FixedRandom::new(7));
    let (mut x, mut y) = ([0u8; 20], [0u8; 20]);
    a.fill(&mut x);
    b.fill(&mut y);
    assert_eq!(x, y);
    assert_eq!(x[0], 7);
    assert_eq!(x[19], 26);
    // A second fill continues the stream.
    let mut next = [0u8; 2];
    a.fill(&mut next);
    assert_eq!(next, [27, 28]);
    assert_eq!(NetworkKey::generate(&FixedRandom::new(0)).bytes()[15], 15);
}

#[test]
fn class_names_round_trip_and_keys_are_found_by_class() {
    for class in [
        SecurityClass::S2Unauthenticated,
        SecurityClass::S2Authenticated,
        SecurityClass::S2AccessControl,
    ] {
        assert_eq!(SecurityClass::from_name(class.name()), Some(class));
    }
    assert_eq!(SecurityClass::from_name("s0"), None);
    let key = NetworkKey::from_hex(HEX).unwrap();
    let keys = Keys {
        s2_access_control: Some(key.clone()),
        ..Keys::default()
    };
    assert_eq!(keys.get(SecurityClass::S2AccessControl), Some(&key));
    assert_eq!(keys.get(SecurityClass::S2Authenticated), None);
}

#[test]
fn home_id_prints_eight_upper_case_digits_and_timings_default_to_d66() {
    assert_eq!(HomeId(0xabc123).to_string(), "00ABC123");
    let t = Timings::default();
    assert_eq!(t.retries, 3);
    assert_eq!(t.ack.as_millis(), 1600);
}
