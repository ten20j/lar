//! Wakeup and the Dyson entities through the real binary: `dev/live-config` pointed at two
//! in-process `mock-dyson`s and `mock-ntfy` (card E). Real time; the wait in `wakeup.yaml` is
//! shortened from 30 s to 2 s.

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
    // Nor the alarm, whose start-up run would add a report push (alarm_e2e covers it).
    std::fs::remove_file(dir.path().join("plugins/alarm.yaml")).unwrap();
    for entry in std::fs::read_dir(dir.path().join("automations")).unwrap() {
        let path = entry.unwrap().path();
        if path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("alarm_")
        {
            std::fs::remove_file(path).unwrap();
        }
    }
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

    fn state(&self, entity: &str) -> Option<String> {
        let v = self.get(&format!("/api/states/{entity}"))?;
        v["state"].as_str().map(str::to_owned)
    }

    /// POSTs a form to the UI with the API token (token requests skip the csrf check).
    fn post_form(&self, path: &str, body: &str) -> reqwest::StatusCode {
        self.rt.block_on(async {
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap();
            client
                .post(format!("http://127.0.0.1:{}{path}", self.port))
                .bearer_auth(&self.token)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(body.to_owned())
                .send()
                .await
                .unwrap()
                .status()
        })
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

fn state_sets(mock: &MockDyson) -> usize {
    mock.handle
        .commands()
        .iter()
        .filter(|c| c["msg"] == "STATE-SET")
        .count()
}

/// Puts a mock back to heating, as it starts.
fn heat(mock: &MockDyson) {
    mock.handle.set_product("fmod", "FAN");
    mock.handle.set_product("hmod", "HEAT");
}

/// The mock applies a STATE-SET after its apply delay, so the call returns first.
fn wait_product(mock: &MockDyson, key: &str, want: &str) {
    wait_until(&format!("{key} to become {want}"), 5, || {
        mock.handle.product().get(key).map(String::as_str) == Some(want)
    });
}

fn both_heating(api: &Api) -> bool {
    api.state("climate.office").as_deref() == Some("heat")
        && api.state("climate.evelyn").as_deref() == Some("heat")
}

/// CI measures footprint with the same Wakeup as production, so the copies must not drift.
#[test]
fn ci_wakeup_matches_live_config() {
    let rel = "automations/wakeup.yaml";
    let want = std::fs::read(repo("dev/live-config").join(rel)).unwrap();
    let got = std::fs::read(repo("dev/ci-config").join(rel)).unwrap();
    assert!(
        want == got,
        "dev/ci-config/{rel} differs from dev/live-config/{rel}"
    );
}

#[test]
fn wakeup_and_dyson_entities_through_the_real_binary() {
    let begin = Instant::now();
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

    let port = free_port();
    let dir = live_copy();
    let d = dir.path();
    write(
        &d.join("secrets.yaml"),
        &format!(
            "home_connect_client_id: e2e-client\nhome_connect_client_secret: {}\nntfy_topic: lar-e2e-dyson\n\
             dyson_evelyn_credential: {EVELYN_CREDENTIAL}\ndyson_office_credential: {OFFICE_CREDENTIAL}\n",
            "ef".repeat(32)
        ),
    );
    let edit = |rel: &str, f: &dyn Fn(String) -> String| {
        let text = std::fs::read_to_string(d.join(rel)).unwrap();
        write(&d.join(rel), &f(text));
    };
    edit("lar.yaml", &|t| {
        t.replace("127.0.0.1:8124", &format!("127.0.0.1:{port}"))
            .replace("2026-11-16", "2099-12-31")
    });
    edit("plugins/ntfy.yaml", &|t| {
        t.replace("https://ntfy.sh", &ntfy.url())
    });
    edit("plugins/dyson.yaml", &|t| {
        point_devices(
            &t,
            &[
                (EVELYN_SERIAL, evelyn.addr.port()),
                (OFFICE_SERIAL, office.addr.port()),
            ],
        )
    });
    edit("automations/wakeup.yaml", &|t| {
        t.replace("\"00:00:30\"", "\"00:00:02\"")
    });
    // Home Connect stays signed out; its plugin only needs to start.

    let lar = Lar::start(d);
    lar.wait_ready();
    let api = Api {
        rt,
        client: reqwest::Client::new(),
        port,
        token: std::fs::read_to_string(d.join("api-token"))
            .unwrap()
            .trim()
            .to_owned(),
    };
    wait_until("both Dysons connected", 20, || {
        api.state("binary_sensor.office_connected").as_deref() == Some("on")
            && api.state("binary_sensor.evelyn_connected").as_deref() == Some("on")
            && both_heating(&api)
    });

    // 4. `lar states`.
    let (code, stdout, stderr) = lar_cli(d, &["states", "office"]);
    assert_eq!(code, Some(0), "states: {stdout}{stderr}");
    let line = stdout
        .lines()
        .find(|l| l.contains("climate.office"))
        .unwrap_or_else(|| panic!("no climate.office in {stdout}"));
    assert!(line.contains("heat"), "{line}");

    // 5. A service call from the CLI, then back to heat.
    let (code, stdout, stderr) = lar_cli(
        d,
        &[
            "call",
            "climate.set_hvac_mode",
            "--target",
            "climate.office",
            "--data",
            r#"{"hvac_mode":"cool"}"#,
        ],
    );
    assert_eq!(code, Some(0), "call cool: {stdout}{stderr}");
    wait_product(&office, "hmod", "OFF");
    let (code, stdout, stderr) = lar_cli(
        d,
        &[
            "call",
            "climate.set_hvac_mode",
            "--target",
            "climate.office",
            "--data",
            r#"{"hvac_mode":"heat"}"#,
        ],
    );
    assert_eq!(code, Some(0), "call heat: {stdout}{stderr}");
    wait_product(&office, "hmod", "HEAT");

    // 6. The web UI's entity control.
    let status = api.post_form(
        "/ui/entities/climate.evelyn/call",
        "action=climate.set_hvac_mode&v=off",
    );
    assert_eq!(status, reqwest::StatusCode::SEE_OTHER);
    wait_product(&evelyn, "fmod", "OFF");

    // 7. A good morning: both heaters are turned off and only the monitor's report is sent.
    heat(&evelyn);
    heat(&office);
    wait_until("both climates back to heat", 10, || both_heating(&api));
    let (before_e, before_o) = (state_sets(&evelyn), state_sets(&office));
    let (code, stdout, stderr) = lar_cli(d, &["run", "wakeup"]);
    assert_eq!(code, Some(0), "run 1: {stdout}{stderr}");
    assert!(state_sets(&evelyn) > before_e, "Evelyn got no STATE-SET");
    assert!(state_sets(&office) > before_o, "Office got no STATE-SET");
    wait_product(&evelyn, "fmod", "OFF");
    wait_product(&office, "fmod", "OFF");
    wait_until("the monitor's report", 5, || !ntfy.publishes().is_empty());
    let sent = ntfy.publishes();
    assert_eq!(sent.len(), 1, "messages after run 1: {sent:#?}");
    assert_ne!(sent[0]["title"], "🔥 Heater still on", "{sent:#?}");

    // 8. A heater that ignores the command: the alert says so.
    heat(&evelyn);
    heat(&office);
    wait_until("both climates back to heat again", 10, || {
        both_heating(&api)
    });
    office.handle.ignore_state_set(true);
    let (code, stdout, stderr) = lar_cli(d, &["run", "wakeup"]);
    assert_eq!(code, Some(0), "run 2: {stdout}{stderr}");
    wait_until("the alert", 5, || {
        ntfy.publishes()
            .iter()
            .any(|m| m["title"] == "🔥 Heater still on")
    });
    let sent = ntfy.publishes();
    let alert = sent
        .iter()
        .find(|m| m["title"] == "🔥 Heater still on")
        .unwrap();
    let message = alert["message"].as_str().unwrap();
    assert!(message.contains("office: heat"), "{message}");
    assert!(message.contains("Evelyn: off"), "{message}");
    assert_eq!(alert["topic"], "lar-e2e-dyson", "{sent:#?}");
    office.handle.ignore_state_set(false);

    // 9. A dropped connection shows as `off`, then comes back.
    office.handle.drop_clients();
    wait_until("the office to show disconnected", 5, || {
        api.state("binary_sensor.office_connected").as_deref() == Some("off")
    });
    wait_until("the office to reconnect", 5, || {
        api.state("binary_sensor.office_connected").as_deref() == Some("on")
    });

    // 10. A clean shutdown.
    lar.terminate();
    assert!(
        begin.elapsed() < Duration::from_secs(60),
        "e2e took {:?}",
        begin.elapsed()
    );
}
