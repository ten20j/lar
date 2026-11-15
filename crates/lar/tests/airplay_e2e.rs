//! AirPlay through the real binary (Phase 6 card E): three `mock-airplay` speakers (in-process,
//! on loopback), `mock-ntfy`, and the shipped siren scripts and self-test automation. Real time.
//!
//! No real speaker is involved and nothing makes a sound (D93).

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mock_airplay::{Fault, MockConfig, MockEvent, MockReceiver};
use serde_json::Value;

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

/// `lar call <action> [--target …] [--data JSON]`, asserting success.
fn call(dir: &Path, action: &str, targets: &[&str], data: Option<&str>) -> String {
    let mut args = vec!["call", action];
    for t in targets {
        args.push("--target");
        args.push(t);
    }
    if let Some(d) = data {
        args.push("--data");
        args.push(d);
    }
    let (code, stdout, stderr) = lar_cli(dir, &args);
    assert_eq!(code, Some(0), "lar call {action}: {stdout}{stderr}");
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

/// The `airplay` line of `lar status`.
fn airplay_status(dir: &Path) -> String {
    let (_, stdout, _) = lar_cli(dir, &["status"]);
    stdout
        .lines()
        .find(|l| l.trim_start().starts_with("airplay"))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn airplay_ok(dir: &Path) -> bool {
    let line = airplay_status(dir);
    line.contains("ok") && !line.contains("degraded") && !line.contains("down")
}

fn count(mock: &MockReceiver, pred: impl Fn(&MockEvent) -> bool) -> usize {
    mock.events().iter().filter(|e| pred(e)).count()
}

fn audio(mock: &MockReceiver) -> usize {
    count(mock, |e| matches!(e, MockEvent::Audio { .. }))
}

fn teardowns(mock: &MockReceiver) -> usize {
    count(mock, |e| matches!(e, MockEvent::Teardown))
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

fn mock_config(name: &str, faults: Vec<Fault>) -> MockConfig {
    MockConfig {
        name: name.into(),
        model: "AudioAccessory5,1".into(),
        initial_volume_db: -20.0,
        faults,
    }
}

/// Keeps the lines of a shipped file that don't mention the speakers this test doesn't run.
fn without_speaker(text: &str, entity: &str) -> String {
    assert!(text.contains(entity), "the shipped file lost {entity}");
    text.lines()
        .filter(|l| !l.contains(entity))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn speakers_through_the_real_binary() {
    let begin = Instant::now();
    lar_core::http::install_crypto_provider();
    let rt = runtime();
    let ntfy = rt
        .block_on(mock_ntfy::MockNtfy::start_local(Duration::from_secs(1)))
        .unwrap();
    // Kitchen and Master behave. Master Bath drops its first session after 50 packets (D86).
    let kitchen = rt
        .block_on(MockReceiver::start(mock_config("Kitchen", vec![])))
        .unwrap();
    let master = rt
        .block_on(MockReceiver::start(mock_config("Master", vec![])))
        .unwrap();
    let bath = rt
        .block_on(MockReceiver::start(mock_config(
            "Master Bath",
            vec![Fault::DropAfterPackets(50)],
        )))
        .unwrap();

    let api_port = free_port();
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
        &d.join("plugins/ntfy.yaml"),
        &format!(
            "server: {}\ntopic: lar-e2e-airplay\nsubscribe: false\n",
            ntfy.url()
        ),
    );
    write(
        &d.join("plugins/airplay.yaml"),
        &format!(
            "speakers:\n  - {{name: Kitchen, host: \"{}\"}}\n  - {{name: Master, host: \"{}\"}}\n  \
             - {{name: Master Bath, host: \"{}\"}}\nrediscover_mins: 0\n",
            kitchen.addr(),
            master.addr(),
            bath.addr()
        ),
    );
    // The shipped scripts and automation, without the Living Room speaker and with a WAV the
    // test makes itself.
    let siren =
        std::fs::read_to_string(repo("dev/live-config/scripts/homepod_siren.yaml")).unwrap();
    assert!(siren.contains("intruder.wav"), "{siren}");
    write(
        &d.join("scripts/homepod_siren.yaml"),
        &without_speaker(&siren, "media_player.living_room").replace("intruder.wav", "siren.wav"),
    );
    let stop =
        std::fs::read_to_string(repo("dev/live-config/scripts/homepod_siren_stop.yaml")).unwrap();
    write(
        &d.join("scripts/homepod_siren_stop.yaml"),
        &without_speaker(&stop, "media_player.living_room"),
    );
    std::fs::create_dir_all(d.join("automations")).unwrap();
    std::fs::copy(
        repo("dev/live-config/automations/airplay_self_test.yaml"),
        d.join("automations/airplay_self_test.yaml"),
    )
    .unwrap();
    std::fs::create_dir_all(d.join("media")).unwrap();
    std::fs::write(d.join("media/siren.wav"), wav(5)).unwrap();

    // 1. The real binary starts; the plugin is ok; three idle media players.
    let lar = Lar::start(d);
    lar.wait_ready();
    let api = Api::new(d, api_port);
    wait_until("the airplay plugin to be ok", 5, || airplay_ok(d));
    for id in [
        "media_player.kitchen",
        "media_player.master",
        "media_player.master_bath",
    ] {
        wait_until(&format!("{id} to be idle"), 5, || {
            api.state(id).as_deref() == Some("idle")
        });
    }

    // 2. Play a tone on two speakers: audio within 3 s, both `playing`.
    let two = ["media_player.kitchen", "media_player.master"];
    call(
        d,
        "media_player.play_media",
        &two,
        Some(r#"{"media_content_id":"builtin:tone","volume":0.2,"repeat":"forever"}"#),
    );
    wait_until("audio on Kitchen and Master", 3, || {
        audio(&kitchen) > 0 && audio(&master) > 0
    });
    for id in two {
        wait_until(&format!("{id} to be playing"), 3, || {
            api.state(id).as_deref() == Some("playing")
        });
    }
    assert_eq!(audio(&bath), 0, "Master Bath was not a target");

    // 3. Stop: both mocks see TEARDOWN within 2 s, both entities go back to idle.
    call(d, "media_player.media_stop", &two, None);
    wait_until("teardown on both", 2, || {
        teardowns(&kitchen) == 1 && teardowns(&master) == 1
    });
    for id in two {
        wait_until(&format!("{id} to be idle"), 3, || {
            api.state(id).as_deref() == Some("idle")
        });
    }

    // 4. The siren script loops a 5 s clip on all three. Master Bath's first session drops
    // after 50 packets; Lar reconnects and plays on (D86). The stop script ends everything.
    call(d, "script.homepod_siren", &[], None);
    wait_until("audio on all three", 3, || {
        audio(&kitchen) > 0 && audio(&master) > 0 && audio(&bath) > 0
    });
    wait_until("Master Bath to drop its first session", 5, || {
        count(&bath, |e| matches!(e, MockEvent::Dropped)) == 1
    });
    let before = audio(&bath);
    wait_until("Master Bath to reconnect and play on", 10, || {
        count(&bath, |e| matches!(e, MockEvent::Setup1 { .. })) >= 2 && audio(&bath) > before + 50
    });
    call(d, "script.homepod_siren_stop", &[], None);
    wait_until("teardown on all three", 3, || {
        teardowns(&kitchen) == 2 && teardowns(&master) == 2 && teardowns(&bath) >= 1
    });
    for id in [
        "media_player.kitchen",
        "media_player.master",
        "media_player.master_bath",
    ] {
        wait_until(&format!("{id} to be idle"), 3, || {
            api.state(id).as_deref() == Some("idle")
        });
    }

    // 5. With every speaker up, the self-test automation sends nothing. With Master Bath down,
    // it pushes a priority 4 message that names the speaker.
    let (code, stdout, stderr) = lar_cli(d, &["run", "airplay_self_test"]);
    assert_eq!(code, Some(0), "run self-test: {stdout}{stderr}");
    assert!(ntfy.publishes().is_empty(), "{:?}", ntfy.publishes());
    rt.block_on(bath.close());
    let (code, stdout, stderr) = lar_cli(d, &["run", "airplay_self_test"]);
    assert_eq!(code, Some(0), "run self-test: {stdout}{stderr}");
    wait_until("the self-test push", 3, || !ntfy.publishes().is_empty());
    let sent = ntfy.publishes();
    assert_eq!(sent.len(), 1, "{sent:#?}");
    assert_eq!(sent[0]["priority"], 4, "{sent:#?}");
    assert!(
        sent[0].to_string().contains("media_player.master_bath"),
        "{sent:#?}"
    );
    assert!(
        !sent[0].to_string().contains("media_player.kitchen"),
        "{sent:#?}"
    );

    // 6. SIGTERM while playing: both speakers get TEARDOWN, and Lar exits 0 within 5 s.
    call(d, "script.homepod_siren", &[], None);
    wait_until("the siren on Kitchen and Master", 3, || {
        api.state("media_player.kitchen").as_deref() == Some("playing")
            && api.state("media_player.master").as_deref() == Some("playing")
    });
    lar.terminate();
    assert_eq!(teardowns(&kitchen), 3, "{:?}", kitchen.events());
    assert_eq!(teardowns(&master), 3, "{:?}", master.events());

    rt.block_on(async {
        kitchen.close().await;
        master.close().await;
    });
    assert!(
        begin.elapsed() < Duration::from_secs(60),
        "e2e took {:?}",
        begin.elapsed()
    );
}

/// The shipped live config parses with the airplay plugin and both scripts.
#[test]
fn live_airplay_files_pass_lar_check() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(&d.join("lar.yaml"), "time_zone: America/Los_Angeles\n");
    write(
        &d.join("plugins/ntfy.yaml"),
        "server: http://127.0.0.1:1\ntopic: lar-check\nsubscribe: false\n",
    );
    for rel in [
        "plugins/airplay.yaml",
        "scripts/homepod_siren.yaml",
        "scripts/homepod_siren_stop.yaml",
        "automations/airplay_self_test.yaml",
    ] {
        let to = d.join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(repo("dev/live-config").join(rel), to).unwrap();
    }
    let (code, stdout, stderr) = lar_cli(d, &["check"]);
    assert_eq!(code, Some(0), "lar check: {stdout}{stderr}");
}

/// Only the alarm's siren automation starts the siren (D92, widened by Phase 7's D108).
#[test]
fn only_the_alarm_triggers_the_siren() {
    for entry in std::fs::read_dir(repo("dev/live-config/automations")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        // `homepod_siren_stop` silences it, so it doesn't count as starting the siren.
        let starts = text
            .replace("homepod_siren_stop", "")
            .contains("homepod_siren");
        assert!(
            !text.contains("media_player.play_media") && (!starts || name == "alarm_siren.yaml"),
            "{} starts the siren",
            path.display()
        );
    }
}
