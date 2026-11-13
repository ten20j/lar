//! Card AU: WAV clips and the packetizer.

use std::path::PathBuf;

use lar_airplay::Repeat;
use lar_airplay::audio::{Clip, ClipError, Packetizer};

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/wav")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// A plain 16-bit PCM WAV file at 44.1 kHz from interleaved samples.
fn wav(channels: u16, samples: &[i16]) -> Vec<u8> {
    let mut data = Vec::new();
    for s in samples {
        data.extend_from_slice(&s.to_le_bytes());
    }
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&44_100u32.to_le_bytes());
    fmt.extend_from_slice(&(44_100 * 2 * u32::from(channels)).to_le_bytes());
    fmt.extend_from_slice(&(2 * channels).to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    let mut body = b"WAVE".to_vec();
    body.extend_from_slice(b"fmt ");
    body.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    body.extend_from_slice(&fmt);
    body.extend_from_slice(b"data");
    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
    body.extend_from_slice(&data);
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// Stereo samples 1, -2, 3, -4, ... for `frames` frames.
fn alternating_stereo(frames: usize) -> Clip {
    let s: Vec<i16> = (0..frames * 2)
        .map(|i| (i as i16 + 1) * if i % 2 == 0 { 1 } else { -1 })
        .collect();
    Clip::from_wav(&wav(2, &s)).unwrap()
}

/// The left-channel sample of frame `f` of `alternating_stereo`, as the wire shows it.
fn left_at(p: &[u8; 1408], i: usize) -> i16 {
    i16::from_be_bytes([p[i * 4], p[i * 4 + 1]])
}

#[test]
fn fixtures_load() {
    let stereo = Clip::from_wav(&fixture("stereo.wav")).unwrap();
    assert_eq!((stereo.channels(), stereo.frames()), (2, 600));
    let mono = Clip::from_wav(&fixture("mono.wav")).unwrap();
    assert_eq!((mono.channels(), mono.frames()), (1, 600));
    // Hand-built: 300 frames each.
    for name in ["extensible.wav", "list_chunk.wav", "odd_chunk.wav"] {
        let c = Clip::from_wav(&fixture(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((c.channels(), c.frames()), (2, 300), "{name}");
    }
    // The chunk walk saw the right samples, not just the right count.
    let p = Packetizer::new(
        Clip::from_wav(&fixture("odd_chunk.wav")).unwrap(),
        Repeat::Once,
    );
    assert_eq!(
        &p.payload(0).unwrap()[..8],
        &[0, 1, 0xFF, 0xFE, 0, 3, 0xFF, 0xFC]
    );
}

#[test]
fn stereo_fixture_has_the_flr_chunk_and_load_reads_a_file() {
    let bytes = fixture("stereo.wav");
    assert!(
        bytes.windows(4).any(|w| w == b"FLLR"),
        "afconvert's padding chunk is the point"
    );
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/wav/stereo.wav");
    assert_eq!(Clip::load(&path).unwrap(), Clip::from_wav(&bytes).unwrap());
    let missing = Clip::load(&path.with_file_name("nope.wav")).unwrap_err();
    assert!(matches!(missing, ClipError::Io(_)), "{missing:?}");
}

#[test]
fn unsupported_formats_name_the_fix() {
    for name in ["rate22050.wav", "pcm24.wav", "float32.wav"] {
        match Clip::from_wav(&fixture(name)) {
            Err(ClipError::Unsupported(text)) => {
                assert!(text.contains("afconvert"), "{name}: {text}");
                assert!(text.contains("ffmpeg"), "{name}: {text}");
            }
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn bad_files() {
    assert_eq!(
        Clip::from_wav(b"hello, this is not a WAV file at all"),
        Err(ClipError::NotWav)
    );
    assert_eq!(Clip::from_wav(b""), Err(ClipError::NotWav));
    // Zero frames.
    assert_eq!(Clip::from_wav(&wav(2, &[])), Err(ClipError::Empty));
    // 121 s of mono silence.
    let long = wav(1, &vec![0i16; 121 * 44_100]);
    assert_eq!(Clip::from_wav(&long), Err(ClipError::TooLong(121)));
    // Exactly 120 s is fine.
    let max = wav(1, &vec![0i16; 120 * 44_100]);
    assert_eq!(Clip::from_wav(&max).unwrap().duration().as_secs(), 120);
}

#[test]
fn a_data_chunk_that_claims_too_much_keeps_the_whole_frames() {
    let mut b = wav(2, &[1, 2, 3, 4, 5, 6]);
    // Cut 3 bytes off the end: 2 whole frames and 1 byte of a third remain... plus the claim is too big.
    b.truncate(b.len() - 3);
    let c = Clip::from_wav(&b).unwrap();
    assert_eq!(c.frames(), 2);
}

#[test]
fn random_bytes_never_panic() {
    // A small xorshift generator keeps this deterministic.
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let good = fixture("extensible.wav");
    for _ in 0..2000 {
        let len = (next() % 200) as usize;
        let mut b: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        let _ = Clip::from_wav(&b);
        // Also corrupt a good file, and cut it short.
        let mut g = good.clone();
        for _ in 0..4 {
            let at = (next() as usize) % g.len();
            g[at] = next() as u8;
        }
        g.truncate((next() as usize) % (g.len() + 1));
        let _ = Clip::from_wav(&g);
        // Valid header words with random bodies.
        b.splice(0..0, *b"RIFF\0\0\0\0WAVE");
        let _ = Clip::from_wav(&b);
    }
}

#[test]
fn the_first_bytes_are_big_endian() {
    let p = Packetizer::new(alternating_stereo(10), Repeat::Once);
    assert_eq!(
        &p.payload(0).unwrap()[..8],
        &[0x00, 0x01, 0xFF, 0xFE, 0x00, 0x03, 0xFF, 0xFC]
    );
}

#[test]
fn mono_plays_on_both_channels() {
    let c = Clip::from_wav(&wav(1, &[1, -2, 3])).unwrap();
    let p = Packetizer::new(c, Repeat::Once).payload(0).unwrap();
    assert_eq!(&p[..12], &[0, 1, 0, 1, 0xFF, 0xFE, 0xFF, 0xFE, 0, 3, 0, 3]);
}

#[test]
fn once_pads_the_last_packet_with_zeros() {
    let p = Packetizer::new(alternating_stereo(500), Repeat::Once);
    assert_eq!(p.packets(), Some(2));
    let last = p.payload(1).unwrap();
    // Frame 352 is sample index 704: left = 705.
    assert_eq!(left_at(&last, 0), 705);
    // Packet 1 holds frames 352..500, which is 148 frames; the rest is zero.
    assert_eq!(left_at(&last, 147), (499 * 2 + 1) as i16);
    assert!(last[148 * 4..].iter().all(|b| *b == 0));
    assert!(p.payload(2).is_none());
}

#[test]
fn times_two_runs_over_the_seam() {
    let p = Packetizer::new(alternating_stereo(500), Repeat::Times(2));
    assert_eq!(p.packets(), Some(3));
    let pk = p.payload(1).unwrap();
    // Frames 352..499 of the first pass, then frames 0..203 of the second.
    assert_eq!(left_at(&pk, 147), (499 * 2 + 1) as i16);
    assert_eq!(left_at(&pk, 148), 1);
    assert_eq!(left_at(&pk, 351), (203 * 2 + 1) as i16);
    // Packet 2 is frames 704..999, which is clip frames 204..499 (296 frames), then zeros.
    let tail = p.payload(2).unwrap();
    assert_eq!(left_at(&tail, 0), (204 * 2 + 1) as i16);
    assert_eq!(left_at(&tail, 295), (499 * 2 + 1) as i16);
    assert!(tail[296 * 4..].iter().all(|b| *b == 0));
    assert!(p.payload(3).is_none());
}

#[test]
fn times_zero_plays_nothing() {
    let p = Packetizer::new(alternating_stereo(500), Repeat::Times(0));
    assert_eq!(p.packets(), Some(0));
    assert!(p.payload(0).is_none());
}

#[test]
fn forever_never_ends() {
    let p = Packetizer::new(alternating_stereo(500), Repeat::Forever);
    assert_eq!(p.packets(), None);
    let n = 1_000_000_000u64;
    let pk = p.payload(n).unwrap();
    // The first frame of packet n is global frame n*352; its place in the clip is that mod 500.
    let clip_frame = ((n * 352) % 500) as i64;
    let expect = (clip_frame * 2 + 1) as i16;
    assert_eq!(left_at(&pk, 0), expect);
    // Rebuilding a packet gives the same bytes (D91).
    assert_eq!(p.payload(n).unwrap(), pk);
    assert!(p.payload(u64::MAX).is_none());
}

#[test]
fn tone_has_the_right_level_and_fades() {
    let t = Clip::tone(440, 1000);
    assert_eq!((t.frames(), t.channels()), (44_100, 2));
    // Read the samples back through the packetizer (left channel, undo the big-endian swap).
    let p = Packetizer::new(t, Repeat::Once);
    let mut left = Vec::new();
    for n in 0..p.packets().unwrap() {
        let pk = p.payload(n).unwrap();
        for i in 0..352 {
            left.push(left_at(&pk, i));
        }
    }
    left.truncate(44_100);
    let peak = left.iter().map(|s| i32::from(*s).abs()).max().unwrap();
    let db = 20.0 * (f64::from(peak) / 32768.0).log10();
    assert!((db + 12.0).abs() < 0.5, "peak {db} dBFS");
    // 5 ms is 220 frames: the ramp grows, and the first sample is silent.
    let early = left[..220]
        .iter()
        .map(|s| i32::from(*s).abs())
        .max()
        .unwrap();
    let mid = left[220..440]
        .iter()
        .map(|s| i32::from(*s).abs())
        .max()
        .unwrap();
    assert!(early < mid, "{early} {mid}");
    assert_eq!(left[0], 0);
    let late = left[44_100 - 220..]
        .iter()
        .map(|s| i32::from(*s).abs())
        .max()
        .unwrap();
    assert!(late < peak, "{late} {peak}");
    assert!(
        i32::from(left[44_099]).abs() <= 400,
        "the end is nearly silent"
    );
    // Left and right match.
    let pk = p.payload(3).unwrap();
    assert_eq!(&pk[0..2], &pk[2..4]);
}

#[test]
fn silence_is_zeros() {
    let s = Clip::silence(1000);
    assert_eq!((s.frames(), s.channels()), (44_100, 2));
    assert_eq!(s.duration().as_millis(), 1000);
    let p = Packetizer::new(s, Repeat::Once);
    assert_eq!(p.packets(), Some(126));
    assert!((0..126).all(|n| p.payload(n).unwrap().iter().all(|b| *b == 0)));
}

#[test]
fn clones_share_samples_and_debug_hides_them() {
    let c = Clip::from_wav(&fixture("stereo.wav")).unwrap();
    let d = c.clone();
    assert!(c.shares_samples_with(&d));
    assert!(!c.shares_samples_with(&Clip::from_wav(&fixture("stereo.wav")).unwrap()));
    assert_eq!(format!("{c:?}"), "Clip(600 frames, 2 channels)");
}
