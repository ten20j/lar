//! End to end: the real `lar` binary against an in-process mock ntfy server (Phase 0 plan card W).

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mock_ntfy::MockNtfy;

const TZ: &str = "America/Los_Angeles";
const SENSOR: &str = "sensor.ntfy_last_message";

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn write_automation(dir: &Path, at: &str) {
    write(
        &dir.join("automations/tick.yaml"),
        &format!(
            "id: tick\ntriggers:\n  - trigger: time\n    at: \"{at}\"\nactions:\n  - action: notify.ntfy\n    data:\n      title: Lar\n      message: \"e2e tick {{{{ now() }}}}\"\n"
        ),
    );
}

fn write_config(dir: &Path, ntfy_url: &str, port: u16, at: &str) {
    write(
        &dir.join("lar.yaml"),
        &format!("time_zone: {TZ}\napi:\n  listen: 127.0.0.1:{port}\n"),
    );
    write(
        &dir.join("plugins/ntfy.yaml"),
        &format!("server: {ntfy_url}\ntopic: lar-e2e\nidle_timeout_secs: 5\n"),
    );
    write_automation(dir, at);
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

/// The token `lar serve` wrote, once it exists.
fn api_token(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("api-token")).unwrap()
}

async fn sensor_state(client: &reqwest::Client, port: u16, token: &str) -> Option<String> {
    let resp = client
        .get(format!("http://127.0.0.1:{port}/api/states/{SENSOR}"))
        .bearer_auth(token)
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let v: serde_json::Value = resp.json().await.ok()?;
    v["state"].as_str().map(str::to_owned)
}

#[test]
fn publish_restore_and_check() {
    let begin = Instant::now();
    lar_core::http::install_crypto_provider();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mock = rt
        .block_on(MockNtfy::start_local(Duration::from_secs(1)))
        .unwrap();
    let client = reqwest::Client::new();
    let port = free_port();

    // The trigger is 3 s from now in the config's own zone, so the machine's zone is irrelevant.
    let tz = jiff::tz::TimeZone::get(TZ).unwrap();
    let at = jiff::Zoned::now()
        .with_time_zone(tz)
        .checked_add(jiff::SignedDuration::from_secs(3))
        .unwrap()
        .strftime("%H:%M:%S")
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path(), &mock.url(), port, &at);

    // First run: the tick publishes, and the message comes back over the stream.
    let lar = Lar::start(dir.path());
    lar.wait_ready();
    let token = api_token(dir.path());
    let deadline = Instant::now() + Duration::from_secs(15);
    while mock.publishes().is_empty() {
        assert!(Instant::now() < deadline, "no publish within 15 s");
        std::thread::sleep(Duration::from_millis(50));
    }
    let publishes = mock.publishes();
    let message = publishes[0]["message"].as_str().unwrap().to_owned();
    assert!(message.starts_with("e2e tick "), "message: {message}");
    assert_eq!(publishes[0]["topic"], "lar-e2e");
    let first = loop {
        if let Some(s) = rt.block_on(sensor_state(&client, port, &token)) {
            break s;
        }
        assert!(Instant::now() < deadline, "sensor never appeared");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(first, message);
    lar.terminate();

    // Second run: the sensor is there at READY, restored from the store. The trigger moves far
    // away so this step never races a tick, whatever time the test runs.
    write_automation(dir.path(), "04:00:00");
    let lar = Lar::start(dir.path());
    lar.wait_ready();
    let token = api_token(dir.path());
    let restored = rt.block_on(sensor_state(&client, port, &token));
    assert_eq!(restored.as_deref(), Some(message.as_str()));
    lar.terminate();

    // `lar check` on a broken config.
    let bad = tempfile::tempdir().unwrap();
    write(&bad.path().join("lar.yaml"), "bogus_key: 1\n");
    let out = Command::new(env!("CARGO_BIN_EXE_lar"))
        .args(["check", "--config"])
        .arg(bad.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("lar.yaml:1"), "check output: {stdout}");

    let good = Command::new(env!("CARGO_BIN_EXE_lar"))
        .args(["check", "--config"])
        .arg(dir.path())
        .status()
        .unwrap();
    assert!(good.success());

    assert!(begin.elapsed() < Duration::from_secs(30), "e2e too slow");
}

fn lar_check(dir: &Path) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lar"))
        .args(["check", "--config"])
        .arg(dir)
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn check_names_the_file_with_a_mistyped_action() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path(), "http://127.0.0.1:1", free_port(), "04:00:00");
    write(
        &dir.path().join("automations/tick.yaml"),
        "id: tick\ntriggers:\n  - trigger: time\n    at: \"04:00:00\"\nactions:\n  - action: notify.ntfx\n    data:\n      message: hi\n",
    );
    let (code, stdout) = lar_check(dir.path());
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.contains("automations/tick.yaml: unknown action notify.ntfx"),
        "check output: {stdout}"
    );
}

#[test]
fn check_reports_an_unknown_plugin_field_with_its_line() {
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path(), "http://127.0.0.1:1", free_port(), "04:00:00");
    write(
        &dir.path().join("plugins/ntfy.yaml"),
        "server: http://127.0.0.1:1\ntopic: lar-e2e\nbogus_field: 1\n",
    );
    let (code, stdout) = lar_check(dir.path());
    assert_eq!(code, Some(1), "{stdout}");
    assert!(
        stdout.contains("plugins/ntfy.yaml:3"),
        "check output: {stdout}"
    );
}

#[test]
fn api_token_file_lives_only_while_running_and_is_required() {
    use std::os::unix::fs::PermissionsExt;
    lar_core::http::install_crypto_provider();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let port = free_port();
    let dir = tempfile::tempdir().unwrap();
    write_config(dir.path(), "http://127.0.0.1:1", port, "04:00:00");
    let lar = Lar::start(dir.path());
    lar.wait_ready();

    let path = dir.path().join("api-token");
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/api/states");
    let anonymous = rt.block_on(client.get(&url).send()).unwrap();
    assert_eq!(anonymous.status(), 401);
    let wrong = rt
        .block_on(client.get(&url).bearer_auth("not-the-token").send())
        .unwrap();
    assert_eq!(wrong.status(), 401);

    lar.terminate();
    assert!(!path.exists(), "api-token should be deleted on shutdown");
}
