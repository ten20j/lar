//! Tests for the mock Deco. Each test acts as a client of §2.2's protocol over a real loopback
//! socket, with a small raw HTTP/1.1 client (this crate has no HTTP client dependency).

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::Duration;

use aes::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};
use md5::{Digest, Md5};
use mock_deco::server::{Random, b64_decode, b64_encode, from_hex, quote_plus, to_hex};
use mock_deco::{Fault, MockClient, MockDeco, MockUnit};
use rsa::{BoxedUint, Pkcs1v15Encrypt, PublicKey};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const PASSWORD: &str = "correct horse";
const LOGIN: &str = "/cgi-bin/luci/;stok=/login?form=login";

struct Raw {
    status: u16,
    headers: String,
    body: String,
}

/// One HTTP/1.1 POST over a fresh connection; reads until the server closes it.
async fn post(base: &str, path: &str, cookie: Option<&str>, body: &str) -> Raw {
    let host = base.trim_start_matches("http://");
    let mut s = TcpStream::connect(host).await.expect("connect");
    let cookie = cookie.map_or(String::new(), |c| format!("Cookie: sysauth={c}\r\n"));
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\n{cookie}\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).await.expect("write");
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.expect("read");
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").expect("response has a head");
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .expect("status");
    Raw {
        status,
        headers: head.to_string(),
        body: body.to_string(),
    }
}

/// An answer to an encrypted request, with the key and IV needed to read it.
struct Reply {
    raw: Raw,
    key: String,
    iv: String,
}

impl Reply {
    /// Decrypts `{"data": …}` into the JSON inside.
    fn json(&self) -> Value {
        let outer: Value = serde_json::from_str(&self.raw.body).expect("outer JSON");
        let data = outer["data"].as_str().expect("data string");
        let cipher = b64_decode(data).expect("base64");
        let dec =
            cbc::Decryptor::<aes::Aes128>::new_from_slices(self.key.as_bytes(), self.iv.as_bytes())
                .expect("key and iv");
        let plain = dec.decrypt_padded_vec::<Pkcs7>(&cipher).expect("padding");
        serde_json::from_slice(&plain).expect("inner JSON")
    }
}

struct Client {
    base: String,
    rng: Random,
    password_key: PublicKey,
    signing_key: PublicKey,
    seq: u64,
    stok: String,
    cookie: String,
}

/// Builds a public key from `[n_hex, e_hex]`; the size range admits the 512-bit signing key.
fn public_key(v: &Value) -> PublicKey {
    let (n, e) = hex_pair(v);
    let big = |s: &str| BoxedUint::from_be_slice_vartime(&from_hex(s).expect("hex"));
    PublicKey::new_with_size_limits(big(&n), big(&e), 512..=8192).expect("public key")
}

/// Encrypts in chunks of `key bytes - 11`, each as hex, joined (§2.2).
fn encrypt_chunked(key: &PublicKey, msg: &[u8], rng: &mut Random) -> String {
    let step = rsa::traits::PublicKeyParts::size(key) - 11;
    msg.chunks(step)
        .map(|c| to_hex(&key.encrypt(rng, Pkcs1v15Encrypt, c).expect("encrypt")))
        .collect()
}

fn hex_pair(v: &Value) -> (String, String) {
    (
        v[0].as_str().expect("n").to_string(),
        v[1].as_str().expect("e").to_string(),
    )
}

impl Client {
    /// Steps 1 and 2 of the login: read both keys and the sequence number.
    async fn connect(base: &str) -> Client {
        let read = r#"{"operation":"read"}"#;
        let keys = post(base, "/cgi-bin/luci/;stok=/login?form=keys", None, read).await;
        let keys: Value = serde_json::from_str(&keys.body).expect("keys JSON");
        let password_key = public_key(&keys["result"]["password"]);
        let auth = post(base, "/cgi-bin/luci/;stok=/login?form=auth", None, read).await;
        let auth: Value = serde_json::from_str(&auth.body).expect("auth JSON");
        Client {
            base: base.to_string(),
            rng: Random::new(),
            password_key,
            signing_key: public_key(&auth["result"]["key"]),
            seq: auth["result"]["seq"].as_u64().expect("seq"),
            stok: String::new(),
            cookie: String::new(),
        }
    }

