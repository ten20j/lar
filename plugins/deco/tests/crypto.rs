//! Tests for the Deco's crypto (card CR). Expected values come from RFCs or from `/usr/bin/openssl`.

use lar_plugin_deco::crypto::{
    AesKeys, CryptoError, FixedRandom, Random, RsaKey, SystemRandom, b64_decode, b64_encode,
    md5_hex, quote_plus, sign_text,
};
use rsa::{BoxedUint, Pkcs1v15Encrypt, PrivateKey};

// The mock Deco's test keys, copied from tools/mock-deco/src/keys.rs (this crate must not depend
// on the mock for these). The private halves are public: they protect nothing.
const PW_N: &str = "cf1b03db4a66d96ad7c527c767855b5a38a3cf4766c7af6a1d0ed908173fc310580499e52480f3a716f77a80dc6a280e2b7ec06febac51b13fe7585f8b45b748a3a367a8e87a822691a8d931d8d1122fe5c7d9ec86f413d48316d38fc03748dac4bef0cd28420fe444f81b3902247e43bc6270289ca61d0b3477e21fa0bb4cc3";
const PW_D: &str = "a2c268557e3335ca71a7cf8b361fe79b0fc82cadc0684dc2e6f3343cd7889493d3984a197a869cf543675a2ecb09e250c07dec5e08a873cb089d9725ff1ddadb21088f44e5c3c0ae3c53de2bc6272da6d5d62b906057b8e930e625332b131ddf383247754239dc0c7b7c390e9e4215469635f8c25c6d16e938da6813fbb65481";
const PW_P: &str = "efc6828583cd0dd8e94e6c4f1e909d7dcc5a30346d9153d7f73012bccd8520db78f136b94c058724d897082dc143b63809eba30198e2a22469e115929625d105";
const PW_Q: &str = "dd1e95626f0d7dea94b30bf16b2fbc708d13a16a6bbc7da7e1514a4802f7c73346f1e9ea752c3d52e8f4bc254d5c4542468fdb95c56aa1854a9c5c8117e4b127";
const SG_N: &str = "c0f9e789dc57bc41c1764c99d3f6d9b09bc9829aa7e3195c003b2efc1d825b27b962c17b2b6761a4979ee343f7fecb122ce15e01b49c039c27cba1af007ba685";
const SG_D: &str = "57e37968784a1d1b7599035a2c07892dbe46108d8f5906fbb7bf3caee661b051a480624d701159a4c751d51d53feab621afb4ac146240899f1251535d6b8de21";
const SG_P: &str = "eae76ded3c62b7de3e9e4bb8d0760f45b526cabb697a1f6bedc49508fb4f7357";
const SG_Q: &str = "d24e881024af5c64d6a5a3d52e04a807f86728e21be1560971d1c00cc54dc783";
const E: &str = "010001";

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
        .collect()
}

fn big(s: &str) -> BoxedUint {
    BoxedUint::from_be_slice_vartime(&unhex(s))
}

fn private(n: &str, d: &str, p: &str, q: &str) -> PrivateKey {
    PrivateKey::from_components(big(n), big(E), big(d), vec![big(p), big(q)]).expect("key")
}

/// Random bytes without zeros, so PKCS#1 padding never has to draw again.
fn stream() -> FixedRandom {
    FixedRandom::new((1u8..=250).collect())
}

// ---------- MD5 ----------

#[test]
fn md5_rfc1321_suite() {
    let cases = [
        ("", "d41d8cd98f00b204e9800998ecf8427e"),
        ("a", "0cc175b9c0f1b6a831c399e269772661"),
        ("abc", "900150983cd24fb0d6963f7d28e17f72"),
        ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
        (
            "abcdefghijklmnopqrstuvwxyz",
            "c3fcd3d76192e4007dfb496cca67e13b",
        ),
        (
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
            "d174ab98d277d9f5a5611c2c9f419d9f",
        ),
        (
            "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
            "57edf4a22be3c955ac49da2e2107b67a",
        ),
    ];
    for (input, want) in cases {
        assert_eq!(md5_hex(input.as_bytes()), want, "md5 of {input:?}");
    }
}

#[test]
fn md5_of_admin_and_password() {
    // printf '%s' adminpassword | /usr/bin/openssl md5
    assert_eq!(
        md5_hex(b"adminpassword"),
        "e3274be5c857fb42ab72d786e281b4b8"
    );
}

// ---------- base64 ----------

#[test]
fn base64_rfc4648_vectors_both_ways() {
    let cases = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];
    for (plain, b64) in cases {
        assert_eq!(b64_encode(plain.as_bytes()), b64);
        assert_eq!(b64_decode(b64).expect("decodes"), plain.as_bytes());
    }
}

