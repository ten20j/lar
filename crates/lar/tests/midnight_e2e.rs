//! The midnight tasks end to end (Phase 1 card E): the real `lar` binary and the real CLI against
//! the in-process mock cloud, with the three real plugins and the real `dev/config` files.
//!
//! Only the two waits differ from production: `00:02:00` becomes 4 s and `00:00:30` becomes 2 s
//! (the real timings are covered by the golden test under paused time).

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mock_cloud::MockCloud;
use serde_json::Value;

const TZ: &str = "America/Los_Angeles";

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn dev_config() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dev/config")
}

/// A §5.11 file from `dev/config` with the long waits shortened.
fn shortened(rel: &str) -> String {
    // The LG plugin re-reads the dryer 5 s after a command, so its wait needs more than 4 s.
    let long = if rel.contains("dryer") {
        "00:00:08"
    } else {
        "00:00:04"
    };
    std::fs::read_to_string(dev_config().join(rel))
        .unwrap()
        .replace("\"00:02:00\"", &format!("\"{long}\""))
        .replace("\"00:00:30\"", "\"00:00:02\"")
}

fn write_config(dir: &Path, cloud: &MockCloud, port: u16) {
    write(
        &dir.join("lar.yaml"),
        &format!(
            "time_zone: {TZ}\napi:\n  listen: 127.0.0.1:{port}\nmonitor:\n  notify: notify.pushover\n  report_every_run_until: 2099-01-01\n"
        ),
    );
    write(
        &dir.join("plugins/home_connect.yaml"),
        &format!(
            "client_id: e2e-client\nclient_secret: e2e-secret\napi_base: {}\n",
            cloud.base("home_connect")
        ),
    );
    write(
        &dir.join("plugins/lg_thinq.yaml"),
        &format!(
            "access_token: e2e-token\napi_base: {}\n",
            cloud.base("thinq")
        ),
    );
    write(
        &dir.join("plugins/pushover.yaml"),
        &format!(
            "token: e2e-app\nuser: e2e-user\napi_base: {}\n",
            cloud.base("pushover")
        ),
    );
    for rel in [
        "automations/midnight_tasks.yaml",
        "scripts/run_dishwasher.yaml",
        "scripts/start_dryer.yaml",
    ] {
        write(&dir.join(rel), &shortened(rel));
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

/// CI measures footprint with the same midnight tasks as production, so the copies must not drift.
#[test]
fn ci_config_copies_match_dev_config() {
    let ci = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dev/ci-config");
    for rel in [
        "automations/midnight_tasks.yaml",
        "scripts/run_dishwasher.yaml",
        "scripts/start_dryer.yaml",
    ] {
        let want = std::fs::read(dev_config().join(rel)).unwrap();
        let got = std::fs::read(ci.join(rel)).unwrap();
        assert!(
            want == got,
            "dev/ci-config/{rel} differs from dev/config/{rel}"
        );
    }
}

fn titles(cloud: &MockCloud) -> Vec<String> {
    cloud
        .pushover
        .messages()
        .iter()
        .map(|m| m.get("title").cloned().unwrap_or_default())
        .collect()
}

#[test]
fn midnight_tasks_through_the_real_binary() {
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
    cloud.thinq.set_run_delay(Duration::from_millis(300));

    let port = free_port();
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path(), &cloud, port);

    let lar = Lar::start(dir.path());
    lar.wait_ready();
    let api = Api {
        rt,
        client: reqwest::Client::new(),
        port,
        token: std::fs::read_to_string(dir.path().join("api-token"))
            .unwrap()
            .trim()
            .to_owned(),
    };

    // Home Connect starts signed out; the mock approves the device flow after one pending poll.
    let (code, stdout, stderr) = lar_cli(dir.path(), &["call", "home_connect.login"]);
    assert_eq!(code, Some(0), "login: {stdout}{stderr}");
    wait_until("home_connect ok and the dishwasher entities", 40, || {
        api.plugin_ok("home_connect") && api.state_exists("switch.dishwasher_power")
    });
    wait_until("the dryer entities", 20, || {
        api.state_exists("select.dryer_operation")
    });

    // A good night: both appliances start and the monitor sends only its "✓" report.
    let (code, stdout, stderr) = lar_cli(dir.path(), &["run", "midnight_tasks"]);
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
    let thinq = cloud.thinq.requests();
    assert!(
        thinq.iter().any(|r| r.method == "POST"
            && r.body
                .as_ref()
                .is_some_and(|b| b.to_string().contains("START"))),
        "no START control: {thinq:#?}"
    );
    wait_until("the success report", 5, || {
        !cloud.pushover.messages().is_empty()
    });
    assert_eq!(
        titles(&cloud),
        vec!["Lar: Midnight tasks ✓".to_owned()],
        "messages after run 1"
    );

    // A bad night: the dishwasher is idle again with its door open, so the program never starts.
    cloud.home_connect.set_door("Open");
    cloud.home_connect.set_operation_state("Ready");
    cloud.thinq.set_state("INITIAL");
    let (code, stdout, stderr) = lar_cli(dir.path(), &["run", "midnight_tasks"]);
    assert_eq!(code, Some(0), "run 2: {stdout}{stderr}");
    wait_until("the alert and the second report", 5, || {
        cloud.pushover.messages().len() >= 3
    });
    let sent = titles(&cloud);
    assert!(
        sent.iter().any(|t| t == "🧼 Dishwasher Error 🫧"),
        "no dishwasher alert in {sent:?}"
    );
    assert_eq!(sent.len(), 3, "messages after run 2: {sent:?}");

    lar.terminate();
    assert!(
        begin.elapsed() < Duration::from_secs(60),
        "e2e took {:?}",
        begin.elapsed()
    );
}
