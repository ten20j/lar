//! Card PX: the binary plist reader and writer.

use lar_airplay::plist::{PlistError, Value, from_bplist, to_bplist};
use lar_hap::{FixedRandom, Random};

macro_rules! fixture {
    ($name:literal) => {
        &include_bytes!(concat!("fixtures/plist/", $name, ".bplist"))[..]
    };
}

fn ints(values: &[i64]) -> Value {
    Value::Array(values.iter().map(|n| Value::Int(*n)).collect())
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|k| ((k * 7 + 3) % 256) as u8).collect()
}

/// Every fixture with the value Apple's encoder was asked to write.
fn expected() -> Vec<(&'static str, &'static [u8], Value)> {
    let nested = Value::Array(vec![Value::dict(vec![(
        "a",
        Value::Array(vec![Value::dict(vec![(
            "b",
            Value::Array(vec![Value::dict(vec![("c", Value::String("deep".into()))])]),
        )])]),
    )])]);
    vec![
        (
            "ints",
            fixture!("ints"),
            ints(&[0, 255, 256, 65_535, 65_536, 1 << 32, -1, i64::MIN, i64::MAX]),
        ),
        (
            "reals",
            fixture!("reals"),
            Value::Array(vec![Value::Real(0.5), Value::Real(-10.03433132171631)]),
        ),
        (
            "bools",
            fixture!("bools"),
            Value::Array(vec![Value::Bool(true), Value::Bool(false)]),
        ),
        (
            "strings",
            fixture!("strings"),
            Value::Array(vec![
                Value::String("Kitchen".into()),
                Value::String("Küche ☕".into()),
            ]),
        ),
        (
            "data",
            fixture!("data"),
            Value::Array(
                [0, 14, 15, 300]
                    .iter()
                    .map(|n| Value::Data(pattern(*n)))
                    .collect(),
            ),
        ),
        (
            "dict20",
            fixture!("dict20"),
            Value::Dict(
                (0..20)
                    .map(|n| (format!("key{n:02}"), Value::Int(n * 1000)))
                    .collect(),
            ),
        ),
        (
            "array300",
            fixture!("array300"),
            Value::Array((0..300).map(Value::Int).collect()),
        ),
        ("nested5", fixture!("nested5"), nested),
    ]
}

/// Sorts dictionary keys, so two encoders that order keys differently compare equal.
fn normalized(v: &Value) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
        Value::Dict(pairs) => {
            let mut sorted: Vec<_> = pairs
                .iter()
                .map(|(k, v)| (k.clone(), normalized(v)))
                .collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Dict(sorted)
        }
        other => other.clone(),
    }
}