#[test]
fn base64_uses_the_standard_alphabet() {
    assert_eq!(b64_encode(&[0xfb, 0xff, 0xfe]), "+//+");
    assert_eq!(b64_decode("+//+").expect("decodes"), [0xfb, 0xff, 0xfe]);
    // The URL-safe characters are not accepted.
    assert_eq!(b64_decode("-__-"), Err(CryptoError::Base64));
}

#[test]
fn base64_round_trips_every_length_and_byte() {
    let all: Vec<u8> = (0..=255u8).collect();
    for len in 0..=all.len() {
        let enc = b64_encode(&all[..len]);
        assert_eq!(b64_decode(&enc).expect("decodes"), &all[..len]);
    }
}

#[test]
fn base64_rejects_bad_input() {
    for bad in [
        "Zg=",      // length not a multiple of 4
        "Zg",       // no padding
        "Z===",     // too much padding
        "Zm9v!A==", // bad character
        "Zg==Zg==", // padding in the middle
        "Zm9v ",    // whitespace is not ignored
        "Zm 9",     // whitespace inside
        "Zm9v\n",   // newline, and a length of 5
        "Zg=a",     // padding followed by data
        "é123",     // not ASCII
    ] {
        assert_eq!(b64_decode(bad), Err(CryptoError::Base64), "input {bad:?}");
    }
}

// ---------- quote_plus ----------

/// A tiny decoder, written separately from the code under test, for the round trip below.
fn unquote_plus(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).expect("hex"));
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

#[test]
fn quote_plus_matches_python() {
    assert_eq!(quote_plus("a b+c/d=e"), "a+b%2Bc%2Fd%3De");
    assert_eq!(quote_plus("A-Za-z0-9_.-~"), "A-Za-z0-9_.-~");
    assert_eq!(quote_plus("é"), "%C3%A9");
    assert_eq!(quote_plus("&%\n"), "%26%25%0A");
    assert_eq!(quote_plus(""), "");
}

#[test]
fn quote_plus_round_trips_a_long_base64_string() {
    let data: Vec<u8> = (0..750u32).map(|i| (i * 7 + 3) as u8).collect();
    let text = b64_encode(&data);
    assert_eq!(text.len(), 1000);
    let quoted = quote_plus(&text);
    assert!(quoted.contains("%2B") || quoted.contains("%2F") || quoted.contains("%3D"));
    // A '+' in base64 must become %2B, so no '+' may be left in the quoted text.
    assert!(!quoted.contains('+'));
    assert_eq!(unquote_plus(&quoted), text.as_bytes());
    assert_eq!(
        b64_decode(std::str::from_utf8(&unquote_plus(&quoted)).expect("utf8")),
        Ok(data)
    );
}

// ---------- AES ----------

fn fixed_keys() -> AesKeys {
    AesKeys::from_digits("1234567890123456", "6543210987654321").expect("keys")
}

