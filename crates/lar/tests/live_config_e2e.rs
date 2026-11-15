//! The Phase 1 go-live config (`dev/live-config`: Home Connect only, alerts through ntfy) tested
//! as shipped: the secrets-free copy of production, with a fake `secrets.yaml`.
//!
//! The end-to-end test differs from production only in where the clouds and Dysons are (in-process mocks),
//! the two long waits (`00:02:00` becomes 4 s) and `report_every_run_until` (far future, so the
//! test does not break after the first week).

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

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

const EVELYN_SERIAL: &str = "AB1-US-ABC1234A";
const OFFICE_SERIAL: &str = "CD2-US-DEF5678B";
const EVELYN_CREDENTIAL: &str = "live-evelyn-credential";
const OFFICE_CREDENTIAL: &str = "live-office-credential";

/// The fake `secrets.yaml` text, with the given Home Connect secret and ntfy topic.
fn fake_secrets(client_id: &str, secret_byte: &str, topic: &str) -> String {
    format!(
        "home_connect_client_id: {client_id}\nhome_connect_client_secret: {}\nntfy_topic: {topic}\n\
         dyson_evelyn_credential: {EVELYN_CREDENTIAL}\ndyson_office_credential: {OFFICE_CREDENTIAL}\n",
        secret_byte.repeat(32)
    )
}

/// Points the copied `plugins/dyson.yaml` at two loopback mocks instead of the real Dysons.
fn point_dyson_at(dir: &Path, evelyn_port: u16, office_port: u16) {
    let path = dir.join("plugins/dyson.yaml");
    let text = std::fs::read_to_string(&path).unwrap();
    let text = point_devices(
        &text,
        &[(EVELYN_SERIAL, evelyn_port), (OFFICE_SERIAL, office_port)],
    );
    assert!(!text.contains("192."), "{text}");
    write(&path, &text);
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

    fn state_exists(&self, entity: &str) -> bool {
        self.get(&format!("/api/states/{entity}")).is_some()
    }

    fn plugin_ok(&self, domain: &str) -> bool {
        let Some(Value::Array(plugins)) = self.get("/api/lar/plugins") else {
            return false;
        };
        plugins
            .iter()
            .any(|p| p["domain"] == domain && p["health"]["status"] == "ok")
    }
}

