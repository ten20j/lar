//! `lar states` against `lar_api::router` with `FakeHub`, on a real loopback port.

use std::process::{Command, Stdio};
use std::sync::Arc;

use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, router, serve};
use lar_core::MemoryKv;
use lar_plugin_api::{EntityId, State};
use serde_json::json;
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "test-token-abc123";

struct Env {
    dir: tempfile::TempDir,
    cancel: CancellationToken,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn state(id: &str, value: &str, attrs: serde_json::Value) -> Arc<State> {
    let when: jiff::Timestamp = "2026-01-02T03:04:05Z".parse().unwrap();
    Arc::new(State {
        entity_id: EntityId::new(id).unwrap(),
        state: value.into(),
        attributes: attrs.as_object().unwrap().clone(),
        last_changed: when,
        last_updated: when,
    })
}

/// Starts the API with the test entities and writes a config directory pointing at it.
async fn env() -> Env {
    let hub = Arc::new(FakeHub::new());
    hub.set_states(vec![
        state("sensor.office_temperature", "21.5", json!({"unit": "C"})),
        state("climate.office", "heat", json!({"target": 22})),
        state(
            "sensor.backoffice",
            "on",
            json!({"marker": "backoffice-attr"}),
        ),
    ]);
    let auth = Auth::new(Arc::new(MemoryKv::default()), TOKEN.into());
    let app = router(ApiState { hub, auth });
    let cancel = CancellationToken::new();
    let server = serve("127.0.0.1:0".parse().unwrap(), app, cancel.clone())
        .await
        .unwrap();
    let port = server.local_addr.port();
    tokio::spawn(server.wait());
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("lar.yaml"),
        format!("api:\n  listen: 127.0.0.1:{port}\n"),
    )
    .unwrap();
    std::fs::write(dir.path().join("api-token"), format!("{TOKEN}\n")).unwrap();
    Env { dir, cancel }
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

async fn lar(env: &Env, args: &[&str]) -> Out {
    let mut all: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    all.push("--config".into());
    all.push(env.dir.path().to_str().unwrap().into());
    tokio::task::spawn_blocking(move || {
        let out = Command::new(env!("CARGO_BIN_EXE_lar"))
            .args(&all)
            .env_remove("LAR_CONFIG")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        Out {
            code: out.status.code().unwrap(),
            stdout: String::from_utf8(out.stdout).unwrap(),
            stderr: String::from_utf8(out.stderr).unwrap(),
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn object_id_prefix_matches_across_domains() {
    let env = env().await;
    let out = lar(&env, &["states", "office"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.contains("climate.office"));
    assert!(out.stdout.contains("sensor.office_temperature"));
    assert!(!out.stdout.contains("backoffice"));
    // Two matches, no --attributes: no attribute lines.
    assert!(!out.stdout.contains("target"));
    // Sorted by id.
    let climate = out.stdout.find("climate.office").unwrap();
    let sensor = out.stdout.find("sensor.office_temperature").unwrap();
    assert!(climate < sensor);
}

#[tokio::test]
async fn entity_id_prefix_matches_one() {
    let env = env().await;
    let out = lar(&env, &["states", "climate.of"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.contains("climate.office"));
    assert!(!out.stdout.contains("sensor"));
}

#[tokio::test]
async fn a_single_match_prints_its_attributes() {
    let env = env().await;
    let out = lar(&env, &["states", "climate.of"]).await;
    assert!(out.stdout.contains("\"target\": 22"), "{}", out.stdout);
}

#[tokio::test]
async fn attributes_flag_prints_them_for_every_match() {
    let env = env().await;
    let out = lar(&env, &["states", "office", "--attributes"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.contains("\"target\": 22"));
    assert!(out.stdout.contains("\"unit\": \"C\""));
}

#[tokio::test]
async fn no_prefix_lists_everything() {
    let env = env().await;
    let out = lar(&env, &["states"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout.lines().count(), 3, "{}", out.stdout);
}

#[tokio::test]
async fn no_match_exits_1() {
    let env = env().await;
    let out = lar(&env, &["states", "nothing"]).await;
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("no entity matches nothing"));
}

#[tokio::test]
async fn no_server_exits_2() {
    let env = env().await;
    env.cancel.cancel();
    // Let the listener close.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let out = lar(&env, &["states"]).await;
    assert_eq!(out.code, 2, "{}", out.stderr);
}