    /// Sends one encrypted request. `seq_off` shifts `s` to provoke a signature error.
    async fn send(
        &mut self,
        path: &str,
        cookie: Option<&str>,
        payload: &Value,
        seq_off: i64,
    ) -> Reply {
        let key = self.rng.digits16();
        let iv = self.rng.digits16();
        let enc = cbc::Encryptor::<aes::Aes128>::new_from_slices(key.as_bytes(), iv.as_bytes())
            .expect("key and iv");
        let data = b64_encode(&enc.encrypt_padded_vec::<Pkcs7>(payload.to_string().as_bytes()));
        let h = to_hex(&Md5::digest(format!("admin{PASSWORD}").as_bytes()));
        let s = (self.seq + data.len() as u64).wrapping_add_signed(seq_off);
        let plain = format!("k={key}&i={iv}&h={h}&s={s}");
        let sign = encrypt_chunked(&self.signing_key, plain.as_bytes(), &mut self.rng);
        let body = format!("sign={sign}&data={}", quote_plus(&data));
        let raw = post(&self.base, path, cookie, &body).await;
        Reply { raw, key, iv }
    }

    async fn login_with(&mut self, password: &str, seq_off: i64) -> Reply {
        let pw = encrypt_chunked(&self.password_key, password.as_bytes(), &mut self.rng);
        let payload = json!({"params": {"password": pw}, "operation": "login"});
        let reply = self.send(LOGIN, None, &payload, seq_off).await;
        if reply.raw.status == 200 {
            let inner = reply.json();
            if let Some(stok) = inner["result"]["stok"].as_str() {
                self.stok = stok.to_string();
                let cookie = reply
                    .raw
                    .headers
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .starts_with("set-cookie:")
                            .then(|| l.to_string())
                    })
                    .expect("Set-Cookie on a good login");
                self.cookie = cookie
                    .split("sysauth=")
                    .nth(1)
                    .expect("sysauth")
                    .split(';')
                    .next()
                    .expect("value")
                    .to_string();
            }
        }
        reply
    }

    async fn login(&mut self) {
        let reply = self.login_with(PASSWORD, 0).await;
        assert_eq!(reply.json()["error_code"], 0);
    }

    async fn admin(&mut self, section: &str, form: &str, payload: &Value) -> Reply {
        let path = format!(
            "/cgi-bin/luci/;stok={}/admin/{section}?form={form}",
            self.stok
        );
        let cookie = self.cookie.clone();
        self.send(&path, Some(&cookie), payload, 0).await
    }

    async fn device_list(&mut self) -> Reply {
        self.admin("device", "device_list", &json!({"operation": "read"}))
            .await
    }

    async fn client_list(&mut self, mac: &str) -> Reply {
        let p = json!({"operation": "read", "params": {"device_mac": mac}});
        self.admin("client", "client_list", &p).await
    }
}

fn unit(mac: &str, main: bool, custom: Option<&str>) -> MockUnit {
    MockUnit {
        mac: mac.into(),
        nickname: "living_room".into(),
        custom_nickname: custom.map(str::to_string),
        ip: "192.168.68.1".into(),
        main,
        model: "X55".into(),
    }
}

fn client(mac: &str, name: &str) -> MockClient {
    MockClient {
        mac: mac.into(),
        name: name.into(),
        ip: "192.168.68.20".into(),
        online: true,
        connection_type: "band5".into(),
        interface: "main".into(),
    }
}

