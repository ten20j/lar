//! Every `frame` line of a capture file goes through the parsers without a panic (plan step L1.9).
//! `sample_capture.txt` is hand-made. `real_capture.txt` is added after the first pairing session;
//! this test uses it when it exists.

use std::path::Path;
use std::sync::Arc;

use lar_zwave::HomeId;
use lar_zwave::cc::{self, ids};
use lar_zwave::security::s2::S2;
use lar_zwave::security::{FixedRandom, Keys};
use lar_zwave::testing::parse_capture_line;

/// Feeds every frame line of `file` to the parsers. Returns how many frames it read.
fn check(file: &Path) -> usize {
    let text = std::fs::read_to_string(file).unwrap();
    // No keys: S2 frames end as "cannot decrypt", which is a fine answer. Only panics fail here.
    let mut s2 = S2::new(
        1,
        HomeId(0xDEAD_BEEF),
        &Keys::default(),
        Arc::new(FixedRandom::new(1)),
    );
    let mut frames = 0;
    for line in text.lines() {
        let Some((node, bytes)) = parse_capture_line(line) else {
            continue;
        };
        frames += 1;
        match bytes.first() {
            Some(&ids::SECURITY_2) => {
                let _ = s2.receive(node, &bytes);
            }
            Some(&ids::SUPERVISION) => {
                let get = cc::parse_supervision_get(&bytes)
                    .unwrap_or_else(|e| panic!("{}: {line}: {e}", file.display()));
                if let Some(get) = get {
                    cc::parse(&get.inner)
                        .unwrap_or_else(|e| panic!("{}: {line}: {e}", file.display()));
                }
            }
            _ => {
                cc::parse(&bytes).unwrap_or_else(|e| panic!("{}: {line}: {e}", file.display()));
            }
        }
    }
    frames
}

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn the_sample_capture_parses() {
    assert_eq!(check(&fixture("sample_capture.txt")), 6);
}

#[test]
fn the_real_capture_parses_when_it_exists() {
    let file = fixture("real_capture.txt");
    if !file.exists() {
        return;
    }
    assert!(check(&file) > 0, "the real capture has no frame lines");
}
