//! `info`, `backup`, `keys` and `watch` against the fake stick on a pseudo-terminal (card CL).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;

use lar_zwave::HomeId;
use lar_zwave::security::{FixedRandom, NetworkKey, SecurityClass};
use lar_zwave::testing::SimNode;
use mock_zwave::{MockConfig, MockNode, MockStick};

const HOME: u32 = 0x0A1B_2C3D;

fn config(nvm: Vec<u8>) -> MockConfig {
    let node = |id, generic| MockNode {
        id,
        listening: generic != 0x07,
        generic,
        specific: 1,
        nif: vec![],
    };
    MockConfig {
        home_id: HOME,
        own_node: 1,
        library: "Z-Wave 7.21".into(),
        chip: (7, 0),
        nodes: vec![node(9, 0x07), node(12, 0x20)],
        nvm,
        supports_node_id_setup: true,
        supports_nvm_ext: true,
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zwave-cli-it-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs the binary on a blocking thread so the fake stick keeps running on the test's runtime.
async fn cli(port: &Path, args: &[&str]) -> Output {
    let mut full = vec!["--port".to_string(), port.display().to_string()];
    full.extend(args.iter().map(|a| a.to_string()));
    tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_zwave-cli"))
            .args(full)
            .output()
            .unwrap()
    })
    .await
    .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[tokio::test]
async fn info_shows_the_home_id_and_each_node() {
    let (_stick, port) = MockStick::spawn_pty(config(vec![])).unwrap();
    let out = cli(&port, &["info"]).await;
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{stdout}\n{}", text(&out.stderr));
    assert!(stdout.contains("0A1B2C3D"), "{stdout}");
    assert!(stdout.contains("Z-Wave 7.21"), "{stdout}");
    assert!(stdout.contains("node   9") && stdout.contains("notification sensor"));
    assert!(stdout.contains("node  12") && stdout.contains("binary sensor"));
}

#[tokio::test]
async fn backup_writes_the_image_with_mode_0600_and_will_not_overwrite() {
    let image: Vec<u8> = (0..700u32).map(|i| (i % 251) as u8).collect();
    let (_stick, port) = MockStick::spawn_pty(config(image.clone())).unwrap();
    let dir = temp_dir("backup");
    let file = dir.join("stick.nvm");
    let file_arg = file.display().to_string();

    let out = cli(&port, &["backup", &file_arg]).await;
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{stdout}\n{}", text(&out.stderr));
    assert_eq!(std::fs::read(&file).unwrap(), image);
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert!(
        stdout.contains("700 bytes") && stdout.contains("SHA-256"),
        "{stdout}"
    );
    let digest = ring::digest::digest(&ring::digest::SHA256, &image);
    let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    assert!(stdout.contains(&hex), "{stdout}");

    let again = cli(&port, &["backup", &file_arg]).await;
    assert!(!again.status.success());
    assert!(text(&again.stderr).contains("--force"));
    assert_eq!(std::fs::read(&file).unwrap(), image);

    let forced = cli(&port, &["backup", &file_arg, "--force"]).await;
    assert!(forced.status.success(), "{}", text(&forced.stderr));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keys_appends_three_lines_keeps_0600_and_refuses_a_second_run() {
    let dir = temp_dir("keys");
    let secrets = dir.join("secrets.yaml");
    std::fs::write(&secrets, "ntfy_token: \"abc\"\n").unwrap();
    std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_zwave-cli"))
            .args(["keys", "--secrets"])
            .arg(&secrets)
            .output()
            .unwrap()
    };
    let out = run();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let file = std::fs::read_to_string(&secrets).unwrap();
    let lines: Vec<&str> = file.lines().collect();
    assert_eq!(lines.len(), 4, "{file}");
    for (line, name) in lines[1..].iter().zip([
        "zwave_s2_access_control",
        "zwave_s2_authenticated",
        "zwave_s2_unauthenticated",
    ]) {
        assert!(line.starts_with(&format!("{name}: \"")), "{line}");
        let hex = line.split('"').nth(1).unwrap();
        assert!(NetworkKey::from_hex(hex).is_ok());
        // The key is in the file but never on screen.
        assert!(!text(&out.stdout).contains(hex) && !text(&out.stderr).contains(hex));
    }
    let mode = std::fs::metadata(&secrets).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    let second = run();
    assert!(!second.status.success());
    assert_eq!(std::fs::read_to_string(&secrets).unwrap(), file);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keys_creates_a_missing_file_with_mode_0600() {
    let dir = temp_dir("keys-new");
    let secrets = dir.join("secrets.yaml");
    let out = Command::new(env!("CARGO_BIN_EXE_zwave-cli"))
        .args(["keys", "--secrets"])
        .arg(&secrets)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let mode = std::fs::metadata(&secrets).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Starts `watch` for a few seconds, waits for the radio to come on, runs `during`, and
/// returns the output.
async fn watch(
    stick: &MockStick,
    port: &Path,
    extra: &[&str],
    during: impl AsyncFnOnce(),
) -> Output {
    let mut args = vec!["watch", "--for", "3s"];
    args.extend_from_slice(extra);
    let run = cli(port, &args);
    let drive = async {
        for _ in 0..100 {
            if stick.rf_on() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        during().await;
    };
    let (out, ()) = tokio::join!(run, drive);
    out
}

#[tokio::test]
async fn watch_prints_a_plain_battery_report_and_captures_it() {
    let (stick, port) = MockStick::spawn_pty(config(vec![])).unwrap();
    let dir = temp_dir("watch-plain");
    let capture = dir.join("capture.txt");
    let capture_arg = capture.display().to_string();
    let out = watch(&stick, &port, &["--capture", &capture_arg], async || {
        stick.inject(9, &SimNode::battery(80)).await;
    })
    .await;
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{stdout}\n{}", text(&out.stderr));
    assert!(stdout.contains("node   9 plain battery 80%"), "{stdout}");
    let captured = std::fs::read_to_string(&capture).unwrap();
    assert!(
        captured.contains(" event node   9 plain battery 80%"),
        "{captured}"
    );
    let frame = captured
        .lines()
        .find(|l| l.contains(" frame node=9 "))
        .unwrap_or_else(|| panic!("no frame line: {captured}"));
    assert!(
        frame.contains("cc=battery") && frame.ends_with("wire=800350"),
        "{frame}"
    );
    assert!(!frame.contains("plain="), "{frame}");
    // The time is RFC 3339 in UTC, and the home id is in the header.
    assert!(frame.split(' ').next().unwrap().ends_with('Z'), "{frame}");
    assert!(
        captured.starts_with("# zwave-cli watch capture, home 0A1B2C3D"),
        "{captured}"
    );
    let mode = std::fs::metadata(&capture).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn watch_with_secrets_decrypts_a_door_event() {
    let (stick, port) = MockStick::spawn_pty(config(vec![])).unwrap();
    let dir = temp_dir("watch-s2");
    let secrets = dir.join("secrets.yaml");
    let key_hex = "5a".repeat(16);
    std::fs::write(&secrets, format!("zwave_s2_authenticated: \"{key_hex}\"\n")).unwrap();
    let keys = lar_zwave::security::Keys {
        s2_authenticated: Some(NetworkKey::from_hex(&key_hex).unwrap()),
        ..Default::default()
    };
    let node = SimNode::new(
        9,
        1,
        HomeId(HOME),
        &keys,
        SecurityClass::S2Authenticated,
        Arc::new(FixedRandom::new(0x40)),
    );
    stick.set_responder(9, node.responder());
    let secrets_arg = secrets.display().to_string();
    let out = watch(&stick, &port, &["--secrets", &secrets_arg], async || {
        // With no SPAN yet this is a Nonce Get; the door event follows the Nonce Report.
        stick.inject(9, &node.secure(&SimNode::door_open())).await;
    })
    .await;
    let stdout = text(&out.stdout);
    assert!(out.status.success(), "{stdout}\n{}", text(&out.stderr));
    assert!(
        stdout.contains("node   9 s2_authenticated door_open"),
        "{stdout}"
    );
    assert!(!stdout.contains(&key_hex) && !text(&out.stderr).contains(&key_hex));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn capture_records_s2_frames_with_the_decrypted_door_notification() {
    let (stick, port) = MockStick::spawn_pty(config(vec![])).unwrap();
    let dir = temp_dir("capture-s2");
    let secrets = dir.join("secrets.yaml");
    let capture = dir.join("capture.txt");
    let key_hex = "5a".repeat(16);
    std::fs::write(&secrets, format!("zwave_s2_authenticated: \"{key_hex}\"\n")).unwrap();
    let keys = lar_zwave::security::Keys {
        s2_authenticated: Some(NetworkKey::from_hex(&key_hex).unwrap()),
        ..Default::default()
    };
    let node = SimNode::new(
        9,
        1,
        HomeId(HOME),
        &keys,
        SecurityClass::S2Authenticated,
        Arc::new(FixedRandom::new(0x40)),
    );
    stick.set_responder(9, node.responder());
    let secrets_arg = secrets.display().to_string();
    let capture_arg = capture.display().to_string();
    let args = ["--secrets", &secrets_arg, "--capture", &capture_arg];
    let out = watch(&stick, &port, &args, async || {
        stick.inject(9, &node.secure(&SimNode::door_open())).await;
    })
    .await;
    assert!(out.status.success(), "{}", text(&out.stderr));
    let captured = std::fs::read_to_string(&capture).unwrap();
    let door: String = SimNode::door_open()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let line = captured
        .lines()
        .find(|l| l.contains(" frame node=9 ") && l.contains(" plain="))
        .unwrap_or_else(|| panic!("no decrypted frame line: {captured}"));
    assert!(
        line.contains("cc=notification key=s2_authenticated"),
        "{line}"
    );
    assert!(line.ends_with(&format!(" plain={door}")), "{line}");
    assert!(line.contains(" wire=9f03"), "{line}");
    // The Nonce Get came first, and no key is anywhere in the file.
    assert!(
        captured.contains(" frame node=9 cc=security_2 wire=9f01"),
        "{captured}"
    );
    assert!(!captured.contains(&key_hex));
    // The parser reads the file back: the door notification comes out as plain bytes.
    let parsed: Vec<_> = captured
        .lines()
        .filter_map(lar_zwave::testing::parse_capture_line)
        .collect();
    assert!(parsed.contains(&(9, SimNode::door_open())), "{parsed:?}");
    let mode = std::fs::metadata(&capture).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_bad_secrets_file_never_echoes_the_value() {
    let (_stick, port) = MockStick::spawn_pty(config(vec![])).unwrap();
    let dir = temp_dir("bad-secrets");
    let secrets = dir.join("secrets.yaml");
    std::fs::write(&secrets, "zwave_s2_authenticated: \"TOPSECRETVALUE\"\n").unwrap();
    let out = cli(
        &port,
        &[
            "watch",
            "--for",
            "1s",
            "--secrets",
            &secrets.display().to_string(),
        ],
    )
    .await;
    assert!(!out.status.success());
    assert!(!text(&out.stderr).contains("TOPSECRETVALUE"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_busy_stick_says_so() {
    let (_stick, port) = MockStick::spawn_pty(config(vec![])).unwrap();
    // Hold the port the way another program would: open it exclusively.
    let holder = lar_zwave::serial::port::SerialPort::open(&port).unwrap();
    let out = cli(&port, &["info"]).await;
    drop(holder);
    assert!(!out.status.success());
    assert!(
        text(&out.stderr)
            .contains("the stick is busy (is the Lar service running with the zwave plugin?)"),
        "{}",
        text(&out.stderr)
    );
}