#[tokio::test]
async fn keys_and_auth_have_the_documented_shape() {
    let mock = MockDeco::start(PASSWORD, 5).await.expect("start");
    let read = r#"{"operation":"read"}"#;
    let keys = post(
        &mock.base(),
        "/cgi-bin/luci/;stok=/login?form=keys",
        None,
        read,
    )
    .await;
    assert_eq!(keys.status, 200);
    let keys: Value = serde_json::from_str(&keys.body).expect("JSON");
    assert_eq!(keys["error_code"], 0);
    assert_eq!(keys["result"]["username"], "");
    assert_eq!(
        keys["result"]["password"][0].as_str().expect("n").len(),
        256
    );
    assert_eq!(keys["result"]["password"][1], "010001");

    let url = "/cgi-bin/luci/;stok=/login?form=auth";
    let first: Value =
        serde_json::from_str(&post(&mock.base(), url, None, read).await.body).expect("JSON");
    assert_eq!(first["result"]["key"][0].as_str().expect("n").len(), 128);
    assert_eq!(first["result"]["key"][1], "010001");
    assert_eq!(first["result"]["seq"], 138_227_422);
    let second: Value =
        serde_json::from_str(&post(&mock.base(), url, None, read).await.body).expect("JSON");
    assert_eq!(second["result"]["seq"], 138_228_422);
    assert_eq!(mock.requests(), ["keys", "auth", "auth"]);
    mock.stop().await;
}

#[tokio::test]
async fn full_login_and_reads_leave_no_sign_errors() {
    let mock = MockDeco::start(PASSWORD, 5).await.expect("start");
    mock.set_units(vec![
        unit("AA-AA-AA-AA-AA-01", true, Some("Hallway ünï")),
        unit("AA-AA-AA-AA-AA-02", false, None),
    ]);
    mock.set_clients(
        "AA-AA-AA-AA-AA-01",
        vec![client("11-22-33-44-55-66", "Jim's phone")],
    );
    let mut c = Client::connect(&mock.base()).await;
    let reply = c.login_with(PASSWORD, 0).await;
    assert_eq!(reply.raw.status, 200);
    assert_eq!(reply.json()["error_code"], 0);
    assert_eq!(c.stok.len(), 32);
    assert!(c.stok.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(c.cookie.len(), 32);
    assert!(reply.raw.headers.contains("path=/"));

    let devices = c.device_list().await.json();
    assert_eq!(devices["error_code"], 0);
    let list = devices["result"]["device_list"].as_array().expect("list");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["role"], "master");
    assert_eq!(list[1]["role"], "slave");
    assert_eq!(list[0]["device_ip"], "192.168.68.1");
    assert_eq!(list[0]["device_model"], "X55");
    let custom = b64_decode(list[0]["custom_nickname"].as_str().expect("custom")).expect("b64");
    assert_eq!(String::from_utf8(custom).expect("utf8"), "Hallway ünï");
    assert!(list[1].get("custom_nickname").is_none());

    let clients = c.client_list("AA-AA-AA-AA-AA-01").await.json();
    let one = &clients["result"]["client_list"][0];
    assert_eq!(one["mac"], "11-22-33-44-55-66");
    assert_eq!(one["online"], true);
    assert_eq!(one["connection_type"], "band5");
    let name = b64_decode(one["name"].as_str().expect("name")).expect("b64");
    assert_eq!(String::from_utf8(name).expect("utf8"), "Jim's phone");
    let none = c.client_list("AA-AA-AA-AA-AA-02").await.json();
    assert_eq!(none["result"]["client_list"], json!([]));

    let out = c
        .admin("system", "logout", &json!({"operation": "logout"}))
        .await;
    assert_eq!(out.json()["error_code"], 0);
    assert_eq!(
        mock.requests(),
        [
            "keys",
            "auth",
            "login",
            "device_list",
            "client_list aa-aa-aa-aa-aa-01",
            "client_list aa-aa-aa-aa-aa-02",
            "logout"
        ]
    );
    assert_eq!(mock.logins(), 1);
    assert_eq!(mock.sign_errors(), Vec::<String>::new());
    mock.stop().await;
}

#[tokio::test]
async fn a_wrong_s_is_recorded() {
    let mock = MockDeco::start(PASSWORD, 5).await.expect("start");
    let mut c = Client::connect(&mock.base()).await;
    let reply = c.login_with(PASSWORD, 7).await;
    assert_eq!(reply.raw.status, 200);
    let errors = mock.sign_errors();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].starts_with("s was "), "{errors:?}");
    assert!(errors[0].contains("expected"), "{errors:?}");
    mock.stop().await;
}

