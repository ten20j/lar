//! Tests for the Deco session (card SE), against `mock_deco::MockDeco` on a loopback port.
//! The live test at the end is `#[ignore]`d and talks to a real Deco only when the orchestrator
//! runs it by hand.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use lar_plugin_deco::crypto::{AesKeys, FixedRandom, SystemRandom, md5_hex};
use lar_plugin_deco::model::Mac;
use lar_plugin_deco::session::{HttpDeco, LoginLimits, SessionConfig};
use lar_plugin_deco::{ApiError, DecoApi};
use mock_deco::{Fault, MockClient, MockDeco, MockUnit};

const PASSWORD: &str = "correct-horse-7Q";
const UNIT_1: &str = "AA-AA-AA-AA-AA-01";
const UNIT_2: &str = "AA-AA-AA-AA-AA-02";

/// Random bytes without zeros, so PKCS#1 padding never has to draw again.
fn seed() -> FixedRandom {
    FixedRandom::new((1u8..=250).collect())
}

fn config(mock: &MockDeco, password: &str, timeout: Duration) -> SessionConfig {
    SessionConfig {
        base: mock.base(),
        username: "admin".to_string(),
        password: password.to_string(),
        timeout,
    }
}

/// Installs the capturing subscriber once for the whole test binary and returns its buffer. It
/// is global because a per-test subscriber loses events when tests run in parallel (tracing
/// caches, per call site, whether anyone listens).
fn capture() -> Arc<Mutex<String>> {
    static LOG: OnceLock<Arc<Mutex<String>>> = OnceLock::new();
    LOG.get_or_init(|| {
        let log = Arc::new(Mutex::new(String::new()));
        let _ = tracing::subscriber::set_global_default(Capture(log.clone()));
        log
    })
    .clone()
}

fn session_with(mock: &MockDeco, timeout: Duration, limits: LoginLimits) -> HttpDeco {
    capture();
    HttpDeco::new(
        lar_plugin_api::testing::test_http_client(),
        config(mock, PASSWORD, timeout),
        limits,
        Box::new(seed()),
    )
}

fn session(mock: &MockDeco) -> HttpDeco {
    session_with(mock, Duration::from_secs(3), LoginLimits::default())
}

fn unit(mac: &str, nickname: &str, custom: Option<&str>, main: bool) -> MockUnit {
    MockUnit {
        mac: mac.to_string(),
        nickname: nickname.to_string(),
        custom_nickname: custom.map(str::to_string),
        ip: if main {
            "192.168.68.1"
        } else {
            "192.168.71.250"
        }
        .to_string(),
        main,
        model: "BE63".to_string(),
    }
}

fn client(mac: &str, name: &str, online: bool, kind: &str) -> MockClient {
    MockClient {
        mac: mac.to_string(),
        name: name.to_string(),
        ip: "192.168.68.20".to_string(),
        online,
        connection_type: kind.to_string(),
        interface: "main".to_string(),
    }
}

async fn mock() -> MockDeco {
    let mock = MockDeco::start(PASSWORD, 5).await.expect("start the mock");
    mock.set_units(vec![
        unit(UNIT_1, "living_room", None, true),
        unit(UNIT_2, "hall", Some("Family Room"), false),
    ]);
    mock.set_clients(
        UNIT_1,
        vec![
            client("BB-BB-BB-BB-BB-01", "Jim's iPhone", true, "band5"),
            client("BB-BB-BB-BB-BB-02", "Café TV", false, "wired"),
        ],
    );
    mock.set_clients(
        UNIT_2,
        vec![client("BB-BB-BB-BB-BB-03", "Laptop", true, "band2_4")],
    );
    mock
}

fn mac(s: &str) -> Mac {
    Mac::parse(s).expect("a valid MAC")
}

#[tokio::test]
async fn units_logs_in_once_and_reuses_the_session() {
    let mock = mock().await;
    let deco = session(&mock);

    let units = deco.units().await.expect("units");
    assert_eq!(units.len(), 2);
    assert_eq!(units[0].mac, mac(UNIT_1));
    assert!(units[0].main);
    assert_eq!(units[0].name, "Living room");
    assert_eq!(units[1].name, "Family Room");
    assert_eq!(deco.logins(), 1);

    deco.units().await.expect("units again");
    assert_eq!(deco.logins(), 1);
    assert_eq!(mock.logins(), 1);
    // The request log also proves the `;` in `;stok=` reached the mock unencoded: the mock
    // answers 404 to any other path.
    assert_eq!(
        mock.requests(),
        ["keys", "auth", "login", "device_list", "device_list"]
    );
    assert_eq!(mock.sign_errors(), Vec::<String>::new());
    mock.stop().await;
}