#[test]
fn fixtures_decode_to_the_expected_values() {
    for (name, bytes, want) in expected() {
        let got = from_bplist(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(normalized(&got), normalized(&want), "{name}");
    }
}

#[test]
fn the_homepod_info_reply_decodes() {
    let info = from_bplist(fixture!("../info_homepod_mini")).expect("decodes");
    assert_eq!(
        info.get("model").and_then(Value::as_str),
        Some("AudioAccessory5,1")
    );
    assert_eq!(
        info.get("features").and_then(Value::as_int),
        Some(4_338_492_358_388_599_296)
    );
    assert_eq!(
        info.get("statusFlags").and_then(Value::as_int),
        Some(525_316)
    );
    let volume = info
        .get("initialVolume")
        .and_then(Value::as_real)
        .expect("initialVolume");
    assert!((volume - -10.034).abs() < 0.001, "{volume}");
    let formats = info.get("supportedFormats").expect("supportedFormats");
    assert_eq!(
        formats.get("audioStream").and_then(Value::as_int),
        Some(21_235_712)
    );
    assert!(
        formats
            .get("bufferStream")
            .and_then(Value::as_int)
            .expect("bufferStream")
            < 0
    );
    let extended = info
        .get("supportedAudioFormatsExtended")
        .and_then(|v| v.get("bufferStream"))
        .and_then(Value::as_array)
        .expect("extended bufferStream");
    assert_eq!(extended.len(), 34);
    assert_eq!(extended[0].as_int(), Some(71));
    assert_eq!(
        info.get("forwardFrameUserData").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        info.get("pk").and_then(Value::as_data).map(<[u8]>::len),
        Some(32)
    );
}

#[test]
fn every_fixture_value_round_trips() {
    for (name, _, want) in expected() {
        assert_eq!(from_bplist(&to_bplist(&want)).as_ref(), Ok(&want), "{name}");
    }
    let info = from_bplist(fixture!("../info_homepod_mini")).expect("decodes");
    assert_eq!(from_bplist(&to_bplist(&info)).as_ref(), Ok(&info));
    let date = Value::Array(vec![Value::Date(123.5)]);
    assert_eq!(from_bplist(&to_bplist(&date)).as_ref(), Ok(&date));
}

#[test]
fn the_writer_uses_the_smallest_sizes() {
    // Header, one 1-byte integer object, a 1-byte offset table, the 32-byte trailer.
    assert_eq!(to_bplist(&Value::Int(7)).len(), 8 + 2 + 1 + 32);
    let long = Value::String("x".repeat(20));
    let encoded = to_bplist(&long);
    // Marker 0x5F, then the length as the integer object 0x10 0x14.
    assert_eq!(&encoded[8..11], &[0x5F, 0x10, 0x14]);
    assert_eq!(from_bplist(&encoded), Ok(long));
}

#[test]
fn sixteen_byte_integers_decode_when_they_fit() {
    let mut fits = vec![0x14];
    fits.extend_from_slice(&[0; 15]);
    fits.push(9);
    let mut too_big = vec![0x14, 1];
    too_big.extend_from_slice(&[0; 15]);
    assert_eq!(from_bplist(&wrap_object(&fits)), Ok(Value::Int(9)));
    assert_eq!(
        from_bplist(&wrap_object(&too_big)),
        Err(PlistError::Unsupported(0x14))
    );
}

/// A valid file whose only object is `object`.
fn wrap_object(object: &[u8]) -> Vec<u8> {
    let mut out = b"bplist00".to_vec();
    out.extend_from_slice(object);
    let table = out.len() as u64;
    out.push(8);
    trailer(&mut out, 1, 1, 1, 0, table);
    out
}

fn trailer(out: &mut Vec<u8>, offset_size: u8, ref_size: u8, count: u64, top: u64, table: u64) {
    out.extend_from_slice(&[0; 6]);
    out.push(offset_size);
    out.push(ref_size);
    out.extend_from_slice(&count.to_be_bytes());
    out.extend_from_slice(&top.to_be_bytes());
    out.extend_from_slice(&table.to_be_bytes());
}

#[test]
fn bad_input_gives_the_right_error() {
    assert_eq!(
        from_bplist(b"not a plist at all, not at all, no"),
        Err(PlistError::NotBplist)
    );
    assert_eq!(from_bplist(b""), Err(PlistError::NotBplist));

    // A cut-off trailer.
    let good = fixture!("ints");
    assert!(from_bplist(&good[..good.len() - 5]).is_err());
    assert_eq!(from_bplist(&good[..20]), Err(PlistError::Truncated));

    // An offset past the end: the one object starts at 200.
    let mut bad = b"bplist00".to_vec();
    bad.push(0x09);
    bad.push(200);
    let table = bad.len() as u64 - 1;
    trailer(&mut bad, 1, 1, 1, 0, table);
    assert_eq!(from_bplist(&bad), Err(PlistError::BadOffset));

    // An array whose one item is itself.
    let mut cycle = b"bplist00".to_vec();
    cycle.extend_from_slice(&[0xA1, 0x00]);
    cycle.push(8);
    trailer(&mut cycle, 1, 1, 1, 0, 10);
    assert_eq!(from_bplist(&cycle), Err(PlistError::Cycle));

    // 40 nested arrays.
    let mut deep = Value::Int(1);
    for _ in 0..40 {
        deep = Value::Array(vec![deep]);
    }
    assert_eq!(from_bplist(&to_bplist(&deep)), Err(PlistError::TooDeep));
    // 31 levels of arrays around an integer is within the cap.
    let mut fine = Value::Int(1);
    for _ in 0..31 {
        fine = Value::Array(vec![fine]);
    }
    assert_eq!(from_bplist(&to_bplist(&fine)), Ok(fine));

    // A trailer that claims 10^9 objects.
    let mut many = b"bplist00".to_vec();
    many.push(0x09);
    trailer(&mut many, 1, 1, 1_000_000_000, 0, 9);
    assert_eq!(from_bplist(&many), Err(PlistError::TooMany));

    // A UTF-16 string with a lone surrogate.
    assert_eq!(
        from_bplist(&wrap_object(&[0x61, 0xD8, 0x00])),
        Err(PlistError::BadText)
    );
    // An ASCII string with a byte above 0x7F.
    assert_eq!(
        from_bplist(&wrap_object(&[0x51, 0xFF])),
        Err(PlistError::BadText)
    );
}

#[test]
fn shared_children_cannot_blow_up() {
    // Object 0..=29 are arrays of two references to the next array: 2^30 visits if unchecked.
    let mut body = Vec::new();
    let mut offsets = Vec::new();
    let levels = 30u8;
    for n in 0..levels {
        offsets.push(8 + body.len() as u8);
        body.extend_from_slice(&[0xA2, n + 1, n + 1]);
    }
    offsets.push(8 + body.len() as u8);
    body.push(0x09);
    let mut file = b"bplist00".to_vec();
    file.extend_from_slice(&body);
    let table = file.len() as u64;
    file.extend_from_slice(&offsets);
    trailer(&mut file, 1, 1, u64::from(levels) + 1, 0, table);
    assert!(from_bplist(&file).is_err());
}

#[test]
fn random_input_never_panics() {
    for seed in 0..10_000u32 {
        let random = FixedRandom::new(seed as u8);
        let mut skip = vec![0u8; (seed % 97) as usize];
        random.fill(&mut skip);
        let mut shape = [0u8; 3];
        random.fill(&mut shape);
        let mut body = vec![0u8; 8 + (seed % 200) as usize];
        random.fill(&mut body);
        let mut file = b"bplist00".to_vec();
        file.extend_from_slice(&body);
        let table = 8 + u64::from(shape[0]) % (body.len() as u64 + 1);
        let count = 1 + u64::from(shape[1]) % 12;
        trailer(
            &mut file,
            1 + shape[2] % 3,
            1 + (shape[2] / 3) % 3,
            count,
            u64::from(shape[2]) % count,
            table,
        );
        let _ = from_bplist(&file);
        // Fully random bytes, and bytes with a mangled copy of a real file.
        let _ = from_bplist(&body);
        let mut mangled = fixture!("dict20").to_vec();
        let at = usize::from(shape[0]) % mangled.len();
        mangled[at] = shape[1];
        let _ = from_bplist(&mangled);
        mangled.truncate(at);
        let _ = from_bplist(&mangled);
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    fn plutil(args: &[&str], input: &[u8]) -> Vec<u8> {
        let mut child = Command::new("plutil")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("plutil starts");
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(input)
            .expect("write");
        let out = child.wait_with_output().expect("plutil ends");
        assert!(out.status.success(), "plutil {args:?} failed");
        out.stdout
    }

    fn first_setup() -> Value {
        Value::dict(vec![
            ("deviceID", Value::String("02:8f:d4:29:7e:c3".into())),
            (
                "sessionUUID",
                Value::String("0F1E2D3C-4B5A-6978-8796-A5B4C3D2E1F0".into()),
            ),
            ("timingPort", Value::Int(53_412)),
            ("timingProtocol", Value::String("NTP".into())),
            ("isMultiSelectAirPlay", Value::Bool(true)),
            ("groupContainsGroupLeader", Value::Bool(false)),
            ("macAddress", Value::String("02:8f:d4:29:7e:c3".into())),
            ("model", Value::String("iPhone14,3".into())),
            ("name", Value::String("Lar".into())),
            ("osBuildVersion", Value::String("20F66".into())),
            ("osName", Value::String("iPhone OS".into())),
            ("osVersion", Value::String("16.5".into())),
            ("senderSupportsRelay", Value::Bool(false)),
            ("sourceVersion", Value::String("690.7.1".into())),
            ("statsCollectionEnabled", Value::Bool(false)),
        ])
    }

    fn second_setup() -> Value {
        let stream = Value::dict(vec![
            ("audioFormat", Value::Int(0x800)),
            ("audioMode", Value::String("default".into())),
            ("controlPort", Value::Int(60_001)),
            ("ct", Value::Int(1)),
            ("isMedia", Value::Bool(true)),
            ("latencyMax", Value::Int(88_200)),
            ("latencyMin", Value::Int(11_025)),
            ("shk", Value::Data(pattern(32))),
            ("spf", Value::Int(352)),
            ("sr", Value::Int(44_100)),
            ("type", Value::Int(96)),
            ("supportsDynamicStreamID", Value::Bool(false)),
            ("streamConnectionID", Value::Int(-2_113_929_216)),
        ]);
        Value::dict(vec![("streams", Value::Array(vec![stream]))])
    }

    #[test]
    fn setup_bodies_pass_through_plutil() {
        for body in [first_setup(), second_setup()] {
            let xml = plutil(&["-convert", "xml1", "-o", "-", "-"], &to_bplist(&body));
            let text = String::from_utf8(xml.clone()).expect("xml is text");
            assert!(text.contains("<key>"), "{text}");
            // Apple's own re-encoding of our file reads back to the same keys and values.
            let again = plutil(&["-convert", "binary1", "-o", "-", "-"], &xml);
            let decoded = from_bplist(&again).expect("decodes");
            assert_eq!(normalized(&decoded), normalized(&body));
        }
    }
}