#[tokio::test]
async fn the_wrong_password_counts_down_and_then_403() {
    let mock = MockDeco::start(PASSWORD, 2).await.expect("start");
    let mut c = Client::connect(&mock.base()).await;
    let first = c.login_with("nope", 0).await;
    assert_eq!(first.json()["error_code"], -5002);
    assert_eq!(first.json()["result"]["attemptsAllowed"], 1);
    assert!(
        !first
            .raw
            .headers
            .to_ascii_lowercase()
            .contains("set-cookie")
    );
    let second = c.login_with("still nope", 0).await;
    assert_eq!(second.json()["result"]["attemptsAllowed"], 0);
    // Locked out: even the right password gets a 403 with no body.
    let third = c.login_with(PASSWORD, 0).await;
    assert_eq!(third.raw.status, 403);
    assert_eq!(third.raw.body, "");
    assert_eq!(mock.logins(), 3);
    assert_eq!(mock.sign_errors(), Vec::<String>::new());
    mock.stop().await;
}

#[tokio::test]
async fn a_stale_stok_or_cookie_gets_minus_5002() {
    let mock = MockDeco::start(PASSWORD, 5).await.expect("start");
    let mut c = Client::connect(&mock.base()).await;
    c.login().await;
    let good_stok = c.stok.clone();
    c.stok = "0".repeat(32);
    assert_eq!(c.device_list().await.json()["error_code"], -5002);
    c.stok = good_stok;
    let good_cookie = std::mem::replace(&mut c.cookie, "f".repeat(32));
    assert_eq!(c.device_list().await.json()["error_code"], -5002);
    c.cookie = good_cookie;
    assert_eq!(c.device_list().await.json()["error_code"], 0);
    assert_eq!(mock.sign_errors(), Vec::<String>::new());
    mock.stop().await;
}

#[tokio::test]
async fn kick_and_logout_end_the_session() {
    let mock = MockDeco::start(PASSWORD, 5).await.expect("start");
    let mut c = Client::connect(&mock.base()).await;
    c.login().await;
    assert_eq!(c.device_list().await.json()["error_code"], 0);
    mock.kick();
    assert_eq!(c.device_list().await.json()["error_code"], -5002);
    // A new login brings a new stok.
    let old = c.stok.clone();
    c.login().await;
    assert_ne!(c.stok, old);
    assert_eq!(c.device_list().await.json()["error_code"], 0);
    c.admin("system", "logout", &json!({"operation": "logout"}))
        .await;
    assert_eq!(c.device_list().await.json()["error_code"], -5002);
    assert_eq!(mock.sign_errors(), Vec::<String>::new());
    mock.stop().await;
}

