//! Recorded history through the real binary: `dev/live-config` pointed at two in-process
//! `mock-dyson`s and `mock-ntfy`, with `history: {flush_interval: 1s}` (Phase 3 card E). Real time.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mock_dyson::{DeviceSpec, MockDyson};
use serde_json::Value;

const EVELYN_SERIAL: &str = "AB1-US-ABC1234A";
const OFFICE_SERIAL: &str = "CD2-US-DEF5678B";
const EVELYN_CREDENTIAL: &str = "e2e-evelyn-credential";
const OFFICE_CREDENTIAL: &str = "e2e-office-credential";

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

/// A temp copy of `dev/live-config`.
fn live_copy() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&repo("dev/live-config"), dir.path());
    // The Deco plugin would try to log in to the real Deco (192.168.68.1); deco_e2e covers it.
    std::fs::remove_file(dir.path().join("plugins/deco.yaml")).unwrap();
    // Nor may the Z-Wave plugin open the stick's real port (zwave_e2e covers it).
    std::fs::remove_file(dir.path().join("plugins/zwave.yaml")).unwrap();
    dir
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

struct Api {
    rt: tokio::runtime::Runtime,
    client: reqwest::Client,
    port: u16,
    token: String,
}

impl Api {
    fn get(&self, path: &str) -> Option<Value> {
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
            resp.json().await.ok()
        })
    }

    /// The status code and body of a GET, whatever the status.
    fn raw(&self, path: &str) -> (u16, String) {
        self.rt.block_on(async {
            let resp = self
                .client
                .get(format!("http://127.0.0.1:{}{path}", self.port))
                .bearer_auth(&self.token)
                .send()
                .await
                .unwrap();
            (resp.status().as_u16(), resp.text().await.unwrap())
        })
    }

    fn state(&self, entity: &str) -> Option<String> {
        let v = self.get(&format!("/api/states/{entity}"))?;
        v["state"].as_str().map(str::to_owned)
    }
}

