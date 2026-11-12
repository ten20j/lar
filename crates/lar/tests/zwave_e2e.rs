//! The Z-Wave sensors through the real binary (Phase 5 card E): `mock-zwave` on a pseudo-terminal
//! with two `SimNode` sensors, `mock-ntfy`, and the shipped `leak_alert.yaml`. Real time.
//!
//! Two tests, so they run side by side: one for the main flow (under 60 s), and one for the quiet
//! rule. The plugin checks that rule once a minute, so the second test waits about a minute.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use lar_zwave::HomeId;
use lar_zwave::api::ALLOWED;
use lar_zwave::security::{FixedRandom, Keys, NetworkKey, SecurityClass};
use lar_zwave::testing::SimNode;
use mock_zwave::{MockConfig, MockNode, MockStick};
use serde_json::Value;

const HOME: u32 = 0xCAFE_F00D;
const DOOR: u8 = 9;
const SINK: u8 = 14;
const KEY_ACCESS: &str = "000102030405060708090a0b0c0d0e0f";
const KEY_AUTH: &str = "101112131415161718191a1b1c1d1e1f";
const KEY_UNAUTH: &str = "202122232425262728292a2b2c2d2e2f";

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

    fn state(&self, entity: &str) -> Option<String> {
        self.rt.block_on(async {
            let resp = self
                .client
                .get(format!(
                    "http://127.0.0.1:{}/api/states/{entity}",
                    self.port
                ))
                .bearer_auth(&self.token)
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let v: Value = serde_json::from_str(&resp.text().await.ok()?).ok()?;
            v["state"].as_str().map(str::to_owned)
        })
    }
}

