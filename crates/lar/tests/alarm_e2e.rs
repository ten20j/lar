//! The alarm through the real binary (Phase 7 card E): `mock-zwave` with two door sensors,
//! `mock-ntfy`, `mock-deco`, one `mock-airplay` speaker, and the shipped `alarm_*.yaml`
//! automations and siren scripts. Real time. No real speaker is involved (D112).
//!
//! Three tests, so they run side by side: Test A the main flow (under 60 s), Test B the trigger
//! time (about 70 s) and Test C the midnight rules (under 40 s). Each starts its own hub.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use lar_zwave::HomeId;
use lar_zwave::security::{FixedRandom, Keys, NetworkKey, SecurityClass};
use lar_zwave::testing::SimNode;
use mock_airplay::{MockConfig as SpeakerConfig, MockEvent, MockReceiver};
use mock_deco::{MockClient, MockDeco, MockUnit};
use mock_ntfy::MockNtfy;
use mock_zwave::{MockConfig, MockNode, MockStick};
use serde_json::Value;

const HOME: u32 = 0xCAFE_F00D;
const FRONT: u8 = 9;
const SLIDER: u8 = 14;
const KEY_ACCESS: &str = "000102030405060708090a0b0c0d0e0f";
const KEY_AUTH: &str = "101112131415161718191a1b1c1d1e1f";
const KEY_UNAUTH: &str = "202122232425262728292a2b2c2d2e2f";
const DECO_PASSWORD: &str = "e2e-deco-password";
const MAIN_UNIT: &str = "AA-AA-AA-AA-AA-01";
const PANEL: &str = "alarm_control_panel.security";
const WEB_PASSWORD: &str = "e2e-web-password-1";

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

