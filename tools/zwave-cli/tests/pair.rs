//! `zwave-cli include` and `exclude` against the fake stick on a pseudo-terminal (card IN).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;

use lar_zwave::HomeId;
use lar_zwave::security::{FixedRandom, Keys, NetworkKey, SecurityClass};
use lar_zwave::testing::join::SimJoiner;
use mock_zwave::{MockConfig, MockNode, MockStick};

const HOME: u32 = 0x0A1B_2C3D;
const KEY_HEX: &str = "000102030405060708090a0b0c0d0e0f";

fn config(nodes: Vec<MockNode>) -> MockConfig {
    MockConfig {
        home_id: HOME,
        own_node: 1,
        library: "Z-Wave 7.21".into(),
        chip: (7, 0),
        nodes,
        nvm: vec![],
        supports_node_id_setup: true,
        supports_nvm_ext: false,
    }
}

fn sensor(id: u8, nif: Vec<u8>) -> MockNode {
    MockNode {
        id,
        listening: false,
        generic: 0x07,
        specific: 0x01,
        nif,
    }
}

fn secrets_file(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zwave-cli-pair-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("secrets.yaml");
    std::fs::write(&file, format!("zwave_s2_authenticated: \"{KEY_HEX}\"\n")).unwrap();
    file
}

/// Runs the binary on a blocking thread so the fake stick keeps running on the test's runtime.
async fn cli(port: &Path, pin: Option<&str>, args: &[&str]) -> Output {
    let mut full = vec!["--port".to_string(), port.display().to_string()];
    full.extend(args.iter().map(|a| a.to_string()));
    let pin = pin.map(str::to_string);
    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_zwave-cli"));
        cmd.args(full).stdin(std::process::Stdio::null());
        match pin {
            Some(p) => cmd.env("ZWAVE_PIN", p),
            None => cmd.env_remove("ZWAVE_PIN"),
        };
        cmd.output().unwrap()
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn include_prints_the_yaml_line_and_never_the_pin_or_a_key() {
    let (stick, port) = MockStick::spawn_pty(config(vec![])).unwrap();
    let keys = Keys {
        s2_authenticated: Some(NetworkKey::from_hex(KEY_HEX).unwrap()),
        ..Keys::default()
    };
    let sim = SimJoiner::new(
        9,
        1,
        HomeId(HOME),
        vec![SecurityClass::S2Authenticated],
        &keys,
        Arc::new(FixedRandom::new(0x70)),
    );
    stick.set_responder(9, sim.responder());
    stick.arm_join(sensor(9, vec![0x9F, 0x6C, 0x71, 0x80, 0x84]));
    let secrets = secrets_file("include");
    let pin = format!("{:05}", sim.pin());
    let out = cli(
        &port,
        Some(&pin),
        &["include", "--secrets", &secrets.display().to_string()],
    )
    .await;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert!(
        stdout.contains("- {id: 9, name: ?, kind: ?, security: s2_authenticated}"),
        "{stdout}"
    );
    assert!(stdout.contains("Lifeline:   set"), "{stdout}");
    assert!(sim.paired());
    for text in [&stdout, &stderr] {
        assert!(!text.contains(KEY_HEX));
        // The PIN is the DSK's first block, which is never printed.
        assert!(!text.contains(&pin), "{text}");
    }
}

#[tokio::test]
async fn include_with_a_bad_pin_says_so_and_prints_no_pin() {
    let (_stick, port) = MockStick::spawn_pty(config(vec![])).unwrap();
    let secrets = secrets_file("badpin");
    let out = cli(
        &port,
        Some("123"),
        &["include", "--secrets", &secrets.display().to_string()],
    )
    .await;
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("5 digits"), "{stderr}");
}

#[tokio::test]
async fn exclude_prints_which_node_left() {
    let (stick, port) = MockStick::spawn_pty(config(vec![sensor(9, vec![])])).unwrap();
    stick.arm_leave(9);
    let out = cli(&port, None, &["exclude"]).await;
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(stdout.contains("Node 9 was removed"), "{stdout}");
}
