//! The mock's HTTP side: routing, request decoding (RSA signature, AES body) and the answers.
//! Written from the protocol notes alone (Phase 4 plan section 2.2). It does its own base64,
//! URL decoding and raw RSA, so it shares nothing with `lar-plugin-deco`.

use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};
use std::sync::{Mutex, MutexGuard, PoisonError};

use aes::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use md5::{Digest, Md5};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::{Fault, MockClient, MockUnit, keys};

/// The first `seq` the mock hands out; each `auth` request moves it on by 1000.
const FIRST_SEQ: u64 = 138_227_422;

/// Raw RSA with PKCS#1 v1.5 padding, built on `BoxedUint` because the `rsa` crate's padding
/// schemes are behind a feature this crate does not enable. Hidden: for the mock and its tests.
pub mod rawrsa {
    use rsa::BoxedUint;

    use super::Random;

    /// One RSA key: the modulus, the public exponent and, for private keys, the private one.
    #[derive(Clone)]
    pub struct Rsa {
        n: BoxedUint,
        e: BoxedUint,
        d: Option<BoxedUint>,
        size: usize,
    }

    /// Decodes a hex string (either case). `None` when it is not hex.
    pub fn from_hex(s: &str) -> Option<Vec<u8>> {
        if !s.len().is_multiple_of(2) || !s.is_ascii() {
            return None;
        }
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
            .collect()
    }

    /// Encodes bytes as lowercase hex.
    pub fn to_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    impl Rsa {
        /// Builds a key from hex components. `d` is `None` for a public key.
        pub fn from_hex(n: &str, e: &str, d: Option<&str>) -> Option<Rsa> {
            let nb = from_hex(n)?;
            let big = |s: &str| from_hex(s).map(|b| BoxedUint::from_be_slice_vartime(&b));
            let n_int = BoxedUint::from_be_slice_vartime(&nb);
            Some(Rsa {
                size: nb.len(),
                e: big(e)?,
                d: match d {
                    Some(d) => Some(big(d)?),
                    None => None,
                },
                n: n_int,
            })
        }

        /// The modulus length in bytes.
        pub fn size(&self) -> usize {
            self.size
        }

        /// `input ^ exp mod n`, written big-endian and zero-padded to the key length.
        fn pow(&self, input: &[u8], exp: &BoxedUint) -> Option<Vec<u8>> {
            if input.len() != self.size {
                return None;
            }
            let modulus = self.n.to_odd().into_option()?;
            let base = BoxedUint::from_be_slice(input, self.n.bits_precision()).ok()?;
            if base >= self.n {
                return None;
            }
            let out = base.pow_mod(exp, &modulus).to_be_bytes();
            let mut v = vec![0u8; self.size.saturating_sub(out.len())];
            v.extend_from_slice(&out[out.len().saturating_sub(self.size)..]);
            Some(v)
        }

        /// PKCS#1 v1.5 encryption of one chunk of at most `size - 11` bytes.
        pub fn encrypt(&self, msg: &[u8], rng: &mut Random) -> Option<Vec<u8>> {
            if msg.len() + 11 > self.size {
                return None;
            }
            let mut em = vec![0u8; self.size];
            em[1] = 2;
            let pad_end = self.size - msg.len() - 1;
            for b in &mut em[2..pad_end] {
                // Padding bytes must not be zero.
                *b = loop {
                    let mut one = [0u8; 1];
                    rng.fill(&mut one);
                    if one[0] != 0 {
                        break one[0];
                    }
                };
            }
            em[pad_end + 1..].copy_from_slice(msg);
            self.pow(&em, &self.e)
        }

        /// PKCS#1 v1.5 decryption of one block. `None` when the padding is wrong.
        pub fn decrypt(&self, ct: &[u8]) -> Option<Vec<u8>> {
            let em = self.pow(ct, self.d.as_ref()?)?;
            if em.first() != Some(&0) || em.get(1) != Some(&2) {
                return None;
            }
            let sep = em.iter().skip(2).position(|b| *b == 0)? + 2;
            if sep < 10 {
                return None;
            }
            Some(em[sep + 1..].to_vec())
        }

        /// Encrypts a long message in chunks of `size - 11` bytes, each chunk's ciphertext as
        /// lowercase hex, joined.
        pub fn encrypt_chunked_hex(&self, msg: &[u8], rng: &mut Random) -> Option<String> {
            let step = self.size.checked_sub(11)?;
            let mut out = String::new();
            for chunk in msg.chunks(step.max(1)) {
                out.push_str(&to_hex(&self.encrypt(chunk, rng)?));
            }
            Some(out)
        }

        /// Reverses [`Rsa::encrypt_chunked_hex`].
        pub fn decrypt_chunked_hex(&self, hex: &str) -> Option<Vec<u8>> {
            let step = self.size * 2;
            if hex.is_empty() || !hex.is_ascii() || !hex.len().is_multiple_of(step) {
                return None;
            }
            let mut out = Vec::new();
            for i in (0..hex.len()).step_by(step) {
                out.extend(self.decrypt(&from_hex(&hex[i..i + step])?)?);
            }
            Some(out)
        }
    }
}