/// Points each device of a `plugins/dyson.yaml` at a mock: in file order, its `serial:` line
/// becomes the mock's serial and its `host:` line becomes 127.0.0.1 plus the mock's port.
/// Works on the placeholder file and on the real imported one alike.
fn point_devices(text: &str, mocks: &[(&str, u16)]) -> String {
    let mut device = None::<usize>;
    let mut out = String::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        let indent = &line[..line.len() - trimmed.len()];
        if trimmed.starts_with("- name:") {
            device = Some(device.map_or(0, |d| d + 1));
        }
        let field_indent = if trimmed.starts_with("- ") {
            format!("{indent}  ")
        } else {
            indent.to_owned()
        };
        match device {
            Some(d) if trimmed.starts_with("serial:") => {
                out.push_str(&format!("{indent}serial: \"{}\"\n", mocks[d].0));
            }
            Some(d) if trimmed.starts_with("host:") => {
                out.push_str(&format!(
                    "{indent}host: \"127.0.0.1\"\n{field_indent}port: {}\n",
                    mocks[d].1
                ));
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    assert_eq!(device, Some(mocks.len() - 1), "{text}");
    out
}

fn wait_until(what: &str, secs: u64, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn spec(serial: &str, credential: &str) -> DeviceSpec {
    DeviceSpec {
        serial: serial.into(),
        credential: credential.into(),
        product_type: "455".into(),
    }
}

/// The two mock Dysons and mock-ntfy, with a runtime that keeps them serving.
struct Mocks {
    rt: Option<tokio::runtime::Runtime>,
    evelyn: MockDyson,
    office: MockDyson,
    ntfy: mock_ntfy::MockNtfy,
}

fn start_mocks() -> Mocks {
    lar_core::http::install_crypto_provider();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let loopback = || "127.0.0.1:0".parse().unwrap();
    let evelyn = rt
        .block_on(mock_dyson::start(
            loopback(),
            spec(EVELYN_SERIAL, EVELYN_CREDENTIAL),
        ))
        .unwrap();
    let office = rt
        .block_on(mock_dyson::start(
            loopback(),
            spec(OFFICE_SERIAL, OFFICE_CREDENTIAL),
        ))
        .unwrap();
    let ntfy = rt
        .block_on(mock_ntfy::MockNtfy::start_local(Duration::from_secs(1)))
        .unwrap();
    Mocks {
        rt: Some(rt),
        evelyn,
        office,
        ntfy,
    }
}

/// A copy of `dev/live-config` pointed at the mocks, with `history_yaml` appended to `lar.yaml`.
fn config_for(m: &Mocks, port: u16, history_yaml: &str) -> tempfile::TempDir {
    let dir = live_copy();
    let d = dir.path();
    write(
        &d.join("secrets.yaml"),
        &format!(
            "home_connect_client_id: e2e-client\nhome_connect_client_secret: {}\nntfy_topic: lar-e2e-history\n\
             dyson_evelyn_credential: {EVELYN_CREDENTIAL}\ndyson_office_credential: {OFFICE_CREDENTIAL}\n",
            "ef".repeat(32)
        ),
    );
    let edit = |rel: &str, f: &dyn Fn(String) -> String| {
        let text = std::fs::read_to_string(d.join(rel)).unwrap();
        write(&d.join(rel), &f(text));
    };
    edit("lar.yaml", &|t| {
        format!(
            "{}\n{history_yaml}",
            t.replace("127.0.0.1:8124", &format!("127.0.0.1:{port}"))
                .replace("2026-11-16", "2099-12-31")
        )
    });
    edit("plugins/ntfy.yaml", &|t| {
        t.replace("https://ntfy.sh", &m.ntfy.url())
    });
    edit("plugins/dyson.yaml", &|t| {
        point_devices(
            &t,
            &[
                (EVELYN_SERIAL, m.evelyn.addr.port()),
                (OFFICE_SERIAL, m.office.addr.port()),
            ],
        )
    });
    dir
}

fn api_for(rt: tokio::runtime::Runtime, dir: &Path, port: u16) -> Api {
    Api {
        rt,
        client: reqwest::Client::new(),
        port,
        token: std::fs::read_to_string(dir.join("api-token"))
            .unwrap()
            .trim()
            .to_owned(),
    }
}

/// The `state` column of `lar history <entity> --csv` (header skipped), oldest first.
fn csv_states(dir: &Path, entity: &str, since: &str) -> Vec<String> {
    let (code, stdout, stderr) = lar_cli(dir, &["history", entity, "--since", since, "--csv"]);
    if code != Some(0) {
        return Vec::new();
    }
    let mut lines = stdout.lines();
    assert_eq!(lines.next(), Some("time,state"), "{stdout}{stderr}");
    lines
        .filter_map(|l| l.split_once(',').map(|(_, s)| s.to_owned()))
        .collect()
}

/// One more temperature on the office mock, then `dyson.refresh`; returns the state Lar shows.
fn new_reading(api: &Api, d: &Path, office: &MockDyson, tact: &str) -> String {
    let before = api.state("sensor.office_temperature");
    office.handle.set_env("tact", tact);
    let (code, stdout, stderr) = lar_cli(d, &["call", "dyson.refresh"]);
    assert_eq!(code, Some(0), "refresh: {stdout}{stderr}");
    let mut now = None;
    wait_until("the new temperature", 10, || {
        now = api.state("sensor.office_temperature");
        now.is_some() && now != before
    });
    now.unwrap()
}

#[test]
fn history_through_the_real_binary() {
    let begin = Instant::now();
    let mut m = start_mocks();
    let port = free_port();
    let dir = config_for(&m, port, "history:\n  flush_interval: 1s\n");
    let d = dir.path();

    let lar = Lar::start(d);
    lar.wait_ready();
    let api = api_for(m.rt.take().unwrap(), d, port);
    wait_until("both Dysons connected", 20, || {
        api.state("binary_sensor.office_connected").as_deref() == Some("on")
            && api.state("binary_sensor.evelyn_connected").as_deref() == Some("on")
            && api.state("sensor.office_temperature").is_some()
            && api.state("climate.evelyn").as_deref() == Some("heat")
    });

    // 3. Three new readings, then Evelyn off.
    let shown: Vec<String> = ["2950", "2960", "2970"]
        .iter()
        .map(|t| new_reading(&api, d, &m.office, t))
        .collect();
    let (code, stdout, stderr) = lar_cli(
        d,
        &[
            "call",
            "climate.set_hvac_mode",
            "--target",
            "climate.evelyn",
            "--data",
            r#"{"hvac_mode":"off"}"#,
        ],
    );
    assert_eq!(code, Some(0), "call off: {stdout}{stderr}");

    // 4. Within 5 s, the CLI lists them in order.
    wait_until("the readings in `lar history`", 5, || {
        let got = csv_states(d, "sensor.office_temperature", "10m");
        got.len() >= 3 && got[got.len() - 3..] == shown[..]
    });
    wait_until("Evelyn's states in `lar history`", 5, || {
        let got = csv_states(d, "climate.evelyn", "10m");
        got.len() >= 2 && got[got.len() - 2..] == ["heat", "off"]
    });

    // 5. The entity page and the API.
    let (status, page) = api.raw("/ui/entities/sensor.office_temperature");
    assert_eq!(status, 200, "{page}");
    assert!(page.contains("<svg"), "no chart in the entity page");
    for v in &shown {
        assert!(page.contains(v.as_str()), "reading {v} not in the page");
    }
    let (status, body) = api.raw(
        "/api/history/period?filter_entity_id=sensor.office_temperature,climate.evelyn&minimal_response",
    );
    assert_eq!(status, 200, "{body}");
    let lists: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(lists.as_array().map(Vec::len), Some(2), "{body}");
    let (status, body) = api.raw("/api/lar/history/status");
    assert_eq!(status, 200, "{body}");
    let st: Value = serde_json::from_str(&body).unwrap();
    assert!(st["series"].as_u64().unwrap_or(0) > 0, "{body}");
    assert_eq!(st["write_errors"], 0, "{body}");
    assert!(d.join("history.db").exists(), "no history.db");

    // 6. A last reading, then SIGTERM right away. It is saved at shutdown, not by a flush.
    let last = new_reading(&api, d, &m.office, "2980");
    lar.terminate();
    let lar = Lar::start(d);
    lar.wait_ready();
    let got = csv_states(d, "sensor.office_temperature", "10m");
    let mut tail = shown.clone();
    tail.push(last);
    // The restart may add "unavailable" after them until the plugin reconnects.
    assert!(
        got.windows(tail.len()).any(|w| w == tail.as_slice()),
        "{got:?} does not hold {tail:?} in order"
    );
    lar.terminate();

    // 7. With history off: no file, and the API says so.
    let port2 = free_port();
    let off = config_for(&m, port2, "history:\n  enabled: false\n");
    let lar = Lar::start(off.path());
    lar.wait_ready();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let api2 = api_for(rt, off.path(), port2);
    let (status, body) = api2.raw("/api/history/period?filter_entity_id=sensor.office_temperature");
    assert_eq!(status, 404, "{body}");
    let (status, _) = api2.raw("/api/lar/history/status");
    assert_eq!(status, 404);
    lar.terminate();
    assert!(
        !off.path().join("history.db").exists(),
        "history.db created with history off"
    );

    assert!(
        begin.elapsed() < Duration::from_secs(60),
        "e2e took {:?}",
        begin.elapsed()
    );
}
