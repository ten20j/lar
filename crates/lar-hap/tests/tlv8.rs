//! TLV8 encoding, decoding and the redacting Debug.

use lar_hap::tlv8::{ErrorCode, Tlv8, TlvError, tag};

#[test]
fn state_one_encodes_to_three_bytes() {
    let tlv = Tlv8::new().with(tag::STATE, vec![1]);
    assert_eq!(tlv.encode(), [0x06, 0x01, 0x01]);
}

#[test]
fn a_300_byte_salt_splits_at_255_and_joins_back() {
    let salt: Vec<u8> = (0..300u32).map(|i| (i % 251) as u8).collect();
    let wire = Tlv8::new().with(tag::SALT, salt.clone()).encode();
    assert_eq!(wire.len(), 2 + 255 + 2 + 45);
    assert_eq!(wire[..2], [0x02, 0xFF]);
    assert_eq!(wire[2..257], salt[..255]);
    assert_eq!(wire[257..259], [0x02, 0x2D]);
    assert_eq!(wire[259..], salt[255..]);
    let back = Tlv8::decode(&wire).unwrap();
    assert_eq!(back.get(tag::SALT), Some(salt.as_slice()));
    assert_eq!(back, Tlv8::new().with(tag::SALT, salt));
}

#[test]
fn exactly_255_bytes_is_one_item() {
    let wire = Tlv8::new().with(tag::PROOF, vec![9u8; 255]).encode();
    assert_eq!(wire.len(), 257);
    assert_eq!(
        Tlv8::decode(&wire).unwrap().get(tag::PROOF).unwrap().len(),
        255
    );
}

#[test]
fn an_empty_value_is_a_tag_and_a_zero() {
    let tlv = Tlv8::new().with(tag::IDENTIFIER, Vec::new());
    assert_eq!(tlv.encode(), [0x01, 0x00]);
    assert_eq!(
        Tlv8::decode(&[0x01, 0x00]).unwrap().get(tag::IDENTIFIER),
        Some(&[][..])
    );
}

#[test]
fn cut_short_items_are_errors() {
    assert_eq!(Tlv8::decode(&[0x06]), Err(TlvError::Short { tag: 0x06 }));
    assert_eq!(
        Tlv8::decode(&[0x06, 0x02, 0x01]),
        Err(TlvError::Short { tag: 0x06 })
    );
    assert_eq!(
        Tlv8::decode(&[0x06, 0x01, 0x01, 0x03, 0x04, 0x01]),
        Err(TlvError::Short { tag: 0x03 })
    );
    assert_eq!(Tlv8::decode(&[]), Ok(Tlv8::new()));
}

#[test]
fn error_codes_map() {
    let auth = Tlv8::decode(&[0x07, 0x01, 0x02]).unwrap();
    assert_eq!(auth.error(), Some(ErrorCode::Authentication));
    let odd = Tlv8::decode(&[0x07, 0x01, 0x63]).unwrap();
    assert_eq!(odd.error(), Some(ErrorCode::Other(0x63)));
    assert_eq!(Tlv8::new().error(), None);
    assert_eq!(ErrorCode::from_byte(7), ErrorCode::Busy);
    assert_eq!(ErrorCode::Authentication.name(), "authentication");
}

#[test]
fn state_reads_the_first_byte() {
    assert_eq!(Tlv8::new().with(tag::STATE, vec![3]).state(), Some(3));
    assert_eq!(Tlv8::new().state(), None);
}

#[test]
fn order_is_kept_and_different_tags_stay_apart() {
    let tlv = Tlv8::new()
        .with(tag::METHOD, vec![0])
        .with(tag::STATE, vec![1])
        .with(tag::FLAGS, vec![0x10]);
    assert_eq!(
        tlv.encode(),
        [0x00, 0x01, 0x00, 0x06, 0x01, 0x01, 0x13, 0x01, 0x10]
    );
    assert_eq!(Tlv8::decode(&tlv.encode()).unwrap(), tlv);
}

#[test]
fn debug_shows_tags_and_lengths_only() {
    let tlv = Tlv8::new().with(tag::PROOF, vec![0xDE, 0xAD, 0xBE, 0xEF]);
    let text = format!("{tlv:?}");
    assert!(text.contains("0x04"), "{text}");
    assert!(text.contains("4B"), "{text}");
    assert!(!text.to_lowercase().contains("de"), "{text}");
    assert!(!text.contains("222"), "{text}");
}