#[test]
fn aes_matches_openssl() {
    // printf '%s' '{"operation":"read"}' | /usr/bin/openssl enc -aes-128-cbc \
    //   -K 31323334353637383930313233343536 -iv 36353433323130393837363534333231 -base64 -A
    // (the hex is the ASCII of the digits). The output is in fixtures/crypto/aes.txt.
    let want = include_str!("fixtures/crypto/aes.txt")
        .lines()
        .find(|l| !l.starts_with('#') && !l.is_empty())
        .expect("a vector line");
    assert_eq!(want, "fRWsWuU+ZK9hMddivIRSDu2X77PSFh50KGPf9hkkHag=");
    let keys = fixed_keys();
    assert_eq!(keys.encrypt_b64(br#"{"operation":"read"}"#), want);
    assert_eq!(
        keys.decrypt_b64(want).expect("decrypts"),
        br#"{"operation":"read"}"#
    );
}

#[test]
fn aes_round_trips_many_lengths() {
    let keys = fixed_keys();
    for len in [0usize, 1, 15, 16, 17, 31, 32, 1000] {
        let plain: Vec<u8> = (0..len).map(|i| (i * 31 + 7) as u8).collect();
        let enc = keys.encrypt_b64(&plain);
        // PKCS#7 always adds 1 to 16 bytes.
        let raw = b64_decode(&enc).expect("base64");
        assert_eq!(raw.len(), (len / 16 + 1) * 16, "length {len}");
        assert_eq!(
            keys.decrypt_b64(&enc).expect("decrypts"),
            plain,
            "length {len}"
        );
    }
}

#[test]
fn aes_wrong_key_or_damaged_input_is_an_error_not_a_panic() {
    let keys = fixed_keys();
    let enc = keys.encrypt_b64(b"secret payload that spans two blocks");
    let other = AesKeys::from_digits("1234567890123457", "6543210987654321").expect("keys");
    assert_eq!(other.decrypt_b64(&enc), Err(CryptoError::Decrypt));
    assert_eq!(keys.decrypt_b64("not base64!"), Err(CryptoError::Base64));
    // Valid base64 that is not a whole number of AES blocks.
    assert_eq!(
        keys.decrypt_b64(&b64_encode(&[1, 2, 3])),
        Err(CryptoError::Decrypt)
    );
    assert_eq!(keys.decrypt_b64(""), Err(CryptoError::Decrypt));
}

#[test]
fn aes_from_digits_checks_its_input() {
    assert!(matches!(
        AesKeys::from_digits("123", "6543210987654321"),
        Err(CryptoError::Key(_))
    ));
    assert!(matches!(
        AesKeys::from_digits("1234567890123456", "65432109876543ab"),
        Err(CryptoError::Key(_))
    ));
    assert!(matches!(
        AesKeys::from_digits("12345678901234567", "6543210987654321"),
        Err(CryptoError::Key(_))
    ));
    let keys = fixed_keys();
    assert_eq!(keys.key_digits(), "1234567890123456");
    assert_eq!(keys.iv_digits(), "6543210987654321");
}

fn assert_good_digits(s: &str) {
    assert_eq!(s.len(), 16, "{s}");
    assert!(s.bytes().all(|b| b.is_ascii_digit()), "{s}");
    assert_ne!(s.as_bytes()[0], b'0', "leading zero in {s}");
}

#[test]
fn generated_keys_have_sixteen_digits_and_no_leading_zero() {
    for seed in 0u64..1000 {
        // Spread the seeds over the whole 64-bit range.
        let a = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).to_be_bytes();
        let b = (seed ^ 0xDEAD_BEEF)
            .wrapping_mul(0xD6E8_FEB8_6659_FD93)
            .to_be_bytes();
        let mut bytes = a.to_vec();
        bytes.extend_from_slice(&b);
        let keys = AesKeys::generate(&mut FixedRandom::new(bytes));
        assert_good_digits(keys.key_digits());
        assert_good_digits(keys.iv_digits());
    }
    // The edges of the byte range.
    for fill in [0x00u8, 0xff] {
        let keys = AesKeys::generate(&mut FixedRandom::new(vec![fill; 16]));
        assert_good_digits(keys.key_digits());
        assert_good_digits(keys.iv_digits());
    }
    let zero = AesKeys::generate(&mut FixedRandom::new(vec![0; 16]));
    assert_eq!(zero.key_digits(), "1000000000000000");
}

#[test]
fn generate_uses_the_stream_in_order() {
    let mut bytes = 5u64.to_be_bytes().to_vec();
    bytes.extend_from_slice(&6u64.to_be_bytes());
    let keys = AesKeys::generate(&mut FixedRandom::new(bytes));
    assert_eq!(keys.key_digits(), "1000000000000005");
    assert_eq!(keys.iv_digits(), "1000000000000006");
}

#[test]
fn aes_keys_debug_shows_no_digits() {
    let keys = fixed_keys();
    let shown = format!("{keys:?}");
    assert_eq!(shown, "AesKeys(<redacted>)");
    assert!(!shown.contains("1234567890123456"));
    assert!(!shown.contains("6543210987654321"));
    let pretty = format!("{keys:#?}");
    assert!(!pretty.contains("1234") && !pretty.contains("6543"));
}

// ---------- randomness ----------

#[test]
fn fixed_random_repeats_and_system_random_varies() {
    let mut f = FixedRandom::new(vec![1, 2, 3]);
    let mut buf = [0u8; 7];
    f.fill(&mut buf);
    assert_eq!(buf, [1, 2, 3, 1, 2, 3, 1]);
    f.fill(&mut buf[..2]);
    assert_eq!(&buf[..2], [2, 3]);

    let mut s = SystemRandom;
    let (mut a, mut b) = ([0u8; 32], [0u8; 32]);
    s.fill(&mut a);
    s.fill(&mut b);
    assert_ne!(a, b);
    assert_ne!(a, [0u8; 32]);
}

// ---------- RSA ----------

fn decrypt_all(key: &PrivateKey, len: usize, hex: &str) -> Vec<u8> {
    let mut out = Vec::new();
    assert_eq!(
        hex.len() % (2 * len),
        0,
        "hex length is a whole number of chunks"
    );
    for chunk in hex.as_bytes().chunks(2 * len) {
        let ct = unhex(std::str::from_utf8(chunk).expect("ascii"));
        out.extend(key.decrypt(Pkcs1v15Encrypt, &ct).expect("decrypts"));
    }
    out
}

fn plain(n: usize) -> Vec<u8> {
    (0..n).map(|i| b'a' + (i % 26) as u8).collect()
}

#[test]
fn rsa_1024_chunks_and_round_trips() {
    let key = RsaKey::from_hex(PW_N, E).expect("key");
    assert_eq!(key.len(), 128);
    assert!(!key.is_empty());
    let private = private(PW_N, PW_D, PW_P, PW_Q);
    // (input length, chunks): 117 bytes is the most one chunk holds.
    for (n, chunks) in [(0usize, 0usize), (1, 1), (117, 1), (118, 2), (300, 3)] {
        let hex = key.encrypt_hex(&plain(n), &mut stream()).expect("encrypts");
        assert_eq!(hex.len(), chunks * 2 * 128, "{n} bytes");
        assert!(
            hex.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert_eq!(decrypt_all(&private, 128, &hex), plain(n), "{n} bytes");
    }
}

#[test]
fn rsa_512_chunks_and_round_trips() {
    let key = RsaKey::from_hex(SG_N, E).expect("key");
    assert_eq!(key.len(), 64);
    let private = private(SG_N, SG_D, SG_P, SG_Q);
    // 53 bytes is the most one chunk holds.
    for (n, chunks) in [(53usize, 1usize), (54, 2), (120, 3)] {
        let hex = key.encrypt_hex(&plain(n), &mut stream()).expect("encrypts");
        assert_eq!(hex.len(), chunks * 2 * 64, "{n} bytes");
        assert_eq!(decrypt_all(&private, 64, &hex), plain(n), "{n} bytes");
    }
}

#[test]
fn rsa_with_a_fixed_stream_is_repeatable_and_matches_the_openssl_checked_vector() {
    let key = RsaKey::from_hex(PW_N, E).expect("key");
    let input = b"0123456789".repeat(13);
    let a = key.encrypt_hex(&input, &mut stream()).expect("encrypts");
    let b = key.encrypt_hex(&input, &mut stream()).expect("encrypts");
    assert_eq!(a, b);
    // A different stream gives a different ciphertext: the padding really is random.
    let c = key
        .encrypt_hex(&input, &mut FixedRandom::new(vec![9, 8, 7, 6, 5]))
        .expect("encrypts");
    assert_ne!(a, c);
    let vector = include_str!("fixtures/crypto/rsa.txt")
        .lines()
        .find(|l| !l.starts_with('#') && !l.is_empty())
        .expect("a vector line");
    assert_eq!(a, vector);
}

#[test]
fn rsa_from_hex_accepts_upper_case() {
    let key = RsaKey::from_hex(&PW_N.to_uppercase(), E).expect("key");
    assert_eq!(key.len(), 128);
}

/// `from_hex` with public keys of the sizes in the plan's section 2.1. The plan only abbreviates
/// Jim's real keys (`D1E7…BFD`, `E528…BA53`), so these are the mock Deco's keys, which have the
/// same sizes: 1024 bits for passwords and 512 bits for signing.
#[test]
fn rsa_key_lengths_match_the_decos() {
    assert_eq!(RsaKey::from_hex(PW_N, E).expect("key").len(), 128);
    assert_eq!(RsaKey::from_hex(SG_N, E).expect("key").len(), 64);
    assert_eq!(
        format!("{:?}", RsaKey::from_hex(SG_N, E).expect("key")),
        "RsaKey(64 bytes)"
    );
}

#[test]
fn rsa_from_hex_rejects_bad_keys() {
    let odd = &PW_N[1..];
    for (n, e) in [
        (odd, E),        // odd number of hex digits
        (PW_N, "10001"), // odd exponent digits
        (PW_N, "00"),    // e = 0
        (PW_N, "0000"),  // e = 0
        (PW_N, "zz"),    // not hex
        (PW_N, ""),      // empty exponent
        ("", E),         // empty modulus
        ("0000", E),     // n = 0
        ("c1", E),       // far too small a modulus
        (
            "cf1b03db4a66d96ad7c527c767855b5a38a3cf4766c7af6a1d0ed908173fc310580499e52480f3a716f77a80dc6a280e2b7ec06febac51b13fe7585f8b45b748a3a367a8e87a822691a8d931d8d1122fe5c7d9ec86f413d48316d38fc03748dac4bef0cd28420fe444f81b3902247e43bc6270289ca61d0b3477e21fa0bb4cc2",
            E,
        ), // even modulus
    ] {
        let got = RsaKey::from_hex(n, e);
        assert!(
            matches!(got, Err(CryptoError::Key(_))),
            "n={} e={e}: {got:?}",
            &n[..n.len().min(8)]
        );
    }
}

// ---------- the signature text ----------

#[test]
fn sign_text_is_exact() {
    assert_eq!(
        sign_text(
            &fixed_keys(),
            "0123456789abcdef0123456789abcdef",
            138_227_422,
            24
        ),
        "k=1234567890123456&i=6543210987654321&h=0123456789abcdef0123456789abcdef&s=138227446"
    );
    assert_eq!(
        sign_text(&fixed_keys(), "h", 0, 0),
        "k=1234567890123456&i=6543210987654321&h=h&s=0"
    );
}