#[tokio::test]
async fn clients_for_one_unit_and_for_all() {
    let mock = mock().await;
    let deco = session(&mock);

    let one = deco.clients(Some(mac(UNIT_1))).await.expect("unit 1");
    assert_eq!(one.len(), 2);
    assert_eq!(one[0].name, "Jim's iPhone");
    assert_eq!(one[1].name, "Café TV");
    assert!(one[0].online);
    assert!(!one[1].online);
    assert_eq!(one[0].unit, Some(mac(UNIT_1)));

    let two = deco.clients(Some(mac(UNIT_2))).await.expect("unit 2");
    assert_eq!(two.len(), 1);
    assert_eq!(two[0].name, "Laptop");

    let all = deco.clients(None).await.expect("default");
    assert_eq!(all.len(), 3);
    assert!(all.iter().all(|c| c.unit.is_none()));

    assert_eq!(
        mock.requests()[3..],
        [
            "client_list aa-aa-aa-aa-aa-01",
            "client_list aa-aa-aa-aa-aa-02",
            "client_list default"
        ]
    );
    assert_eq!(mock.logins(), 1);
    assert_eq!(mock.sign_errors(), Vec::<String>::new());
    mock.stop().await;
}

#[tokio::test]
async fn a_kicked_session_logs_in_again_without_an_error() {
    let mock = mock().await;
    let deco = session(&mock);
    deco.clients(None).await.expect("first");

    mock.kick();
    let all = deco.clients(None).await.expect("after the kick");
    assert_eq!(all.len(), 3);
    assert_eq!(deco.logins(), 2);
    assert_eq!(mock.logins(), 2);
    // The password key is fetched once; the signing key and `seq` every login.
    let requests = mock.requests();
    assert_eq!(requests.iter().filter(|r| *r == "keys").count(), 1);
    assert_eq!(requests.iter().filter(|r| *r == "auth").count(), 2);
    assert_eq!(mock.sign_errors(), Vec::<String>::new());
    mock.stop().await;
}

