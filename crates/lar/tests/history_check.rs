//! `lar check` and `lar serve` with a `history:` section (Phase 3 plan, card WI).

use std::path::Path;
use std::process::{Command, Output};

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn config(history: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("lar.yaml"),
        format!(
            "time_zone: America/Los_Angeles\napi:\n  listen: 127.0.0.1:{}\n{history}",
            free_port()
        ),
    )
    .unwrap();
    dir
}

fn lar(args: &[&str], dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lar"))
        .args(args)
        .arg("--config")
        .arg(dir)
        .output()
        .unwrap()
}

#[test]
fn a_bad_glob_is_printed_with_the_path_and_fails() {
    let dir = config("history:\n  exclude:\n    - \"Sensor.*\"\n");
    let out = lar(&["check"], dir.path());
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    let path = dir.path().join("lar.yaml");
    assert!(text.contains(&path.display().to_string()), "{text}");
    assert!(text.contains("Sensor.*"), "{text}");
}

#[test]
fn a_valid_history_section_passes() {
    let dir = config(
        "history:\n  keep_raw: 90d\n  flush_interval: 10s\n  exclude:\n    - sensor.noisy_*\n  entities:\n    sensor.dyson_*:\n      min_interval: 1m\n      min_change: 0.5\n",
    );
    let out = lar(&["check"], dir.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn serve_creates_history_db_and_disabled_history_does_not() {
    let on = config("");
    let out = lar(&["serve", "--exit-when-ready"], on.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(on.path().join("history.db").exists());

    let off = config("history:\n  enabled: false\n");
    let out = lar(&["serve", "--exit-when-ready"], off.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!off.path().join("history.db").exists());
}

#[test]
fn an_unopenable_history_file_is_a_startup_error_naming_it() {
    let dir = config("history:\n  path: no-such-dir/history.db\n");
    let out = lar(&["serve", "--exit-when-ready"], dir.path());
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("history.db"), "{text}");
}