/// Runs `lar <args> --config <dir>`; returns the exit code and both output streams. `TZ` is set
/// so printed times do not depend on the machine.
fn lar_cli(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lar"))
        .args(args)
        .arg("--config")
        .arg(dir)
        .env_remove("LAR_CONFIG")
        .env("TZ", "UTC")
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
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            port,
            token: std::fs::read_to_string(dir.join("api-token"))
                .unwrap()
                .trim()
                .to_owned(),
        }
    }

    fn entity(&self, entity: &str) -> Option<Value> {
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
            serde_json::from_str(&resp.text().await.ok()?).ok()
        })
    }

    fn state(&self, entity: &str) -> Option<String> {
        self.entity(entity)?["state"].as_str().map(str::to_owned)
    }

    fn attr(&self, entity: &str, key: &str) -> Option<Value> {
        let v = self.entity(entity)?;
        Some(v["attributes"][key].clone())
    }

    fn panel(&self) -> String {
        self.state(PANEL).unwrap_or_default()
    }

    /// Sets the web password through `/setup`, logs in through `/login` and returns the cookie.
    fn web_login(&self) -> String {
        self.rt.block_on(async {
            let base = format!("http://127.0.0.1:{}", self.port);
            let setup = self
                .client
                .post(format!("{base}/setup"))
                .form(&[("password", WEB_PASSWORD), ("confirm", WEB_PASSWORD)])
                .send()
                .await
                .unwrap();
            assert!(setup.status().is_redirection(), "setup: {}", setup.status());
            let login = self
                .client
                .post(format!("{base}/login"))
                .form(&[("password", WEB_PASSWORD), ("next", "/ui/alarm")])
                .send()
                .await
                .unwrap();
            assert!(login.status().is_redirection(), "login: {}", login.status());
            let set = login
                .headers()
                .get_all("set-cookie")
                .iter()
                .filter_map(|v| v.to_str().ok())
                .find(|v| v.starts_with("lar_session="))
                .expect("a lar_session cookie")
                .to_owned();
            set.split(';').next().unwrap().to_owned()
        })
    }

    /// The status of `GET /ui/alarm` with the cookie carried by hand.
    fn alarm_page(&self, cookie: &str) -> (u16, String) {
        self.rt.block_on(async {
            let resp = self
                .client
                .get(format!("http://127.0.0.1:{}/ui/alarm", self.port))
                .header("cookie", cookie)
                .send()
                .await
                .unwrap();
            let status = resp.status().as_u16();
            (status, resp.text().await.unwrap_or_default())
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

/// The `state` column of `lar history <entity> --csv` (header skipped), oldest first, with
/// neighbouring repeats folded (an attribute change can add a row with the same state).
fn csv_states(dir: &Path, entity: &str) -> Vec<String> {
    let (code, stdout, _) = lar_cli(dir, &["history", entity, "--since", "10m", "--csv"]);
    if code != Some(0) {
        return Vec::new();
    }
    let mut rows: Vec<String> = stdout
        .lines()
        .skip(1)
        .filter_map(|l| l.split_once(',').map(|(_, s)| s.to_owned()))
        .collect();
    rows.dedup();
    rows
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

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn unit() -> MockUnit {
    MockUnit {
        mac: MAIN_UNIT.into(),
        nickname: "living_room".into(),
        custom_nickname: Some("living room".into()),
        ip: "192.168.68.1".into(),
        main: true,
        model: "X55".into(),
    }
}

/// Jim's phone is on the Wi-Fi, or not.
fn fill(mock: &MockDeco, with_jim: bool) {
    mock.set_units(vec![unit()]);
    let clients = if with_jim {
        vec![MockClient {
            mac: "AA-BB-CC-DD-EE-01".into(),
            name: "Jim phone".into(),
            ip: "192.168.68.20".into(),
            online: true,
            connection_type: "band5".into(),
            interface: "main".into(),
        }]
    } else {
        vec![]
    };
    mock.set_clients(MAIN_UNIT, clients);
}

/// A 16-bit mono 44.1 kHz WAV of `secs` seconds of a quiet 330 Hz tone.
fn wav(secs: u32) -> Vec<u8> {
    let rate = 44_100u32;
    let frames = rate * secs;
    let mut data = Vec::with_capacity(frames as usize * 2);
    for n in 0..frames {
        let t = f64::from(n) / f64::from(rate);
        let s = (t * 330.0 * std::f64::consts::TAU).sin() * 3000.0;
        data.extend_from_slice(&(s as i16).to_le_bytes());
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    out
}

/// Keeps the lines of a shipped file that don't mention a speaker this test doesn't run.
fn without_speaker(text: &str, entity: &str) -> String {
    assert!(text.contains(entity), "the shipped file lost {entity}");
    text.lines()
        .filter(|l| !l.contains(entity))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// The shipped text of a live-config file.
fn shipped(rel: &str) -> String {
    std::fs::read_to_string(repo(rel)).unwrap()
}

/// Everything one test needs, except the real binary.
struct Rig {
    rt: tokio::runtime::Runtime,
    ntfy: MockNtfy,
    stick: MockStick,
    front: SimNode,
    slider: SimNode,
    front_seq: AtomicU8,
    slider_seq: AtomicU8,
    speaker: MockReceiver,
    deco: MockDeco,
    api_port: u16,
    dir: tempfile::TempDir,
}

impl Rig {
    /// Builds the mocks and the config directory. `tweak` edits the shipped automations'
    /// text as `(file name, text)` before it is written.
    fn new(tweak: impl Fn(&str, String) -> String) -> Rig {
        lar_core::http::install_crypto_provider();
        let rt = runtime();
        let ntfy = rt
            .block_on(MockNtfy::start_local(Duration::from_secs(1)))
            .unwrap();
        // The stick's pseudo-terminal needs the runtime, so it starts inside it.
        let (stick, port) = rt.block_on(async {
            MockStick::spawn_pty(MockConfig {
                home_id: HOME,
                own_node: 1,
                library: "Z-Wave 7.21".into(),
                chip: (7, 0),
                nodes: vec![mock_node(FRONT), mock_node(SLIDER)],
                nvm: vec![0; 16],
                supports_node_id_setup: true,
                supports_nvm_ext: false,
            })
            .expect("start mock-zwave")
        });
        let front = sensor(FRONT, 0x40);
        let slider = sensor(SLIDER, 0x60);
        stick.set_responder(FRONT, front.responder());
        stick.set_responder(SLIDER, slider.responder());
        let speaker = rt
            .block_on(MockReceiver::start(SpeakerConfig {
                name: "Kitchen".into(),
                model: "AudioAccessory5,1".into(),
                initial_volume_db: -20.0,
                faults: vec![],
            }))
            .unwrap();
        let deco = rt
            .block_on(MockDeco::start(DECO_PASSWORD, 5))
            .expect("start mock-deco");
        fill(&deco, true);

        let api_port = free_port();
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        write(
            &d.join("lar.yaml"),
            &format!(
                "time_zone: UTC\napi:\n  listen: 127.0.0.1:{api_port}\n\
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
        write(
            &d.join("plugins/zwave.yaml"),
            &format!(
                "port: {}\nkeys:\n  s2_access_control: !secret zwave_s2_access_control\n  \
                 s2_authenticated: !secret zwave_s2_authenticated\n  \
                 s2_unauthenticated: !secret zwave_s2_unauthenticated\nnodes:\n  \
                 - {{id: 9, name: Front door, kind: contact, security: s2_authenticated}}\n  \
                 - {{id: 14, name: Family sliding door, kind: contact, security: s2_authenticated}}\n",
                port.display()
            ),
        );
        write(
            &d.join("plugins/deco.yaml"),
            &format!(
                "host: \"{}\"\npassword: {DECO_PASSWORD}\npoll_interval_secs: 1\n\
                 consider_home_secs: 0\noutage_secs: 60\n\
                 people:\n  - name: Jim\n    macs: [\"aa:bb:cc:dd:ee:01\"]\n",
                deco.base()
            ),
        );
        write(
            &d.join("plugins/ntfy.yaml"),
            &format!(
                "server: {}\ntopic: lar-e2e-alarm\nsubscribe: false\n",
                ntfy.url()
            ),
        );
        write(
            &d.join("plugins/airplay.yaml"),
            &format!(
                "speakers:\n  - {{name: Kitchen, host: \"{}\"}}\nrediscover_mins: 0\n",
                speaker.addr()
            ),
        );
        // Away has 3 s delays so the test is short; home is instant, as shipped.
        write(
            &d.join("plugins/alarm.yaml"),
            "name: Security\nmodes:\n  away: {exit_delay_secs: 3, entry_delay_secs: 3}\n  \
             home: {}\ntrigger_mins: 1\nopen_sensors: bypass\nsensors:\n  \
             - {entity: binary_sensor.front_door, tamper: binary_sensor.front_door_tamper}\n  \
             - {entity: binary_sensor.family_sliding_door, \
             tamper: binary_sensor.family_sliding_door_tamper}\n",
        );
        // The shipped siren scripts with only the Kitchen speaker.
        let siren = shipped("dev/live-config/scripts/homepod_siren.yaml");
        assert!(siren.contains("intruder.wav"), "{siren}");
        let stop = shipped("dev/live-config/scripts/homepod_siren_stop.yaml");
        let kitchen_only = |text: &str| {
            let text = without_speaker(text, "media_player.living_room");
            let text = without_speaker(&text, "media_player.master_bath");
            without_speaker(&text, "media_player.master")
        };
        write(&d.join("scripts/homepod_siren.yaml"), &kitchen_only(&siren));
        write(
            &d.join("scripts/homepod_siren_stop.yaml"),
            &kitchen_only(&stop),
        );
        std::fs::create_dir_all(d.join("media")).unwrap();
        std::fs::write(d.join("media/intruder.wav"), wav(5)).unwrap();
        // Every shipped alarm automation, as shipped unless the test changes it.
        let mut names: Vec<String> = std::fs::read_dir(repo("dev/live-config/automations"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("alarm_") && n.ends_with(".yaml"))
            .collect();
        names.sort();
        assert_eq!(names.len(), 8, "the shipped alarm automations: {names:?}");
        for name in names {
            let text = shipped(&format!("dev/live-config/automations/{name}"));
            write(&d.join("automations").join(&name), &tweak(&name, text));
        }
        Rig {
            rt,
            ntfy,
            stick,
            front,
            slider,
            front_seq: AtomicU8::new(1),
            slider_seq: AtomicU8::new(1),
            speaker,
            deco,
            api_port,
            dir,
        }
    }

    fn d(&self) -> &Path {
        self.dir.path()
    }

    /// Starts the real binary and returns it with an API client, once READY.
    fn start(&self) -> (Lar, Api) {
        let lar = Lar::start(self.d());
        lar.wait_ready();
        let api = Api::new(self.d(), self.api_port);
        (lar, api)
    }

    fn send(&self, node: u8, sim: &SimNode, seq: &AtomicU8, inner: &[u8]) {
        let id = seq.fetch_add(1, Ordering::Relaxed);
        let frame = sim.secure(&SimNode::supervised(id, inner));
        self.rt.block_on(self.stick.inject(node, &frame));
    }

    fn front_door(&self, open: bool) {
        let inner = if open {
            SimNode::door_open()
        } else {
            SimNode::door_closed()
        };
        self.send(FRONT, &self.front, &self.front_seq, &inner);
    }

    fn slider_door(&self, open: bool) {
        let inner = if open {
            SimNode::door_open()
        } else {
            SimNode::door_closed()
        };
        self.send(SLIDER, &self.slider, &self.slider_seq, &inner);
    }

    /// The front door's cover comes off (Home Security, event 0x03).
    fn front_tamper(&self) {
        self.send(
            FRONT,
            &self.front,
            &self.front_seq,
            &SimNode::notification(0x07, 0x03),
        );
    }

    /// Both doors report closed, so no sensor is unknown.
    fn close_both(&self, api: &Api) {
        self.front_door(false);
        self.slider_door(false);
        wait_until("both doors to read off", 5, || {
            api.state("binary_sensor.front_door").as_deref() == Some("off")
                && api.state("binary_sensor.family_sliding_door").as_deref() == Some("off")
        });
    }

    /// A push with this priority whose JSON mentions `needle`.
    fn has_push(&self, priority: i64, needle: &str) -> bool {
        self.ntfy
            .publishes()
            .iter()
            .any(|p| p["priority"] == priority && p.to_string().contains(needle))
    }

    fn wait_push(&self, secs: u64, priority: i64, needle: &str) {
        wait_until(
            &format!("a priority {priority} push with {needle:?}"),
            secs,
            || self.has_push(priority, needle),
        );
        // Keep the push list in the failure message of the next assert, if it comes.
    }

    fn pushes_of(&self, priority: i64) -> usize {
        self.ntfy
            .publishes()
            .iter()
            .filter(|p| p["priority"] == priority)
            .count()
    }

    fn audio(&self) -> usize {
        self.speaker
            .events()
            .iter()
            .filter(|e| matches!(e, MockEvent::Audio { .. }))
            .count()
    }

    fn teardowns(&self) -> usize {
        self.speaker
            .events()
            .iter()
            .filter(|e| matches!(e, MockEvent::Teardown))
            .count()
    }

    /// Fails with every push, for a readable message.
    fn pushes_text(&self) -> String {
        format!("{:#?}", self.ntfy.publishes())
    }
}

#[test]
fn arm_trigger_disarm_and_restart() {
    let begin = Instant::now();
    let rig = Rig::new(|_, text| text);
    let d = rig.d();

    // 1. READY; the CLI shows a disarmed alarm, both doors closed, auto-arm on.
    let (lar, api) = rig.start();
    wait_until("the panel", 5, || api.panel() == "disarmed");
    rig.close_both(&api);
    wait_until("the auto-arm switch", 5, || {
        api.state("switch.security_auto_arm").as_deref() == Some("on")
    });
    let status = lar_ok(d, &["alarm"]);
    assert!(status.contains("State: disarmed"), "{status}");
    assert!(status.contains("Auto-arm: on"), "{status}");
    assert!(
        !status.contains("Open:") && !status.contains("Unavailable:"),
        "{status}"
    );
    wait_until("the speaker to be idle", 5, || {
        api.state("media_player.kitchen").as_deref() == Some("idle")
    });

    // 2. Arm away: arming, then armed_away within 4 s; ntfy says "Armed away".
    let out = lar_ok(d, &["alarm", "arm", "away"]);
    assert!(out.contains("State: arming"), "{out}");
    let status = lar_ok(d, &["alarm"]);
    assert!(
        status.contains("Mode: away") && status.contains("Until: "),
        "{status}"
    );
    wait_until("armed_away", 4, || api.panel() == "armed_away");
    rig.wait_push(3, 2, "Armed away");

    // 3. The front door opens: pending, and the entry push. 3 s later: triggered, the speaker
    // plays, and a priority 5 push names the door.
    rig.front_door(true);
    wait_until("pending", 3, || api.panel() == "pending");
    rig.wait_push(3, 4, "Front door opened. Disarm within");
    wait_until("triggered", 5, || api.panel() == "triggered");
    wait_until("the siren to play", 5, || rig.audio() > 0);
    rig.wait_push(3, 5, "Front door");
    assert!(rig.has_push(5, "Intruder"), "{}", rig.pushes_text());

    // 4. Disarm from the CLI: the speaker tears down within 3 s, and ntfy says who did it.
    let before = rig.teardowns();
    lar_ok(d, &["alarm", "disarm"]);
    wait_until("the speaker to tear down", 3, || rig.teardowns() > before);
    wait_until("disarmed", 3, || api.panel() == "disarmed");
    rig.wait_push(3, 3, "Alarm disarmed by lar CLI");
    rig.front_door(false);
    wait_until("the front door to read off", 3, || {
        api.state("binary_sensor.front_door").as_deref() == Some("off")
    });

    // The web login: set a password, log in, and see the alarm page.
    let cookie = api.web_login();
    let (status, page) = api.alarm_page(&cookie);
    assert_eq!(status, 200, "{page}");

    // 5. Home mode: the slider opens, and the alarm triggers at once. A restart while triggered
    // keeps the alarm triggered, the speaker plays again (the start trigger), and no second
    // priority 5 push goes out.
    lar_ok(d, &["alarm", "arm", "home"]);
    wait_until("armed_home", 2, || api.panel() == "armed_home");
    rig.slider_door(true);
    wait_until("triggered at once", 3, || api.panel() == "triggered");
    rig.wait_push(3, 5, "Family sliding door");
    let urgent = rig.pushes_of(5);
    wait_until("the siren to play", 5, || rig.audio() > 0);
    lar.terminate();
    let played = rig.audio();
    let (lar, api) = rig.start();
    assert_eq!(api.panel(), "triggered", "after the restart");
    wait_until("the siren to play again", 8, || rig.audio() > played + 20);
    // The web session survived the restart (D110).
    let (status, page) = api.alarm_page(&cookie);
    assert_eq!(status, 200, "the session after a restart: {page}");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(
        rig.pushes_of(5),
        urgent,
        "a second priority 5 push: {}",
        rig.pushes_text()
    );
    assert_eq!(api.panel(), "triggered");
    lar_ok(d, &["alarm", "disarm"]);
    wait_until("disarmed", 3, || api.panel() == "disarmed");

    // 6. The slider is still open: arming away skips it until it closes.
    lar_ok(d, &["alarm", "arm", "away"]);
    wait_until("armed_away", 5, || api.panel() == "armed_away");
    assert_eq!(
        api.attr(PANEL, "bypassed"),
        Some(serde_json::json!(["Family sliding door"]))
    );
    rig.wait_push(3, 4, "Family sliding door");
    rig.slider_door(false);
    wait_until("the bypass to end", 3, || {
        api.attr(PANEL, "bypassed") == Some(serde_json::json!([]))
    });
    lar_ok(d, &["alarm", "disarm"]);
    wait_until("disarmed", 3, || api.panel() == "disarmed");

    // 7. History lists the states in order.
    let want = [
        "disarmed",
        "arming",
        "armed_away",
        "pending",
        "triggered",
        "disarmed",
        "armed_home",
        "triggered",
        "disarmed",
        "arming",
        "armed_away",
        "disarmed",
    ];
    wait_until("the panel's history", 5, || csv_states(d, PANEL) == want);

    lar.terminate();
    assert!(
        begin.elapsed() < Duration::from_secs(60),
        "e2e took {:?}",
        begin.elapsed()
    );
}

/// After the trigger time (`trigger_mins: 1`) the panel goes back to armed and the siren stops.
#[test]
fn a_tamper_triggers_and_the_trigger_time_ends() {
    let rig = Rig::new(|_, text| text);
    let d = rig.d();
    let (lar, api) = rig.start();
    wait_until("the panel", 5, || api.panel() == "disarmed");
    rig.close_both(&api);

    lar_ok(d, &["alarm", "arm", "away"]);
    wait_until("armed_away", 5, || api.panel() == "armed_away");

    // The cover comes off: the alarm triggers at once, with no entry delay.
    rig.front_tamper();
    wait_until("triggered", 4, || api.panel() == "triggered");
    assert_eq!(
        api.attr(PANEL, "triggered_by"),
        Some(serde_json::json!("binary_sensor.front_door_tamper"))
    );
    rig.wait_push(3, 5, "Tamper: Front door");
    wait_until("the siren to play", 5, || rig.audio() > 0);

    // After a minute: armed again, the siren stops, and ntfy says so.
    let before = rig.teardowns();
    wait_until("armed_away again", 75, || api.panel() == "armed_away");
    rig.wait_push(3, 3, "Siren stopped after the trigger time");
    wait_until("the speaker to tear down", 3, || rig.teardowns() > before);

    lar_ok(d, &["alarm", "disarm"]);
    wait_until("disarmed", 3, || api.panel() == "disarmed");
    lar.terminate();
}

/// The wall-clock time `secs` from `base`, as `HH:MM:SS` in UTC.
fn clock(base: jiff::Timestamp, secs: i64) -> String {
    let t = jiff::Timestamp::from_second(base.as_second() + secs).unwrap();
    t.to_zoned(jiff::tz::TimeZone::UTC)
        .strftime("%H:%M:%S")
        .to_string()
}

/// The midnight rules. The shipped `alarm_auto_arm.yaml` and `alarm_auto_disarm.yaml` get lists of
/// `at:` times a few seconds apart, one per step, so a single start covers all four steps.
#[test]
fn the_midnight_rules() {
    let begin = Instant::now();
    let base = jiff::Timestamp::now();
    // Times are relative to `base`, taken before the hub starts. A1 and A2 and A3 are auto-arm
    // times; D1 and D2 are auto-disarm times.
    let (a1, d1, a2, a3, d2) = (11, 15, 19, 27, 36);
    let arm_times = [a1, a2, a3].map(|s| clock(base, s));
    let disarm_times = [d1, d2].map(|s| clock(base, s));
    let rig = Rig::new(|name, text| match name {
        "alarm_auto_arm.yaml" => {
            assert!(text.contains("at: \"00:00:00\""), "{text}");
            text.replace(
                "at: \"00:00:00\"",
                &format!("at: [\"{}\"]", arm_times.join("\", \"")),
            )
        }
        "alarm_auto_disarm.yaml" => {
            assert!(text.contains("at: \"04:00:00\""), "{text}");
            text.replace(
                "at: \"04:00:00\"",
                &format!("at: [\"{}\"]", disarm_times.join("\", \"")),
            )
        }
        _ => text,
    });
    let d = rig.d();
    let (lar, api) = rig.start();
    wait_until("the panel", 5, || api.panel() == "disarmed");
    rig.close_both(&api);
    wait_until("Jim at home", 5, || {
        api.state("binary_sensor.adult_home").as_deref() == Some("on")
    });
    let behind = |step: &str, secs: i64| {
        let now = jiff::Timestamp::now().as_second() - base.as_second();
        assert!(
            now < secs,
            "{step}: the test was {now} s in; the step needs < {secs}"
        );
    };

    // 1. Jim home, switch on: armed_home at the auto-arm time, with a priority 2 push; at the
    // auto-disarm time: disarmed.
    behind("step 1", a1);
    wait_until("auto-arm", 15, || api.panel() == "armed_home");
    assert_eq!(
        api.attr(PANEL, "changed_by"),
        Some(serde_json::json!("auto-arm"))
    );
    rig.wait_push(3, 2, "Armed home (auto-arm)");
    behind("step 1 (disarm)", d1);
    wait_until("auto-disarm", 10, || api.panel() == "disarmed");
    assert_eq!(
        api.attr(PANEL, "changed_by"),
        Some(serde_json::json!("auto-disarm"))
    );

    // 2. Auto-arm off: still disarmed at the auto-arm time, and the "off" push.
    behind("step 2", a2 - 1);
    let out = lar_ok(d, &["alarm", "auto-arm", "off"]);
    assert!(out.contains("Auto-arm: off"), "{out}");
    rig.wait_push(a2 as u64 + 5, 2, "Auto-arm is off");
    assert_eq!(api.panel(), "disarmed", "{}", rig.pushes_text());
    lar_ok(d, &["alarm", "auto-arm", "on"]);

    // 3. Jim's phone leaves: adult_home goes off, the reminder arrives, and at the auto-arm time
    // the alarm stays off with the "nobody is home" push.
    fill(&rig.deco, false);
    wait_until("nobody home", 4, || {
        api.state("binary_sensor.adult_home").as_deref() == Some("off")
    });
    rig.wait_push(3, 3, "Nobody is home and the alarm is off");
    behind("step 3", a3 - 1);
    rig.wait_push(a3 as u64, 3, "Nobody is home, so the alarm was not armed");
    assert_eq!(api.panel(), "disarmed", "{}", rig.pushes_text());

    // 4. Armed away by hand: the auto-disarm time leaves it armed.
    lar_ok(d, &["alarm", "arm", "away"]);
    wait_until("armed_away", 5, || api.panel() == "armed_away");
    let now = jiff::Timestamp::now().as_second() - base.as_second();
    assert!(now < d2, "step 4 started too late: {now} s");
    std::thread::sleep(Duration::from_secs((d2 - now + 2).unsigned_abs()));
    assert_eq!(api.panel(), "armed_away", "auto-disarm touched away mode");

    lar_ok(d, &["alarm", "disarm"]);
    lar.terminate();
    assert!(
        begin.elapsed() < Duration::from_secs(60),
        "e2e took {:?}",
        begin.elapsed()
    );
}

/// Lar's templates (minijinja, no Python compatibility) have no string methods such as
/// `.startswith(...)`, which Home Assistant's templates allow; a shipped template that calls one
/// fails only when that branch runs (alarm_problems did, on 2026-11-14). Use tests and filters.
#[test]
fn shipped_templates_call_no_python_string_methods() {
    const METHODS: &[&str] = &[
        "startswith",
        "endswith",
        "split",
        "lower",
        "upper",
        "strip",
        "replace",
        "format",
        "items",
        "keys",
        "values",
        "get",
        "join",
        "count",
        "find",
    ];
    for dir in ["dev/live-config/automations", "dev/live-config/scripts"] {
        for entry in std::fs::read_dir(repo(dir)).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            for m in METHODS {
                assert!(
                    !text.contains(&format!(".{m}(")),
                    "{} calls the Python method .{m}(); use a minijinja test or filter",
                    path.display()
                );
            }
        }
    }
}