fn wait_until(what: &str, secs: u64, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn live_run_dishwasher_matches_dev_config() {
    let rel = "scripts/run_dishwasher.yaml";
    let want = std::fs::read(repo("dev/config").join(rel)).unwrap();
    let got = std::fs::read(repo("dev/live-config").join(rel)).unwrap();
    assert!(
        want == got,
        "dev/live-config/{rel} differs from dev/config/{rel}"
    );
}

#[test]
fn live_config_passes_lar_check() {
    let dir = live_copy();
    // `lar check` only reads the config, so it can cover plugins/zwave.yaml too.
    std::fs::copy(
        repo("dev/live-config/plugins/zwave.yaml"),
        dir.path().join("plugins/zwave.yaml"),
    )
    .unwrap();
    // The real client secret is 64 hex characters.
    write(
        &dir.path().join("secrets.yaml"),
        &format!(
            "{}zwave_s2_access_control: {}\nzwave_s2_authenticated: {}\nzwave_s2_unauthenticated: {}\n",
            fake_secrets("check-client", "ab", "lar-check-topic"),
            "a1".repeat(16),
            "b2".repeat(16),
            "c3".repeat(16),
        ),
    );
    let (code, stdout, stderr) = lar_cli(dir.path(), &["check"]);
    assert_eq!(code, Some(0), "lar check: {stdout}{stderr}");
}

#[test]
fn live_midnight_tasks_through_the_real_binary() {
    let begin = Instant::now();
    lar_core::http::install_crypto_provider();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let cloud = rt
        .block_on(mock_cloud::start("127.0.0.1:0".parse().unwrap()))
        .unwrap();
    cloud
        .home_connect
        .set_delays(Duration::from_millis(300), Duration::from_millis(300));
    let ntfy = rt
        .block_on(mock_ntfy::MockNtfy::start_local(Duration::from_secs(1)))
        .unwrap();

    // The two Dysons are never touched (the test runs no wakeup), but must connect quietly.
    let spec = |serial: &str, credential: &str| mock_dyson::DeviceSpec {
        serial: serial.into(),
        credential: credential.into(),
        product_type: "455".into(),
    };
    let evelyn = rt
        .block_on(mock_dyson::start(
            "127.0.0.1:0".parse().unwrap(),
            spec(EVELYN_SERIAL, EVELYN_CREDENTIAL),
        ))
        .unwrap();
    let office = rt
        .block_on(mock_dyson::start(
            "127.0.0.1:0".parse().unwrap(),
            spec(OFFICE_SERIAL, OFFICE_CREDENTIAL),
        ))
        .unwrap();

    let port = free_port();
    let dir = live_copy();
    let d = dir.path();
    write(
        &d.join("secrets.yaml"),
        &fake_secrets("e2e-client", "cd", "lar-e2e-live"),
    );
    point_dyson_at(d, evelyn.addr.port(), office.addr.port());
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
    edit("plugins/home_connect.yaml", &|t| {
        format!("{t}api_base: {}\n", cloud.base("home_connect"))
    });
    edit("automations/midnight_tasks.yaml", &|t| {
        t.replace("\"00:02:00\"", "\"00:00:04\"")
    });
    edit("scripts/run_dishwasher.yaml", &|t| {
        t.replace("\"00:00:30\"", "\"00:00:02\"")
    });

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

    let (code, stdout, stderr) = lar_cli(d, &["call", "home_connect.login"]);
    assert_eq!(code, Some(0), "login: {stdout}{stderr}");
    wait_until("home_connect ok and the dishwasher entities", 40, || {
        api.plugin_ok("home_connect") && api.state_exists("switch.dishwasher_power")
    });

    // A good night: the dishwasher starts; the monitor sends only its low-priority report.
    let (code, stdout, stderr) = lar_cli(d, &["run", "midnight_tasks"]);
    assert_eq!(code, Some(0), "run 1: {stdout}{stderr}");
    let hc = cloud.home_connect.requests();
    assert!(
        hc.iter()
            .any(|r| r.method == "PUT" && r.path.contains("PowerState")),
        "no power PUT: {hc:#?}"
    );
    assert!(
        hc.iter().any(|r| r.method == "PUT"
            && r.body
                .to_string()
                .contains("Dishcare.Dishwasher.Program.Auto2")),
        "no Auto2 program PUT: {hc:#?}"
    );
    // Home Connect only: nothing may reach the LG cloud.
    assert!(
        cloud.thinq.requests().is_empty(),
        "unexpected LG requests: {:#?}",
        cloud.thinq.requests()
    );
    wait_until("the success report", 5, || !ntfy.publishes().is_empty());
    let sent = ntfy.publishes();
    assert_eq!(sent.len(), 1, "messages after run 1: {sent:#?}");
    assert_eq!(sent[0]["title"], "Lar: Midnight tasks ✓", "{sent:#?}");
    assert_eq!(sent[0]["priority"], 2, "{sent:#?}");
    assert_eq!(sent[0]["tags"], json!(["white_check_mark"]), "{sent:#?}");
    assert_eq!(sent[0]["topic"], "lar-e2e-live", "{sent:#?}");

    // A bad night: the door is open and the dishwasher idle, so the program never starts.
    cloud.home_connect.set_door("Open");
    cloud.home_connect.set_operation_state("Ready");
    let (code, stdout, stderr) = lar_cli(d, &["run", "midnight_tasks"]);
    assert_eq!(code, Some(0), "run 2: {stdout}{stderr}");
    wait_until("the alert and the second report", 5, || {
        ntfy.publishes().len() >= 3
    });
    let sent = ntfy.publishes();
    // Run 2 adds two messages: the automation's own alert (priority 4, warning) and, because the
    // run ended with the failed script step tolerated by continue_on_error, the monitor's
    // report for the run (still within report_every_run_until).
    let alert = sent[1..]
        .iter()
        .find(|m| m["title"] == "🧼 Dishwasher Error 🫧")
        .unwrap_or_else(|| panic!("no dishwasher alert in {sent:#?}"));
    assert_eq!(alert["priority"], 4, "{sent:#?}");
    assert_eq!(alert["tags"], json!(["warning"]), "{sent:#?}");
    assert_eq!(sent.len(), 3, "messages after run 2: {sent:#?}");
    let report = sent[1..]
        .iter()
        .find(|m| m["title"] != "🧼 Dishwasher Error 🫧")
        .unwrap();
    assert_eq!(report["priority"], 2, "{sent:#?}");
    assert_eq!(report["tags"], json!(["white_check_mark"]), "{sent:#?}");

    lar.terminate();
    assert!(
        begin.elapsed() < Duration::from_secs(60),
        "e2e took {:?}",
        begin.elapsed()
    );
}
