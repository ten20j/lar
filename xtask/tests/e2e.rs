//! End-to-end: run the real `xtask` binary against the stub `lar`, with results in a temp dir.

use std::process::Command;

fn xtask(results: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .env("XTASK_RESULTS_DIR", results)
        .output()
        .expect("run xtask")
}

fn only_json(dir: &std::path::Path, kind: &str) -> serde_json::Value {
    let files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(&format!("-{kind}.json")))
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    serde_json::from_str(&std::fs::read_to_string(&files[0]).unwrap()).unwrap()
}

#[test]
fn idle_against_the_stub() {
    let dir = tempfile::tempdir().unwrap();
    let out = xtask(
        dir.path(),
        &[
            "idle",
            "--config",
            ".",
            "--duration",
            "5s",
            "--warmup",
            "1s",
            "--interval",
            "1s",
            "--profile",
            "dev",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = only_json(dir.path(), "idle");
    assert_eq!(v["kind"], "idle");
    assert_eq!(v["build"]["profile"], "dev");
    assert!(v["idle"]["rss_bytes"]["p50"].as_u64().unwrap() > 0);
    assert!(v["idle"]["threads"].as_u64().unwrap() >= 1 || cfg!(target_os = "macos"));
    assert!(v["idle"]["shutdown_ms"].as_u64().unwrap() < 5000);
    assert!(String::from_utf8_lossy(&out.stdout).contains("| rss p50"));
}

#[test]
fn startup_against_the_stub() {
    let dir = tempfile::tempdir().unwrap();
    let out = xtask(
        dir.path(),
        &[
            "startup",
            "--config",
            ".",
            "--runs",
            "3",
            "--profile",
            "dev",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = only_json(dir.path(), "startup");
    assert_eq!(v["startup"]["runs"], 3);
    assert!(v["startup"]["wall_ms_p50"].as_f64().unwrap() > 0.0);
}
