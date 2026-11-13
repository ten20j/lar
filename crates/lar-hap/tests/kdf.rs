//! HKDF-SHA-512 against independently computed values, and `derive_pair`.

use lar_hap::SessionKey;
use lar_hap::kdf::{derive_pair, hkdf_sha512_32};

fn unhex(s: &str) -> Vec<u8> {
    if s == "-" {
        return Vec::new();
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// Rows of `tests/fixtures/hkdf/sha512.txt`: name, ikm, salt, info, expected.
fn rows() -> Vec<[Vec<u8>; 4]> {
    include_str!("fixtures/hkdf/sha512.txt")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            assert_eq!(f.len(), 5, "{l}");
            [unhex(f[1]), unhex(f[2]), unhex(f[3]), unhex(f[4])]
        })
        .collect()
}

#[test]
fn hkdf_matches_the_python_values() {
    let rows = rows();
    assert_eq!(rows.len(), 4);
    for [ikm, salt, info, expected] in rows {
        assert_eq!(
            hkdf_sha512_32(&ikm, &salt, &info).as_bytes()[..],
            expected[..]
        );
    }
}

#[test]
fn derive_pair_puts_each_info_in_its_slot() {
    let rows = rows();
    let shared = SessionKey::from_bytes(rows[0][0].clone());
    let pair = derive_pair(
        &shared,
        "Control-Salt",
        "Control-Write-Encryption-Key",
        "Control-Read-Encryption-Key",
    );
    assert_eq!(pair.write.as_bytes()[..], rows[0][3][..]);
    assert_eq!(pair.read.as_bytes()[..], rows[1][3][..]);
    // Swapping the infos swaps the keys.
    let mirrored = derive_pair(
        &shared,
        "Control-Salt",
        "Control-Read-Encryption-Key",
        "Control-Write-Encryption-Key",
    );
    assert_eq!(mirrored.write, pair.read);
    assert_eq!(mirrored.read, pair.write);
}