#[tokio::test]
async fn faults_are_told_apart() {
    let mock = mock().await;
    let limits = LoginLimits {
        max_logins: 100,
        ..LoginLimits::default()
    };
    let deco = session_with(&mock, Duration::from_millis(300), limits);
    deco.units().await.expect("first");
    assert_eq!(mock.logins(), 1);

    // A server error is not a dead session: no login, no retry.
    mock.fail_next(1, Fault::Http(500));
    let err = deco.units().await.expect_err("500");
    assert!(matches!(err, ApiError::Unreachable(_)), "{err:?}");
    assert_eq!(mock.logins(), 1);

    // These three mean the session is over: one new login and the answer arrives.
    let mut expected_logins = 1;
    for fault in [Fault::Http(403), Fault::SessionExpired, Fault::EmptyData] {
        mock.fail_next(1, fault);
        let units = deco
            .units()
            .await
            .unwrap_or_else(|e| panic!("{fault:?}: {e}"));
        assert_eq!(units.len(), 2, "{fault:?}");
        expected_logins += 1;
        assert_eq!(mock.logins(), expected_logins, "{fault:?}");
    }

    // A hung request ends at the timeout, with no retry and no login.
    mock.fail_next(1, Fault::Hang);
    let err = deco.units().await.expect_err("hang");
    match &err {
        ApiError::Unreachable(m) => assert!(m.contains("timed out"), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(mock.logins(), expected_logins);

    // Garbage is a protocol problem.
    mock.fail_next(1, Fault::Garbage);
    let err = deco.units().await.expect_err("garbage");
    assert!(matches!(err, ApiError::Protocol(_)), "{err:?}");
    assert_eq!(mock.logins(), expected_logins);

    // The session still works afterwards.
    deco.units().await.expect("recovered");
    assert_eq!(mock.sign_errors(), Vec::<String>::new());
    mock.stop().await;
}

#[tokio::test]
async fn a_session_that_dies_twice_in_a_row_is_unreachable() {
    let mock = mock().await;
    let deco = session(&mock);
    deco.units().await.expect("first");
    mock.fail_next(2, Fault::SessionExpired);
    let err = deco.units().await.expect_err("two expiries");
    assert!(matches!(err, ApiError::Unreachable(_)), "{err:?}");
    assert_eq!(mock.logins(), 2);
    mock.stop().await;
}

#[tokio::test]
async fn a_wrong_password_is_never_retried() {
    let mock = MockDeco::start("the-real-password", 5).await.expect("mock");
    let deco = session(&mock);

    let err = deco.units().await.expect_err("wrong password");
    assert_eq!(
        err,
        ApiError::WrongPassword {
            attempts_left: Some(4)
        }
    );
    assert_eq!(mock.logins(), 1);
    let sent = mock.requests();

    // From now on the same error comes back, and nothing reaches the Deco.
    assert_eq!(deco.units().await.expect_err("again"), err);
    assert_eq!(deco.clients(None).await.expect_err("again"), err);
    deco.logout().await;
    assert_eq!(mock.logins(), 1);
    assert_eq!(deco.logins(), 1);
    assert_eq!(mock.requests(), sent);
    // The only complaint is the hash of the wrong password, which the mock rightly notices.
    assert_eq!(mock.sign_errors().len(), 1);
    mock.stop().await;
}

#[tokio::test]
async fn a_refused_login_counts_toward_the_backoff() {
    // With no attempts left the mock answers every login with HTTP 403.
    let mock = MockDeco::start(PASSWORD, 0).await.expect("mock");
    let limits = LoginLimits {
        window: Duration::from_secs(30),
        max_logins: 2,
        first_wait: Duration::from_secs(5),
        max_wait: Duration::from_secs(20),
    };
    let deco = session_with(&mock, Duration::from_secs(3), limits);
    for _ in 0..2 {
        let err = deco.units().await.expect_err("refused");
        assert!(matches!(err, ApiError::Unreachable(_)), "{err:?}");
    }
    let err = deco.units().await.expect_err("backoff");
    assert!(matches!(err, ApiError::LoginBackoff(5)), "{err:?}");
    assert_eq!(mock.logins(), 2);
    mock.stop().await;
}

#[tokio::test]
async fn login_backoff_doubles_and_resets_after_a_quiet_window() {
    let mock = mock().await;
    let limits = LoginLimits {
        window: Duration::from_millis(800),
        max_logins: 3,
        first_wait: Duration::from_millis(120),
        max_wait: Duration::from_millis(480),
    };
    let deco = session_with(&mock, Duration::from_secs(3), limits);
    let step = |ms: u64| tokio::time::sleep(Duration::from_millis(ms));

    // Three logins fit in the window.
    for _ in 0..3 {
        mock.kick();
        deco.units().await.expect("login within the limit");
    }
    assert_eq!(mock.logins(), 3);

    // The 4th is refused without contacting the Deco.
    mock.kick();
    let err = deco.units().await.expect_err("4th login");
    assert_eq!(err, ApiError::LoginBackoff(1));
    assert_eq!(
        deco.units().await.expect_err("still waiting"),
        ApiError::LoginBackoff(1)
    );
    assert_eq!(mock.logins(), 3);

    // After the first wait, one more try goes out.
    step(130).await;
    deco.units().await.expect("after the first wait");
    assert_eq!(mock.logins(), 4);

    // The next wait is twice as long (240 ms): 100 ms later it is not over, 160 ms after that it is.
    mock.kick();
    assert!(matches!(deco.units().await, Err(ApiError::LoginBackoff(_))));
    step(100).await;
    assert!(matches!(deco.units().await, Err(ApiError::LoginBackoff(_))));
    step(160).await;
    deco.units().await.expect("after the doubled wait");
    assert_eq!(mock.logins(), 5);

    // A quiet window forgets the count and the doubling.
    step(850).await;
    for _ in 0..3 {
        mock.kick();
        deco.units().await.expect("fresh window");
    }
    mock.kick();
    assert!(matches!(deco.units().await, Err(ApiError::LoginBackoff(_))));
    // The wait is the first one again (120 ms), not 480 ms.
    step(130).await;
    deco.units().await.expect("first wait again");
    assert_eq!(mock.sign_errors(), Vec::<String>::new());
    mock.stop().await;
}

#[tokio::test]
async fn logout_ends_the_session_and_the_next_call_logs_in() {
    let mock = mock().await;
    let deco = session(&mock);
    deco.units().await.expect("units");

    deco.logout().await;
    assert_eq!(mock.requests().last().map(String::as_str), Some("logout"));
    assert!(format!("{deco:?}").contains("session: false"));

    // Logging out with no session sends nothing.
    let before = mock.requests().len();
    deco.logout().await;
    assert_eq!(mock.requests().len(), before);

    deco.units().await.expect("units after logout");
    assert_eq!(deco.logins(), 2);
    assert_eq!(mock.sign_errors(), Vec::<String>::new());
    mock.stop().await;
}

/// A tracing subscriber that writes every event and span field into a string, at every level.
struct Capture(Arc<Mutex<String>>);

struct Fields<'a>(&'a mut String);

impl tracing::field::Visit for Fields<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl Capture {
    fn push(&self, f: impl FnOnce(&mut String)) {
        let mut line = String::new();
        f(&mut line);
        let mut log = self.0.lock().unwrap_or_else(|e| e.into_inner());
        log.push_str(&line);
        log.push('\n');
    }
}

impl tracing::Subscriber for Capture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, attrs: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        self.push(|s| attrs.record(&mut Fields(s)));
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        self.push(|s| values.record(&mut Fields(s)));
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        self.push(|s| {
            let _ = write!(
                s,
                "{} {} ",
                event.metadata().level(),
                event.metadata().target()
            );
            event.record(&mut Fields(s));
        });
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Runs of 32 or more hex digits: the shape of a `stok` or a `sysauth` cookie.
fn has_long_hex_run(text: &str) -> bool {
    let mut run = 0;
    for c in text.chars() {
        run = if c.is_ascii_hexdigit() { run + 1 } else { 0 };
        if run >= 32 {
            return true;
        }
    }
    false
}

#[tokio::test]
async fn secrets_never_reach_logs_errors_or_debug() {
    let log = capture();

    // The first draw of the seeded stream becomes the AES key and IV of the first login.
    let digits = AesKeys::generate(&mut seed());
    let mut outputs = String::new();

    // A good login, then each kind of failure.
    let good = mock().await;
    let deco = session_with(&good, Duration::from_millis(300), LoginLimits::default());
    let cfg_debug = format!("{:?}", config(&good, PASSWORD, Duration::from_secs(1)));
    deco.units().await.expect("units");
    for fault in [Fault::Garbage, Fault::Http(500), Fault::Hang] {
        good.fail_next(1, fault);
        let err = deco.units().await.expect_err("fault");
        let _ = write!(outputs, "{err} {err:?} ");
    }
    good.fail_next(2, Fault::SessionExpired);
    let err = deco.units().await.expect_err("two expiries");
    let _ = write!(outputs, "{err} {err:?} ");
    let _ = write!(outputs, "{deco:?} {cfg_debug} ");
    deco.logout().await;
    assert_eq!(good.sign_errors(), Vec::<String>::new());

    // A wrong password.
    let bad = MockDeco::start("another-secret-9Z", 3).await.expect("mock");
    let wrong = HttpDeco::new(
        lar_plugin_api::testing::test_http_client(),
        config(&bad, "wrong-guess-3K", Duration::from_secs(3)),
        LoginLimits::default(),
        Box::new(seed()),
    );
    let err = wrong.units().await.expect_err("wrong");
    let _ = write!(outputs, "{err} {err:?} {wrong:?} ");
    let err = wrong.units().await.expect_err("wrong again");
    let _ = write!(outputs, "{err} {err:?} ");

    let logs = log.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert!(
        logs.contains("logged in"),
        "the capture saw nothing: {logs}"
    );

    let h_good = md5_hex(format!("admin{PASSWORD}").as_bytes());
    let h_bad = md5_hex(b"adminwrong-guess-3K");
    let secrets = [
        PASSWORD,
        "another-secret-9Z",
        "wrong-guess-3K",
        digits.key_digits(),
        digits.iv_digits(),
        &h_good,
        &h_bad,
    ];
    for (what, text) in [("logs", &logs), ("errors and Debug", &outputs)] {
        for secret in secrets {
            assert!(!text.contains(secret), "a secret appears in the {what}");
        }
        assert!(
            !has_long_hex_run(text),
            "a stok or cookie-like value appears in the {what}"
        );
    }
    good.stop().await;
    bad.stop().await;
}

/// Reads `deco_password` from a `secrets.yaml` with a small line parser: this crate has no
/// YAML dev-dependency, and the file is a flat list of `key: value` lines.
fn password_from_secrets(path: &str) -> String {
    let text = std::fs::read_to_string(path).expect("read LAR_DECO_SECRETS");
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("deco_password:") else {
            continue;
        };
        let value = rest.trim();
        let unquoted = if let Some(inner) = value.strip_prefix('"') {
            let inner = inner.rsplit_once('"').map_or(inner, |(v, _)| v);
            inner.replace("\\\"", "\"").replace("\\\\", "\\")
        } else if let Some(inner) = value.strip_prefix('\'') {
            let inner = inner.rsplit_once('\'').map_or(inner, |(v, _)| v);
            inner.replace("''", "'")
        } else {
            value.split(" #").next().unwrap_or(value).trim().to_string()
        };
        assert!(!unquoted.is_empty(), "deco_password is empty");
        return unquoted;
    }
    panic!("no deco_password line in LAR_DECO_SECRETS");
}

