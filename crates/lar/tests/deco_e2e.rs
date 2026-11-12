//! Who-is-home through the real binary: `dev/live-config` reduced to the Deco plugin and pointed
//! at an in-process `mock-deco`, with `history: {flush_interval: 1s}` (Phase 4 card E). Real time.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mock_deco::{MockClient, MockDeco, MockUnit};
use serde_json::Value;

const PASSWORD: &str = "e2e-deco-password";
const MAIN_UNIT: &str = "AA-AA-AA-AA-AA-01";
const SECOND_UNIT: &str = "AA-AA-AA-AA-AA-02";

fn repo(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .join(rel)
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

struct Lar {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Lar {
    fn start(dir: &Path) -> Lar {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lar"))
            .args(["serve", "--config"])
            .arg(dir)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        // Keeps draining after READY so the child never blocks on a full pipe.
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Lar { child, lines }
    }

    fn wait_ready(&self) {
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(15))
            .expect("no READY line within 15 s");
        assert!(line.starts_with("READY "), "unexpected stdout: {line}");
    }

    /// SIGTERM, then asserts a clean exit within 5 s.
    fn terminate(mut self) {
        let status = Command::new("kill")
            .args(["-TERM", &self.child.id().to_string()])
            .status()
            .unwrap();
        assert!(status.success());
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "exit status {status}");
                return;
            }
            assert!(Instant::now() < deadline, "no exit within 5 s of SIGTERM");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Lar {
    fn drop(&mut self) {
        // Only matters when an assertion failed first.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Runs `lar <args> --config <dir>`; returns the exit code and both output streams.
fn lar_cli(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lar"))
        .args(args)
        .arg("--config")
        .arg(dir)
        .env_remove("LAR_CONFIG")
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Runs a CLI command that must succeed and returns its stdout.
fn lar_ok(dir: &Path, args: &[&str]) -> String {
    let (code, stdout, stderr) = lar_cli(dir, args);
    assert_eq!(code, Some(0), "lar {args:?}: {stdout}{stderr}");
    stdout
}

struct Api {
    rt: tokio::runtime::Runtime,
    client: reqwest::Client,
    port: u16,
    token: String,
}

impl Api {
    fn new(dir: &Path, port: u16) -> Api {
        Api {
            rt: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            client: reqwest::Client::new(),
            port,
            token: std::fs::read_to_string(dir.join("api-token"))
                .unwrap()
                .trim()
                .to_owned(),
        }
    }

    /// The body of an authenticated GET, if it answered 2xx.
    fn get_text(&self, path: &str) -> Option<String> {
        self.rt.block_on(async {
            let resp = self
                .client
                .get(format!("http://127.0.0.1:{}{path}", self.port))
                .bearer_auth(&self.token)
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            resp.text().await.ok()
        })
    }

    fn state(&self, entity: &str) -> Option<String> {
        let text = self.get_text(&format!("/api/states/{entity}"))?;
        let v: Value = serde_json::from_str(&text).ok()?;
        v["state"].as_str().map(str::to_owned)
    }

    fn last_changed(&self, entity: &str) -> Option<String> {
        let text = self.get_text(&format!("/api/states/{entity}"))?;
        let v: Value = serde_json::from_str(&text).ok()?;
        v["last_changed"].as_str().map(str::to_owned)
    }
}

fn wait_until(what: &str, secs: u64, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn unit(mac: &str, nickname: &str, ip: &str, main: bool) -> MockUnit {
    MockUnit {
        mac: mac.into(),
        nickname: nickname.into(),
        custom_nickname: Some(nickname.replace('_', " ")),
        ip: ip.into(),
        main,
        model: "X55".into(),
    }
}

fn client(mac: &str, name: &str, ip: &str, connection: &str) -> MockClient {
    MockClient {
        mac: mac.into(),
        name: name.into(),
        ip: ip.into(),
        online: true,
        connection_type: connection.into(),
        interface: "main".into(),
    }
}

fn jim_phone() -> MockClient {
    client("AA-BB-CC-DD-EE-01", "Jim phone", "192.168.68.20", "band5")
}

fn tv() -> MockClient {
    client("AA-BB-CC-DD-EE-03", "TV", "192.168.68.22", "wired")
}

/// Two units; Jim's phone and the TV on the main one, Stacy's phone on the other.
fn fill(mock: &MockDeco, with_jim: bool) {
    mock.set_units(vec![
        unit(MAIN_UNIT, "living_room", "192.168.68.1", true),
        unit(SECOND_UNIT, "bedroom", "192.168.68.2", false),
    ]);
    let mut main = vec![tv()];
    if with_jim {
        main.push(jim_phone());
    }
    mock.set_clients(MAIN_UNIT, main);
    mock.set_clients(
        SECOND_UNIT,
        vec![client(
            "AA-BB-CC-DD-EE-02",
            "Stacy phone",
            "192.168.68.21",
            "band2_4",
        )],
    );
}

/// A copy of `dev/live-config` with only the Deco plugin, pointed at the mock.
fn config_for(mock: &MockDeco, password: &str, port: u16) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    copy_dir(&repo("dev/live-config"), d);
    // No other plugins, and no automations that need them.
    for rel in [
        "plugins/dyson.yaml",
        "plugins/home_connect.yaml",
        "plugins/ntfy.yaml",
        "plugins/zwave.yaml",
    ] {
        std::fs::remove_file(d.join(rel)).unwrap();
    }
    std::fs::remove_dir_all(d.join("automations")).unwrap();
    std::fs::remove_dir_all(d.join("scripts")).unwrap();
    write(
        &d.join("secrets.yaml"),
        &format!("deco_password: {password}\n"),
    );
    // The live deco.yaml has the real host and an empty `people:`; keep its shape but point it
    // at the mock and give it people and fast timers.
    let live = std::fs::read_to_string(d.join("plugins/deco.yaml")).unwrap();
    assert!(live.contains("password: !secret deco_password"), "{live}");
    write(
        &d.join("plugins/deco.yaml"),
        &format!(
            "host: \"{}\"\npassword: !secret deco_password\npoll_interval_secs: 1\n\
             consider_home_secs: 3\noutage_secs: 60\n\
             people:\n  - name: Jim\n    macs: [\"aa:bb:cc:dd:ee:01\"]\n\
             \x20 - name: Stacy\n    macs: [\"aa:bb:cc:dd:ee:02\"]\n\
             \x20 - name: Halmi\n    macs: [\"aa:bb:cc:dd:ee:09\"]\n    adult: false\n",
            mock.base()
        ),
    );
    let lar_yaml = std::fs::read_to_string(d.join("lar.yaml")).unwrap();
    // Drop the monitor section: it alerts through ntfy, which is not configured here.
    let head = lar_yaml
        .split("# Phase 1 go-live")
        .next()
        .unwrap()
        .replace("127.0.0.1:8124", &format!("127.0.0.1:{port}"));
    write(
        &d.join("lar.yaml"),
        &format!("{head}\nhistory:\n  flush_interval: 1s\n"),
    );
    dir
}

/// The `state` column of `lar history <entity> --csv` (header skipped), oldest first.
fn csv_states(dir: &Path, entity: &str) -> Vec<String> {
    let (code, stdout, _) = lar_cli(dir, &["history", entity, "--since", "10m", "--csv"]);
    if code != Some(0) {
        return Vec::new();
    }
    stdout
        .lines()
        .skip(1)
        .filter_map(|l| l.split_once(',').map(|(_, s)| s.to_owned()))
        .collect()
}

/// The state of each person in `lar presence --json`, by name.
fn people(dir: &Path) -> Vec<(String, String)> {
    let (code, stdout, _) = lar_cli(dir, &["presence", "--json"]);
    if code != Some(0) {
        return Vec::new();
    }
    let v: Value = serde_json::from_str(&stdout).unwrap();
    v["people"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["name"].as_str().unwrap().to_owned(),
                p["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn person(dir: &Path, name: &str) -> Option<String> {
    people(dir)
        .into_iter()
        .find(|(n, _)| n == name)
        .map(|(_, s)| s)
}

/// The `deco` line of `lar status`.
fn deco_status(dir: &Path) -> String {
    let (_, stdout, _) = lar_cli(dir, &["status"]);
    stdout
        .lines()
        .find(|l| l.trim_start().starts_with("deco"))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

#[test]
fn presence_through_the_real_binary() {
    let begin = Instant::now();
    lar_core::http::install_crypto_provider();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mock = rt
        .block_on(MockDeco::start(PASSWORD, 5))
        .expect("start mock-deco");
    fill(&mock, true);

    // 1. and 2. A config directory pointed at the mock, and the real binary.
    let port = free_port();
    let dir = config_for(&mock, PASSWORD, port);
    let d = dir.path();
    let lar = Lar::start(d);
    lar.wait_ready();
    let api = Api::new(d, port);

    // 3. Within 5 s: Jim and Stacy home, Halmi unknown.
    wait_until("Jim and Stacy home", 5, || {
        person(d, "Jim").as_deref() == Some("home") && person(d, "Stacy").as_deref() == Some("home")
    });
    assert_eq!(person(d, "Halmi").as_deref(), Some("unknown"));
    let table = lar_ok(d, &["presence"]);
    let jim = table
        .lines()
        .find(|l| l.starts_with("Jim"))
        .unwrap_or_else(|| panic!("no Jim in {table}"));
    assert!(jim.contains("home") && jim.contains("living room"), "{jim}");
    assert!(table.contains("Adult home: yes"), "{table}");
    let clients = lar_ok(d, &["presence", "--clients"]);
    for want in ["Jim phone", "Stacy phone", "TV", "living room", "bedroom"] {
        assert!(clients.contains(want), "no {want} in {clients}");
    }
    let page = api.get_text("/ui/presence").expect("GET /ui/presence");
    assert!(
        page.contains("Jim") && page.contains("Stacy"),
        "the page lacks Jim or Stacy"
    );

    // 4. Jim's phone goes: away within 6 s, and history shows home then not_home.
    fill(&mock, false);
    wait_until("Jim away", 6, || {
        api.state("device_tracker.jim").as_deref() == Some("not_home")
    });
    // `--json` shows the raw state; the table shows it as "away".
    assert_eq!(person(d, "Jim").as_deref(), Some("not_home"));
    let table = lar_ok(d, &["presence"]);
    assert!(
        table
            .lines()
            .any(|l| l.starts_with("Jim") && l.contains("away")),
        "{table}"
    );
    assert_eq!(person(d, "Stacy").as_deref(), Some("home"));
    wait_until("Jim's history", 5, || {
        csv_states(d, "device_tracker.jim") == ["home", "not_home"]
    });

    // 5. The session ends on the Deco: the next poll logs in again and nothing changes.
    let changed_before = api.last_changed("device_tracker.stacy");
    assert_eq!(mock.logins(), 1);
    mock.kick();
    wait_until("a second login", 6, || mock.logins() == 2);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(mock.logins(), 2, "more than one new login");
    let status = deco_status(d);
    assert!(
        status.contains("ok") && !status.contains("degraded") && !status.contains("down"),
        "status after the kick: {status}"
    );
    assert_eq!(api.last_changed("device_tracker.stacy"), changed_before);
    assert_eq!(api.state("device_tracker.jim").as_deref(), Some("not_home"));
    assert_eq!(csv_states(d, "device_tracker.jim"), ["home", "not_home"]);

    // 6. SIGTERM: a clean exit, and the mock saw the logout.
    lar.terminate();
    assert!(
        mock.requests().iter().any(|r| r == "logout"),
        "no logout in {:?}",
        mock.requests()
    );
    // Start again with Jim still gone: he stays away, and nothing is published before the
    // first poll, so history has no `unknown` row.
    let lar = Lar::start(d);
    lar.wait_ready();
    wait_until("Stacy home again", 5, || {
        person(d, "Stacy").as_deref() == Some("home")
    });
    assert_eq!(person(d, "Jim").as_deref(), Some("not_home"));
    let rows = csv_states(d, "device_tracker.jim");
    assert!(
        !rows.iter().any(|s| s == "unknown" || s == "unavailable"),
        "history after the restart: {rows:?}"
    );
    assert_eq!(rows.first().map(String::as_str), Some("home"));
    assert_eq!(rows.last().map(String::as_str), Some("not_home"));
    lar.terminate();
    assert!(mock.sign_errors().is_empty(), "{:?}", mock.sign_errors());
    rt.block_on(mock.stop());

    // 7. A wrong password: the plugin is down, and Lar does not try again.
    let wrong = rt
        .block_on(MockDeco::start(PASSWORD, 5))
        .expect("start mock-deco");
    fill(&wrong, true);
    let port = free_port();
    let dir = config_for(&wrong, "not-the-password", port);
    let d = dir.path();
    let lar = Lar::start(d);
    lar.wait_ready();
    wait_until("the plugin to be down", 5, || {
        let line = deco_status(d);
        line.contains("down") && line.contains("rejected the owner password")
    });
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(wrong.logins(), 1, "Lar kept trying after a rejection");
    lar.terminate();
    rt.block_on(wrong.stop());

    assert!(
        begin.elapsed() < Duration::from_secs(60),
        "e2e took {:?}",
        begin.elapsed()
    );
}