use rawrsa::Rsa;

/// A small non-cryptographic random generator. The mock's tokens need to be unpredictable
/// between runs, not secret, and this crate has no random-number dependency.
pub struct Random(u64);

impl Random {
    /// A generator seeded from the clock and the process-wide hash randomness.
    pub fn new() -> Random {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        h.write_u64(nanos);
        Random(h.finish())
    }

    /// The next 64 random bits (splitmix64).
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Fills the buffer with random bytes.
    pub fn fill(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(8) {
            let r = self.next_u64().to_le_bytes();
            chunk.copy_from_slice(&r[..chunk.len()]);
        }
    }

    /// `n` random bytes as `2 * n` lowercase hex digits.
    pub fn hex(&mut self, n: usize) -> String {
        let mut b = vec![0u8; n];
        self.fill(&mut b);
        rawrsa::to_hex(&b)
    }

    /// A random 16-digit decimal number with no leading zero.
    pub fn digits16(&mut self) -> String {
        (1_000_000_000_000_000 + self.next_u64() % 9_000_000_000_000_000).to_string()
    }
}

impl Default for Random {
    fn default() -> Self {
        Random::new()
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard base64 with padding. `None` on any other character or a bad length.
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let s = s.as_bytes();
    if !s.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    for (idx, quad) in s.chunks(4).enumerate() {
        let last = (idx + 1) * 4 == s.len();
        let pad = quad.iter().rev().take_while(|b| **b == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for b in &quad[..4 - pad] {
            let v = B64.iter().position(|c| c == b)? as u32;
            n = (n << 6) | v;
        }
        n <<= 6 * pad as u32;
        out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
    }
    Some(out)
}

/// Decodes `%XX` escapes and `+` as a space, as a form body needs. `None` on a bad escape or
/// bytes that are not UTF-8.
pub fn url_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = s.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// Encodes like Python's `quote_plus`: letters, digits and `_.-~` stay, a space is `+`.
pub fn quote_plus(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn aes_encrypt(key: &[u8], iv: &[u8], plain: &[u8]) -> Option<Vec<u8>> {
    let enc = cbc::Encryptor::<aes::Aes128>::new_from_slices(key, iv).ok()?;
    Some(enc.encrypt_padded_vec::<Pkcs7>(plain))
}

fn aes_decrypt(key: &[u8], iv: &[u8], cipher: &[u8]) -> Option<Vec<u8>> {
    let dec = cbc::Decryptor::<aes::Aes128>::new_from_slices(key, iv).ok()?;
    dec.decrypt_padded_vec::<Pkcs7>(cipher).ok()
}

struct Session {
    stok: String,
    cookie: String,
}

/// Everything the handlers share, behind one lock that is never held across an `.await`.
pub(crate) struct Inner {
    password: String,
    attempts_left: u32,
    logins: u32,
    requests: Vec<String>,
    sign_errors: Vec<String>,
    units: Vec<MockUnit>,
    clients: Vec<(String, Vec<MockClient>)>,
    faults: VecDeque<Fault>,
    session: Option<Session>,
    next_seq: u64,
    last_seq: u64,
    rng: Random,
    password_key: Rsa,
    signing_key: Rsa,
}

/// The shared state of one running mock.
pub(crate) struct Shared {
    inner: Mutex<Inner>,
    shutdown: watch::Receiver<bool>,
}

impl Shared {
    /// Builds the state for a mock with this password and number of login attempts.
    pub(crate) fn new(
        password: &str,
        attempts: u32,
        shutdown: watch::Receiver<bool>,
    ) -> anyhow::Result<Shared> {
        let password_key = Rsa::from_hex(
            keys::password::N,
            keys::password::E,
            Some(keys::password::D),
        );
        let signing_key = Rsa::from_hex(keys::signing::N, keys::signing::E, Some(keys::signing::D));
        let (Some(password_key), Some(signing_key)) = (password_key, signing_key) else {
            anyhow::bail!("the fixed test keys are not valid hex");
        };
        Ok(Shared {
            inner: Mutex::new(Inner {
                password: password.to_string(),
                attempts_left: attempts,
                logins: 0,
                requests: Vec::new(),
                sign_errors: Vec::new(),
                units: Vec::new(),
                clients: Vec::new(),
                faults: VecDeque::new(),
                session: None,
                next_seq: FIRST_SEQ,
                last_seq: FIRST_SEQ,
                rng: Random::new(),
                password_key,
                signing_key,
            }),
            shutdown,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic in a handler must not hide the state from the test that is reading it.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn set_units(&self, units: Vec<MockUnit>) {
        self.lock().units = units;
    }

    pub(crate) fn set_clients(&self, unit_mac: &str, clients: Vec<MockClient>) {
        let key = unit_mac.to_ascii_lowercase();
        let mut g = self.lock();
        match g.clients.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = clients,
            None => g.clients.push((key, clients)),
        }
    }

    pub(crate) fn fail_next(&self, n: usize, fault: Fault) {
        let mut g = self.lock();
        for _ in 0..n {
            g.faults.push_back(fault);
        }
    }

    pub(crate) fn kick(&self) {
        self.lock().session = None;
    }

    pub(crate) fn logins(&self) -> u32 {
        self.lock().logins
    }

    pub(crate) fn requests(&self) -> Vec<String> {
        self.lock().requests.clone()
    }

    pub(crate) fn sign_errors(&self) -> Vec<String> {
        self.lock().sign_errors.clone()
    }
}

/// One decoded encrypted request: the AES key and IV it used (the answer uses them too) and
/// its payload.
struct Req {
    key: Vec<u8>,
    iv: Vec<u8>,
    payload: Value,
}

fn field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// Decodes `sign=…&data=…`, checks the signature fields and decrypts the payload. Every
/// signature problem goes to `sign_errors`. `None` means the request is unusable.
fn decode_request(g: &mut Inner, body: &[u8]) -> Option<Req> {
    let Ok(text) = std::str::from_utf8(body) else {
        g.sign_errors.push("body is not UTF-8".into());
        return None;
    };
    let fields: Vec<(String, String)> = text
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .filter_map(|(k, v)| Some((k.to_string(), url_decode(v)?)))
        .collect();
    let (Some(sign), Some(data)) = (field(&fields, "sign"), field(&fields, "data")) else {
        g.sign_errors.push("body lacks sign or data".into());
        return None;
    };
    let Some(plain) = g.signing_key.decrypt_chunked_hex(sign) else {
        g.sign_errors
            .push("sign does not decrypt with the signing key in 64-byte chunks".into());
        return None;
    };
    let plain = String::from_utf8_lossy(&plain).into_owned();
    let get = |name: &str| {
        plain
            .split('&')
            .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
            .map(str::to_string)
    };
    let (Some(k), Some(i), Some(h), Some(s)) = (get("k"), get("i"), get("h"), get("s")) else {
        g.sign_errors
            .push("sign lacks one of k, i, h, s".to_string());
        return None;
    };
    let digits =
        |v: &str| v.len() == 16 && v.bytes().all(|b| b.is_ascii_digit()) && !v.starts_with('0');
    if !digits(&k) || !digits(&i) {
        g.sign_errors
            .push("k and i must be 16 decimal digits with no leading zero".into());
        return None;
    }
    let expected_h = rawrsa::to_hex(&Md5::digest(format!("admin{}", g.password).as_bytes()));
    if h != expected_h {
        g.sign_errors.push("h is not md5(admin + password)".into());
    }
    let expected_s = g.last_seq + data.len() as u64;
    if s != expected_s.to_string() {
        g.sign_errors
            .push(format!("s was {s}, expected {expected_s}"));
    }
    let Some(cipher) = b64_decode(data) else {
        g.sign_errors.push("data is not base64".into());
        return None;
    };
    let Some(plain) = aes_decrypt(k.as_bytes(), i.as_bytes(), &cipher) else {
        g.sign_errors
            .push("data does not decrypt with k and i".into());
        return None;
    };
    let Ok(payload) = serde_json::from_slice(&plain) else {
        g.sign_errors.push("decrypted data is not JSON".into());
        return None;
    };
    Some(Req {
        key: k.into_bytes(),
        iv: i.into_bytes(),
        payload,
    })
}

fn json_response(status: StatusCode, body: String) -> Response {
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        body,
    )
        .into_response()
}

fn plain(value: &Value) -> Response {
    json_response(StatusCode::OK, value.to_string())
}

fn empty(status: StatusCode) -> Response {
    status.into_response()
}

/// Encrypts an answer with the request's key and IV.
fn encrypted(req: &Req, value: &Value) -> Response {
    match aes_encrypt(&req.key, &req.iv, value.to_string().as_bytes()) {
        Some(c) => plain(&json!({ "data": b64_encode(&c) })),
        None => empty(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

fn name64(s: &str) -> String {
    b64_encode(s.as_bytes())
}

fn client_json(c: &MockClient) -> Value {
    json!({
        "mac": c.mac, "name": name64(&c.name), "ip": c.ip, "online": c.online,
        "connection_type": c.connection_type, "interface": c.interface,
        "up_speed": 0, "down_speed": 0,
    })
}

fn unit_json(u: &MockUnit) -> Value {
    let mut v = json!({
        "mac": u.mac, "device_ip": u.ip, "role": if u.main { "master" } else { "slave" },
        "nickname": u.nickname, "device_model": u.model, "hardware_ver": "1.0",
        "software_ver": "1.0.0", "inet_status": "online", "group_status": "connected",
    });
    if let (Some(name), Some(obj)) = (&u.custom_nickname, v.as_object_mut()) {
        obj.insert("custom_nickname".into(), Value::String(name64(name)));
    }
    v
}

/// The clients of one unit, or every client once for `default`.
fn clients_for(g: &Inner, device_mac: &str) -> Vec<Value> {
    let want = device_mac.to_ascii_lowercase();
    if want != "default" {
        let list = g.clients.iter().find(|(k, _)| *k == want);
        return list.map_or_else(Vec::new, |(_, l)| l.iter().map(client_json).collect());
    }
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for c in g.clients.iter().flat_map(|(_, l)| l) {
        let mac = c.mac.to_ascii_lowercase();
        if !seen.contains(&mac) {
            seen.push(mac);
            out.push(client_json(c));
        }
    }
    out
}

/// The single handler for every path; the Deco's URLs are all under `/cgi-bin/luci/`.
pub(crate) async fn handle(
    State(shared): State<std::sync::Arc<Shared>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(rest) = uri.path().strip_prefix("/cgi-bin/luci/;stok=") else {
        return empty(StatusCode::NOT_FOUND);
    };
    let (stok, route) = rest.split_once('/').unwrap_or((rest, ""));
    let form = uri
        .query()
        .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("form=")))
        .unwrap_or("");
    match (route, form) {
        ("login", "keys") => {
            let mut g = shared.lock();
            g.requests.push("keys".into());
            plain(&json!({
                "result": {"username": "", "password": [
                    keys::password::N.to_uppercase(), keys::password::E.to_uppercase()]},
                "error_code": 0,
            }))
        }
        ("login", "auth") => {
            let mut g = shared.lock();
            g.requests.push("auth".into());
            let seq = g.next_seq;
            g.last_seq = seq;
            g.next_seq += 1000;
            plain(&json!({
                "result": {"key": [
                    keys::signing::N.to_uppercase(), keys::signing::E.to_uppercase()],
                    "seq": seq},
                "error_code": 0,
            }))
        }
        ("login", "login") => login(&shared, &body),
        (r, _) if r.starts_with("admin/") => admin(&shared, stok, form, &headers, &body).await,
        _ => empty(StatusCode::NOT_FOUND),
    }
}

fn login(shared: &Shared, body: &[u8]) -> Response {
    let mut g = shared.lock();
    g.requests.push("login".into());
    g.logins += 1;
    let Some(req) = decode_request(&mut g, body) else {
        return empty(StatusCode::BAD_REQUEST);
    };
    if g.attempts_left == 0 {
        return empty(StatusCode::FORBIDDEN);
    }
    let given = req
        .payload
        .pointer("/params/password")
        .and_then(Value::as_str)
        .and_then(|hex| g.password_key.decrypt_chunked_hex(hex));
    if given.as_deref() != Some(g.password.as_bytes()) {
        g.attempts_left -= 1;
        let left = g.attempts_left;
        return encrypted(
            &req,
            &json!({"error_code": -5002, "result": {"attemptsAllowed": left}}),
        );
    }
    let stok = g.rng.hex(16);
    let cookie = g.rng.hex(16);
    g.session = Some(Session {
        stok: stok.clone(),
        cookie: cookie.clone(),
    });
    let mut resp = encrypted(&req, &json!({"error_code": 0, "result": {"stok": stok}}));
    if let Ok(v) = HeaderValue::from_str(&format!("sysauth={cookie}; path=/")) {
        resp.headers_mut().insert(header::SET_COOKIE, v);
    }
    resp
}

async fn admin(
    shared: &Shared,
    stok: &str,
    form: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Response {
    let fault_or_answer = {
        let mut g = shared.lock();
        let Some(req) = decode_request(&mut g, body) else {
            g.requests.push(form.to_string());
            return empty(StatusCode::BAD_REQUEST);
        };
        let device_mac = req
            .payload
            .pointer("/params/device_mac")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_string();
        g.requests.push(if form == "client_list" {
            format!("client_list {}", device_mac.to_ascii_lowercase())
        } else {
            form.to_string()
        });
        if let Some(fault) = g.faults.pop_front() {
            Err(fault)
        } else {
            let cookie_ok = headers
                .get_all(header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .filter_map(|p| p.trim().strip_prefix("sysauth="))
                .any(|c| g.session.as_ref().is_some_and(|s| s.cookie == c));
            let stok_ok = g.session.as_ref().is_some_and(|s| s.stok == stok);
            if !(cookie_ok && stok_ok) {
                Ok(encrypted(&req, &json!({"error_code": -5002})))
            } else {
                Ok(match form {
                    "device_list" => encrypted(
                        &req,
                        &json!({"error_code": 0, "result": {
                            "device_list": g.units.iter().map(unit_json).collect::<Vec<_>>()}}),
                    ),
                    "client_list" => encrypted(
                        &req,
                        &json!({"error_code": 0, "result": {
                            "client_list": clients_for(&g, &device_mac)}}),
                    ),
                    "logout" => {
                        g.session = None;
                        encrypted(&req, &json!({"error_code": 0}))
                    }
                    _ => encrypted(&req, &json!({"error_code": -1})),
                })
            }
        }
    };
    match fault_or_answer {
        Ok(resp) => resp,
        Err(Fault::Http(code)) => {
            empty(StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY))
        }
        Err(Fault::SessionExpired) => plain(&json!({"error_code": -5002})),
        Err(Fault::EmptyData) => plain(&json!({"data": ""})),
        Err(Fault::Garbage) => plain(&json!({"data": "!!"})),
        Err(Fault::Hang) => {
            // Wait for the mock to stop, so a hung request cannot block shutdown.
            let mut rx = shared.shutdown.clone();
            while !*rx.borrow() {
                if rx.changed().await.is_err() {
                    break;
                }
            }
            empty(StatusCode::SERVICE_UNAVAILABLE)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips_and_matches_known_values() {
        assert_eq!(b64_encode(b"Living room"), "TGl2aW5nIHJvb20=");
        assert_eq!(b64_encode(b"ab"), "YWI=");
        assert_eq!(b64_encode(b""), "");
        for len in 0..20 {
            let data: Vec<u8> = (0..len as u8).collect();
            assert_eq!(b64_decode(&b64_encode(&data)), Some(data));
        }
        assert_eq!(b64_decode("!!"), None);
        assert_eq!(b64_decode("a==="), None);
    }

    #[test]
    fn url_coding_matches_quote_plus() {
        assert_eq!(quote_plus("a+b/c=d e"), "a%2Bb%2Fc%3Dd+e");
        assert_eq!(url_decode("a%2Bb%2Fc%3Dd+e").as_deref(), Some("a+b/c=d e"));
        assert_eq!(url_decode("%zz"), None);
    }

    #[test]
    fn rsa_round_trips_with_long_messages() {
        let mut rng = Random::new();
        let key =
            Rsa::from_hex(keys::signing::N, keys::signing::E, Some(keys::signing::D)).expect("key");
        let msg = vec![b'x'; 150];
        let hex = key.encrypt_chunked_hex(&msg, &mut rng).expect("encrypt");
        assert_eq!(hex.len(), 2 * 64 * 3);
        assert_eq!(key.decrypt_chunked_hex(&hex), Some(msg));
        let big = Rsa::from_hex(
            keys::password::N,
            keys::password::E,
            Some(keys::password::D),
        )
        .expect("key");
        assert_eq!(big.size(), 128);
    }
}