/// Logs in to the real Deco and records its answers. Run by hand, never in CI:
/// `LAR_DECO_HOST=192.168.68.1 LAR_DECO_SECRETS=<secrets.yaml> LAR_DECO_OUT=<dir> cargo test
/// -p lar-plugin-deco --test session -- --ignored login_live`.
/// It prints counts only. The decrypted answers go into `LAR_DECO_OUT`, which must be outside
/// the repository, because they contain the household's device names and MACs.
#[tokio::test]
#[ignore = "talks to a real Deco; run by hand with LAR_DECO_HOST, LAR_DECO_SECRETS and LAR_DECO_OUT"]
async fn login_live() {
    let host = std::env::var("LAR_DECO_HOST").expect("LAR_DECO_HOST");
    let secrets = std::env::var("LAR_DECO_SECRETS").expect("LAR_DECO_SECRETS");
    let out = std::path::PathBuf::from(std::env::var("LAR_DECO_OUT").expect("LAR_DECO_OUT"));
    std::fs::create_dir_all(&out).expect("create LAR_DECO_OUT");

    let base = if host.contains("://") {
        host
    } else {
        format!("http://{host}")
    };
    let cfg = SessionConfig {
        base,
        username: "admin".to_string(),
        password: password_from_secrets(&secrets),
        timeout: Duration::from_secs(10),
    };
    let deco = HttpDeco::new(
        lar_plugin_api::testing::test_http_client(),
        cfg,
        LoginLimits::default(),
        Box::new(SystemRandom),
    );
    let write = |name: &str, value: &serde_json::Value| {
        let text = serde_json::to_string_pretty(value).expect("serialize");
        std::fs::write(out.join(name), text).expect("write the result");
    };

    let units = deco
        .raw_result(
            "admin/device?form=device_list",
            serde_json::json!({"operation": "read"}),
        )
        .await
        .expect("device_list");
    write("device_list.json", &units);
    let list = units["device_list"].as_array().cloned().unwrap_or_default();
    // The parsed form must work on the real answer too.
    let parsed = deco.units().await.expect("parsed units");

    let mut targets: Vec<String> = list
        .iter()
        .filter_map(|u| u["mac"].as_str().map(str::to_string))
        .collect();
    targets.push("default".to_string());
    let mut total_clients = 0;
    for target in &targets {
        let result = deco
            .raw_result(
                "admin/client?form=client_list",
                serde_json::json!({"operation": "read", "params": {"device_mac": target}}),
            )
            .await
            .expect("client_list");
        total_clients += result["client_list"].as_array().map_or(0, Vec::len);
        write(
            &format!("client_list_{}.json", target.to_ascii_lowercase()),
            &result,
        );
    }
    let all = deco.clients(None).await.expect("parsed clients");
    deco.logout().await;

    println!(
        "units: {} listed, {} parsed; requests for {} targets; {} clients listed in all; {} parsed from default; logins: {}",
        list.len(),
        parsed.len(),
        targets.len(),
        total_clients,
        all.len(),
        deco.logins()
    );
}
