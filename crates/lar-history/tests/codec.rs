//! Tests of the block codec (Phase 3 plan section 5.4).
use lar_history::codec::{
    CodecError, Sample, decode, encode, merge, read_varint, unzigzag, write_varint, zigzag,
};

fn dec(mantissa: i64, scale: u8) -> Sample {
    Sample::Dec { mantissa, scale }
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

const VECTOR: [u8; 27] = [
    0x01, 0x01, 0x04, 0xD0, 0x0F, 0x9A, 0x03, 0xE0, 0xD4, 0x03, 0x02, 0xE1, 0xD4, 0x03, 0x00, 0xE1,
    0xD4, 0x03, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x8F, 0x40,
];

fn vector_points() -> Vec<(i64, Sample)> {
    vec![
        (1000, Sample::parse("20.5")),
        (31000, Sample::parse("20.6")),
        (61000, Sample::Gap),
        (91000, Sample::parse("1e3")),
    ]
}

#[test]
fn vector_encodes_to_27_bytes() {
    assert_eq!(encode(0, &vector_points()).unwrap(), VECTOR);
}

#[test]
fn vector_decodes() {
    let got = decode(0, &VECTOR).unwrap();
    assert_eq!(
        got,
        vec![
            (1000, dec(205, 1)),
            (31000, dec(206, 1)),
            (61000, Sample::Gap),
            (91000, Sample::Float(1000.0))
        ]
    );
}

fn varint(v: u64) -> Vec<u8> {
    let mut o = Vec::new();
    write_varint(&mut o, v);
    o
}

#[test]
fn varints() {
    assert_eq!(varint(0), [0x00]);
    assert_eq!(varint(127), [0x7F]);
    assert_eq!(varint(128), [0x80, 0x01]);
    assert_eq!(varint(300), [0xAC, 0x02]);
    let mut max = vec![0xFF; 9];
    max.push(0x01);
    assert_eq!(varint(u64::MAX), max);
    for v in [0, 1, 127, 128, 300, 1 << 35, u64::MAX] {
        let b = varint(v);
        let mut pos = 0;
        assert_eq!(read_varint(&b, &mut pos).unwrap(), v);
        assert_eq!(pos, b.len());
    }
}

#[test]
fn bad_varints() {
    let mut pos = 0;
    assert!(read_varint(&[0xFF; 11], &mut pos).is_err());
    let mut longer = vec![0x80; 10];
    longer.push(0x01);
    pos = 0;
    assert!(read_varint(&longer, &mut pos).is_err());
    pos = 0;
    assert_eq!(
        read_varint(&[0x80, 0x80], &mut pos),
        Err(CodecError::Truncated)
    );
    pos = 0;
    assert_eq!(read_varint(&[], &mut pos), Err(CodecError::Truncated));
}

#[test]
fn zigzags() {
    for (v, z) in [
        (0, 0),
        (-1, 1),
        (1, 2),
        (-2, 3),
        (i64::MAX, u64::MAX - 1),
        (i64::MIN, u64::MAX),
    ] {
        assert_eq!(zigzag(v), z);
        assert_eq!(unzigzag(z), v);
    }
}

#[test]
fn parse_samples() {
    assert_eq!(Sample::parse("20.5"), dec(205, 1));
    assert_eq!(Sample::parse("-0.25"), dec(-25, 2));
    assert_eq!(Sample::parse("45"), dec(45, 0));
    assert_eq!(Sample::parse("007"), dec(7, 0));
    assert_eq!(Sample::parse("1.0000000001"), Sample::Float(1.0000000001));
    assert_eq!(Sample::parse("0.123456789"), dec(123456789, 9));
    assert_eq!(
        Sample::parse("9007199254740993"),
        Sample::Float(9007199254740992.0)
    );
    assert_eq!(Sample::parse("1e3"), Sample::Float(1000.0));
    assert_eq!(Sample::parse("+5"), Sample::Float(5.0));
    assert_eq!(Sample::parse(".5"), Sample::Float(0.5));
    assert_eq!(Sample::parse("5."), Sample::Float(5.0));
    for z in ["-0", "-0.0"] {
        let Sample::Float(f) = Sample::parse(z) else {
            panic!("{z}")
        };
        assert_eq!(f.to_bits(), (-0.0f64).to_bits(), "{z}");
    }
    for s in [
        "inf",
        "NaN",
        "unavailable",
        "",
        "\u{2212}3",
        " 20",
        "-",
        "1e999",
    ] {
        assert_eq!(Sample::parse(s), Sample::Gap, "{s:?}");
    }
}

#[test]
fn value_is_exact() {
    assert_eq!(dec(205, 1).value(), Some(20.5));
    assert_eq!(
        dec(1, 9).value(),
        Some("0.000000001".parse::<f64>().unwrap())
    );
    assert_eq!(Sample::Gap.value(), None);
}

fn random_sample(r: &mut Rng) -> Sample {
    match r.next() % 8 {
        0 => Sample::Gap,
        4 => Sample::parse("-0.0"),
        1 | 2 => {
            let f = f64::from_bits(r.next());
            Sample::Float(if f.is_finite() { f } else { 0.5 })
        }
        3 => {
            // Big mantissas that overflow once rescaled.
            let m = (r.next() % (1 << 53)) as i64;
            dec(
                if r.next().is_multiple_of(2) { m } else { -m },
                (r.next() % 10) as u8,
            )
        }
        _ => {
            let m = (r.next() % 2_000_000) as i64 - 1_000_000;
            dec(m, (r.next() % 10) as u8)
        }
    }
}

#[test]
fn lossless_random_blocks() {
    let mut r = Rng(42);
    for _ in 0..10_000 {
        let hour = (r.next() % 500_000) as i64;
        let start = hour * 3_600_000;
        let n = (r.next() % 40) as usize;
        let mut pts: Vec<(i64, Sample)> = (0..n)
            .map(|_| (start + (r.next() % 3_600_000) as i64, random_sample(&mut r)))
            .collect();
        pts.sort_by_key(|p| p.0);
        if n > 2 {
            pts[1].0 = pts[0].0; // an equal time
        }
        let back = decode(hour, &encode(hour, &pts).unwrap()).unwrap();
        assert_eq!(back.len(), pts.len());
        for (a, b) in pts.iter().zip(&back) {
            assert_eq!(a.0, b.0);
            assert_eq!(a.1.value().map(f64::to_bits), b.1.value().map(f64::to_bits));
            assert_eq!(a.1 == Sample::Gap, b.1 == Sample::Gap);
        }
    }
}

#[test]
fn mixed_scales_and_overflow() {
    let pts = vec![(0, Sample::parse("20")), (1, Sample::parse("20.25"))];
    let bytes = encode(0, &pts).unwrap();
    assert_eq!(bytes[1], 2);
    let back = decode(0, &bytes).unwrap();
    assert_eq!(back, vec![(0, dec(2000, 2)), (1, dec(2025, 2))]);
    assert_eq!(back[0].1.value(), Some(20.0));

    let pts = vec![
        (0, Sample::parse("900719925474099")),
        (1, Sample::parse("0.123456789")),
    ];
    let back = decode(0, &encode(0, &pts).unwrap()).unwrap();
    assert_eq!(back[0].1, Sample::Float(900719925474099.0));
    assert_eq!(back[1].1, dec(123456789, 9));
}

#[test]
fn errors() {
    let mut b = VECTOR.to_vec();
    b[0] = 2;
    assert_eq!(decode(0, &b), Err(CodecError::Version(2)));
    b = VECTOR.to_vec();
    b[1] = 10;
    assert_eq!(decode(0, &b), Err(CodecError::Scale(10)));
    assert_eq!(
        decode(0, &VECTOR[..VECTOR.len() - 3]),
        Err(CodecError::Truncated)
    );
    b = VECTOR.to_vec();
    b.push(0);
    assert_eq!(decode(0, &b), Err(CodecError::Trailing));
    b = VECTOR.to_vec();
    b[18] = 2; // the float's kind byte
    assert_eq!(decode(0, &b), Err(CodecError::Kind(2)));
    b = VECTOR.to_vec();
    b[2] = 5; // one more point than the data holds
    assert_eq!(decode(0, &b), Err(CodecError::Count));
    assert_eq!(
        encode(0, &[(5, Sample::Gap), (4, Sample::Gap)]),
        Err(CodecError::Unsorted)
    );
    assert_eq!(
        encode(0, &[(3_600_000, Sample::Gap)]),
        Err(CodecError::OutsideHour(3_600_000))
    );
    assert_eq!(
        encode(1, &[(5, Sample::Gap)]),
        Err(CodecError::OutsideHour(5))
    );
    // A gap of 0x0FFFFFFF ms runs past the hour.
    assert!(matches!(
        decode(0, &[1, 0, 1, 0xFE, 0xFF, 0xFF, 0x7F, 0]),
        Err(CodecError::OutsideHour(_))
    ));
}

#[test]
fn merge_rules() {
    let a = vec![(10, dec(1, 0)), (30, dec(3, 0))];
    let b = vec![
        (30, dec(3, 0)),
        (20, dec(2, 0)),
        (30, dec(4, 0)),
        (10, Sample::Gap),
    ];
    let m = merge(a, b);
    assert_eq!(
        m,
        vec![
            (10, dec(1, 0)),
            (10, Sample::Gap),
            (20, dec(2, 0)),
            (30, dec(3, 0)),
            (30, dec(4, 0))
        ]
    );
}

#[test]
fn size_synthetic() {
    let mut r = Rng(7);
    let mut m: i64 = 200;
    let pts: Vec<_> = (0..120)
        .map(|i| {
            m += (r.next() % 3) as i64 - 1;
            (i * 30_000, dec(m, 1))
        })
        .collect();
    let n = encode(0, &pts).unwrap().len();
    let per = n as f64 / 120.0;
    println!("synthetic: {per:.2} bytes per reading");
    assert!(per <= 4.5, "{per}");
}

#[test]
fn size_real() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/dyson-7d.csv");
    let Ok(text) = std::fs::read_to_string(path) else {
        println!("skipping size_real: tests/fixtures/dyson-7d.csv is missing");
        return;
    };
    use std::collections::BTreeMap;
    let mut by: BTreeMap<(String, i64), Vec<(i64, Sample)>> = BTreeMap::new();
    for line in text.lines().skip(1) {
        let mut it = line.splitn(3, ',');
        let (Some(e), Some(ms), Some(st)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        let Ok(ms) = ms.parse::<i64>() else { continue };
        by.entry((e.to_string(), ms.div_euclid(3_600_000)))
            .or_default()
            .push((ms, Sample::parse(st)));
    }
    let (mut tb, mut tn) = (0usize, 0usize);
    let mut per: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for ((e, hour), mut pts) in by {
        pts.sort_by_key(|p| p.0);
        let n = encode(hour, &pts).unwrap().len();
        let s = per.entry(e).or_default();
        s.0 += n;
        s.1 += pts.len();
        tb += n;
        tn += pts.len();
    }
    for (e, (b, n)) in &per {
        println!("{e}: {:.2} bytes per reading", *b as f64 / *n as f64);
    }
    assert!(tn > 0);
    let overall = tb as f64 / tn as f64;
    println!("overall: {overall:.2} bytes per reading");
    assert!(overall < 6.0);
}