fn wait_until(what: &str, secs: u64, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The `zwave` line of `lar status`.
fn zwave_status(dir: &Path) -> String {
    let (_, stdout, _) = lar_cli(dir, &["status"]);
    stdout
        .lines()
        .find(|l| l.trim_start().starts_with("zwave"))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn zwave_ok(dir: &Path) -> bool {
    let line = zwave_status(dir);
    line.contains("ok") && !line.contains("degraded") && !line.contains("down")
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

fn keys() -> Keys {
    let key = |hex| NetworkKey::from_hex(hex).unwrap();
    Keys {
        s2_access_control: Some(key(KEY_ACCESS)),
        s2_authenticated: Some(key(KEY_AUTH)),
        s2_unauthenticated: Some(key(KEY_UNAUTH)),
    }
}

/// A sensor that shares Lar's keys; `seed` keeps the two sensors' random bytes apart.
fn sensor(id: u8, seed: u8) -> SimNode {
    SimNode::new(
        u16::from(id),
        1,
        HomeId(HOME),
        &keys(),
        SecurityClass::S2Authenticated,
        Arc::new(FixedRandom::new(seed)),
    )
}

fn mock_node(id: u8) -> MockNode {
    MockNode {
        id,
        listening: false,
        generic: 0x07,
        specific: 0x01,
        nif: vec![],
    }
}

/// The fake stick on a pseudo-terminal, with both sensors answering.
fn spawn_stick() -> (MockStick, PathBuf, SimNode, SimNode) {
    let (stick, port) = MockStick::spawn_pty(MockConfig {
        home_id: HOME,
        own_node: 1,
        library: "Z-Wave 7.21".into(),
        chip: (7, 0),
        nodes: vec![mock_node(DOOR), mock_node(SINK)],
        nvm: vec![0; 16],
        supports_node_id_setup: true,
        supports_nvm_ext: false,
    })
    .expect("start mock-zwave");
    let door = sensor(DOOR, 0x40);
    let sink = sensor(SINK, 0x60);
    stick.set_responder(DOOR, door.responder());
    stick.set_responder(SINK, sink.responder());
    (stick, port, door, sink)
}

/// A config directory with the plugin on `port`, the shipped `leak_alert.yaml` and mock-ntfy.
/// `sink_extra` goes on the kitchen sink's line in `zwave.yaml`.
fn config_for(
    zwave_port: &Path,
    ntfy_url: &str,
    api_port: u16,
    sink_extra: &str,
) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        &d.join("lar.yaml"),
        &format!(
            "time_zone: America/Los_Angeles\napi:\n  listen: 127.0.0.1:{api_port}\n\
             history:\n  flush_interval: 1s\n"
        ),
    );
    write(
        &d.join("secrets.yaml"),
        &format!(
            "zwave_s2_access_control: {KEY_ACCESS}\nzwave_s2_authenticated: {KEY_AUTH}\n\
             zwave_s2_unauthenticated: {KEY_UNAUTH}\n"
        ),
    );
    // The shipped file with only the port and the nodes changed.
    let live = std::fs::read_to_string(repo("dev/live-config/plugins/zwave.yaml")).unwrap();
    assert!(live.contains("!secret zwave_s2_authenticated"), "{live}");
    write(
        &d.join("plugins/zwave.yaml"),
        &format!(
            "port: {}\nkeys:\n  s2_access_control: !secret zwave_s2_access_control\n  \
             s2_authenticated: !secret zwave_s2_authenticated\n  \
             s2_unauthenticated: !secret zwave_s2_unauthenticated\nnodes:\n  \
             - {{id: 9, name: Front door, kind: contact, security: s2_authenticated}}\n  \
             - {{id: 14, name: Kitchen sink, kind: leak, security: s2_authenticated{sink_extra}}}\n",
            zwave_port.display()
        ),
    );
    write(
        &d.join("plugins/ntfy.yaml"),
        &format!("server: {ntfy_url}\ntopic: lar-e2e-zwave\nsubscribe: false\n"),
    );
    std::fs::create_dir_all(d.join("automations")).unwrap();
    std::fs::copy(
        repo("dev/live-config/automations/leak_alert.yaml"),
        d.join("automations/leak_alert.yaml"),
    )
    .unwrap();
    dir
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn sensors_through_the_real_binary() {
    let begin = Instant::now();
    lar_core::http::install_crypto_provider();
    let rt = runtime();
    let ntfy = rt
        .block_on(mock_ntfy::MockNtfy::start_local(Duration::from_secs(1)))
        .unwrap();
    // The stick's pseudo-terminal needs the runtime, so it starts inside it.
    let (stick, port, door, sink) = rt.block_on(async { spawn_stick() });
    let api_port = free_port();
    let dir = config_for(&port, &ntfy.url(), api_port, "");
    let d = dir.path();

    // 1. The real binary starts, and the plugin is ok.
    let lar = Lar::start(d);
    lar.wait_ready();
    let api = Api::new(d, api_port);
    wait_until("the zwave plugin to be ok", 5, || zwave_ok(d));

    // 2. A door opens: the entity follows within 2 s.
    let open = door.secure(&SimNode::supervised(1, &SimNode::door_open()));
    rt.block_on(stick.inject(DOOR, &open));
    wait_until("the door to read on", 2, || {
        api.state("binary_sensor.front_door").as_deref() == Some("on")
    });

    // 3. A leak: ntfy gets a priority 5 message within 3 s.
    assert!(ntfy.publishes().is_empty(), "{:?}", ntfy.publishes());
    let wet = sink.secure(&SimNode::supervised(1, &SimNode::notification(0x05, 0x02)));
    rt.block_on(stick.inject(SINK, &wet));
    wait_until("the leak push", 3, || !ntfy.publishes().is_empty());
    let sent = ntfy.publishes();
    assert_eq!(sent.len(), 1, "{sent:#?}");
    assert_eq!(sent[0]["priority"], 5, "{sent:#?}");
    assert_eq!(
        api.state("binary_sensor.kitchen_sink_leak").as_deref(),
        Some("on")
    );

    // 4. SIGTERM: a clean exit. The next run has no S2 session, so the sensor's next frame
    // makes Lar ask for a new one. The door still arrives, and history has no `unknown` row.
    lar.terminate();
    let lar = Lar::start(d);
    lar.wait_ready();
    let api = Api::new(d, api_port);
    wait_until("the zwave plugin to be ok again", 5, || zwave_ok(d));
    let closed = door.secure(&SimNode::supervised(2, &SimNode::door_closed()));
    rt.block_on(stick.inject(DOOR, &closed));
    wait_until("the door to read off", 3, || {
        api.state("binary_sensor.front_door").as_deref() == Some("off")
    });
    wait_until("the door's history", 5, || {
        csv_states(d, "binary_sensor.front_door") == ["on", "off"]
    });
    let rows = csv_states(d, "binary_sensor.kitchen_sink_leak");
    assert!(
        !rows.iter().any(|s| s == "unknown" || s == "unavailable"),
        "leak history after the restart: {rows:?}"
    );

    // 5. The stick goes away: the plugin is down.
    stick.close();
    wait_until("the zwave plugin to be down", 5, || {
        zwave_status(d).contains("down")
    });

    // 6. Every function the host sent is one it may send.
    let functions = stick.functions();
    assert!(!functions.is_empty());
    for f in &functions {
        assert!(ALLOWED.contains(f), "function {f:#04x} is not in ALLOWED");
    }

    lar.terminate();
    assert!(
        begin.elapsed() < Duration::from_secs(60),
        "e2e took {:?}",
        begin.elapsed()
    );
}

/// A sensor that stops talking becomes `unavailable`. The plugin checks once a minute (its
/// `TICK`), so this test waits about 60 s; it runs beside the other one.
#[test]
fn a_quiet_sensor_becomes_unavailable() {
    let begin = Instant::now();
    lar_core::http::install_crypto_provider();
    let rt = runtime();
    let ntfy = rt
        .block_on(mock_ntfy::MockNtfy::start_local(Duration::from_secs(1)))
        .unwrap();
    let (stick, port, door, sink) = rt.block_on(async { spawn_stick() });
    let api_port = free_port();
    // 0.001 hours is 3.6 s.
    let dir = config_for(&port, &ntfy.url(), api_port, ", quiet_after_hours: 0.001");
    let d = dir.path();
    let lar = Lar::start(d);
    lar.wait_ready();
    let api = Api::new(d, api_port);
    wait_until("the zwave plugin to be ok", 5, || zwave_ok(d));

    // Both sensors speak once. Only the kitchen sink has a short limit.
    rt.block_on(stick.inject(DOOR, &door.secure(&SimNode::battery(90))));
    rt.block_on(stick.inject(SINK, &sink.secure(&SimNode::battery(80))));
    wait_until("both batteries", 3, || {
        api.state("sensor.front_door_battery").as_deref() == Some("90")
            && api.state("sensor.kitchen_sink_battery").as_deref() == Some("80")
    });

    wait_until("the kitchen sink to be unavailable", 75, || {
        api.state("sensor.kitchen_sink_battery").as_deref() == Some("unavailable")
    });
    assert_eq!(
        api.state("binary_sensor.kitchen_sink_tamper").as_deref(),
        Some("unavailable")
    );
    // The door keeps its limit of 25 hours.
    assert_eq!(
        api.state("sensor.front_door_battery").as_deref(),
        Some("90")
    );
    assert!(zwave_ok(d), "{}", zwave_status(d));

    lar.terminate();
    assert!(
        begin.elapsed() < Duration::from_secs(100),
        "e2e took {:?}",
        begin.elapsed()
    );
}