#[tokio::test]
async fn each_fault_looks_as_documented() {
    let mock = MockDeco::start(PASSWORD, 5).await.expect("start");
    let mut c = Client::connect(&mock.base()).await;
    c.login().await;

    mock.fail_next(1, Fault::Http(503));
    let r = c.device_list().await;
    assert_eq!((r.raw.status, r.raw.body.as_str()), (503, ""));

    mock.fail_next(1, Fault::SessionExpired);
    let r = c.device_list().await;
    assert_eq!(r.raw.status, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&r.raw.body).expect("plain JSON"),
        json!({"error_code": -5002})
    );

    mock.fail_next(1, Fault::EmptyData);
    assert_eq!(c.device_list().await.raw.body, r#"{"data":""}"#);

    mock.fail_next(1, Fault::Garbage);
    assert_eq!(c.device_list().await.raw.body, r#"{"data":"!!"}"#);

    // Faults apply in order, one per request, and then the mock is normal again.
    mock.fail_next(2, Fault::Http(500));
    mock.fail_next(1, Fault::EmptyData);
    assert_eq!(c.device_list().await.raw.status, 500);
    assert_eq!(c.device_list().await.raw.status, 500);
    assert_eq!(c.device_list().await.raw.body, r#"{"data":""}"#);
    assert_eq!(c.device_list().await.json()["error_code"], 0);

    // Login is not an admin request, so it is not faulted.
    mock.fail_next(1, Fault::Http(500));
    c.login().await;
    assert_eq!(c.device_list().await.raw.status, 500);

    mock.fail_next(1, Fault::Hang);
    let hung = tokio::time::timeout(Duration::from_millis(300), c.device_list()).await;
    assert!(hung.is_err(), "a hung request must not answer");
    // The hung request is still recorded, and stop() does not wait for it.
    assert_eq!(
        mock.requests().last().map(String::as_str),
        Some("device_list")
    );
    mock.stop().await;
}

#[tokio::test]
async fn default_merges_the_units_without_duplicates() {
    let mock = MockDeco::start(PASSWORD, 5).await.expect("start");
    mock.set_clients(
        "AA-AA-AA-AA-AA-01",
        vec![
            client("11-11-11-11-11-11", "one"),
            client("22-22-22-22-22-22", "two"),
        ],
    );
    mock.set_clients(
        "AA-AA-AA-AA-AA-02",
        vec![
            client("22-22-22-22-22-22", "two"),
            client("33-33-33-33-33-33", "three"),
        ],
    );
    let mut c = Client::connect(&mock.base()).await;
    c.login().await;
    let all = c.client_list("default").await.json();
    let macs: Vec<&str> = all["result"]["client_list"]
        .as_array()
        .expect("list")
        .iter()
        .map(|v| v["mac"].as_str().expect("mac"))
        .collect();
    assert_eq!(
        macs,
        [
            "11-11-11-11-11-11",
            "22-22-22-22-22-22",
            "33-33-33-33-33-33"
        ]
    );
    // Replacing a unit's clients replaces, not appends.
    mock.set_clients("aa-aa-aa-aa-aa-02", vec![]);
    let all = c.client_list("default").await.json();
    assert_eq!(
        all["result"]["client_list"].as_array().expect("list").len(),
        2
    );
    assert_eq!(
        mock.requests().last().map(String::as_str),
        Some("client_list default")
    );
    mock.stop().await;
}

#[tokio::test]
async fn the_binary_reads_a_state_file_and_prints_listening() {
    let dir = std::env::temp_dir().join(format!("mock-deco-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let state = dir.join("state.json");
    std::fs::write(
        &state,
        json!({
            "units": [{"mac": "AA-AA-AA-AA-AA-01", "nickname": "living_room",
                       "ip": "192.168.68.1", "main": true, "model": "X55"}],
            "clients": {"default": [{"mac": "11-22-33-44-55-66", "name": "Phone",
                        "ip": "192.168.68.20", "connection_type": "wired",
                        "interface": "main"}]},
        })
        .to_string(),
    )
    .expect("write state");
    // Pick a free port by binding and releasing it.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port();
    let mut child = Command::new(env!("CARGO_BIN_EXE_mock-deco"))
        .args([
            "--port",
            &port.to_string(),
            "--password-env",
            "MOCK_DECO_TEST_PASSWORD",
        ])
        .arg("--state")
        .arg(&state)
        .env("MOCK_DECO_TEST_PASSWORD", PASSWORD)
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn mock-deco");
    let stdout = child.stdout.take().expect("stdout");
    let line = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || {
            let mut line = String::new();
            BufReader::new(stdout)
                .read_line(&mut line)
                .expect("read line");
            line
        }),
    )
    .await;
    let outcome = async {
        let line = line.expect("LISTENING within 2 s").expect("reader task");
        assert_eq!(line.trim(), format!("LISTENING {port}"));
        let mut c = Client::connect(&format!("http://127.0.0.1:{port}")).await;
        c.login().await;
        let devices = c.device_list().await.json();
        assert_eq!(
            devices["result"]["device_list"][0]["mac"],
            "AA-AA-AA-AA-AA-01"
        );
        let clients = c.client_list("default").await.json();
        assert_eq!(
            clients["result"]["client_list"][0]["mac"],
            "11-22-33-44-55-66"
        );
        // `online` is omitted in the file and defaults to true.
        assert_eq!(clients["result"]["client_list"][0]["online"], true);
    };
    outcome.await;
    child.kill().expect("kill");
    child.wait().expect("wait");
    std::fs::remove_dir_all(&dir).ok();
}
