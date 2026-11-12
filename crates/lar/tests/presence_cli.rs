//! `lar presence` against `lar_api::router` with `FakeHub`, on a real loopback port.

use std::process::{Command, Stdio};
use std::sync::Arc;

use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, HubError, router, serve};
use lar_core::MemoryKv;
use lar_plugin_api::{EntityId, State};
use serde_json::{Value, json};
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

fn state(id: &str, value: &str, attrs: Value) -> Arc<State> {
    let when: jiff::Timestamp = "2026-01-02T03:04:05Z".parse().unwrap();
    Arc::new(State {
        entity_id: EntityId::new(id).unwrap(),
        state: value.into(),
        attributes: attrs.as_object().unwrap().clone(),
        last_changed: when,
        last_updated: when,
    })
}

fn people() -> Vec<Arc<State>> {
    vec![
        state(
            "device_tracker.jim",
            "home",
            json!({"friendly_name": "Jim", "deco": "Living room", "connection": "5 GHz"}),
        ),
        state(
            "device_tracker.stacy",
            "not_home",
            json!({"friendly_name": "Stacy", "away_since": "2026-01-02T03:00:00Z"}),
        ),
        state(
            "device_tracker.halmi",
            "unknown",
            json!({"friendly_name": "Halmi"}),
        ),
        state(
            "binary_sensor.adult_home",
            "on",
            json!({"friendly_name": "Adult home"}),
        ),
        state("sensor.office_temperature", "21.5", json!({})),
    ]
}

fn clients_answer() -> Value {
    json!({
        "updated": "2026-01-02T03:04:00Z",
        "units": [{"mac": "aa:aa:aa:aa:aa:aa", "name": "Living room", "main": true}],
        "clients": [
            {"mac": "aa:bb:cc:dd:ee:02", "name": "Old laptop", "ip": "192.168.68.31",
             "unit": "Living room", "connection": "2.4 GHz", "interface": "main",
             "online": false, "person": null},
            {"mac": "aa:bb:cc:dd:ee:01", "name": "Jim's iPhone", "ip": "192.168.68.20",
             "unit": "Living room", "connection": "5 GHz", "interface": "main",
             "online": true, "person": "Jim"},
        ],
    })
}

/// Starts the API with the given states and writes a config directory pointing at it.
async fn env_with(states: Vec<Arc<State>>, clients: Option<Result<Value, HubError>>) -> Env {
    let hub = Arc::new(FakeHub::new());
    hub.set_states(states);
    if let Some(answer) = clients {
        hub.script_call("deco", "clients", answer);
    }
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

async fn env() -> Env {
    env_with(people(), Some(Ok(clients_answer()))).await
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
async fn plain_output_lists_people_and_adult_home() {
    let env = env().await;
    let out = lar(&env, &["presence"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(lines.len(), 4, "{}", out.stdout);
    assert_eq!(lines[0], "Halmi   unknown");
    assert_eq!(lines[1], "Jim     home      Living room · 5 GHz");
    // The time is in the machine's zone, so only the shape is fixed here.
    assert!(
        lines[2].starts_with("Stacy   away      since "),
        "{}",
        lines[2]
    );
    assert_eq!(lines[3], "Adult home: yes");
    assert!(!out.stdout.contains("Old laptop"));
}

#[tokio::test]
async fn clients_flag_adds_the_device_table() {
    let env = env().await;
    let out = lar(&env, &["presence", "--clients"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.contains("Adult home: yes"));
    let table = out.stdout.split("\n\n").nth(1).expect("a table");
    let lines: Vec<&str> = table.lines().collect();
    assert_eq!(lines.len(), 3, "{table}");
    let words = |l: &str| l.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(words(lines[0]), "DECO NAME IP MAC CONNECTION PERSON");
    // Sorted by name: the iPhone before the laptop; the offline one is marked.
    assert_eq!(
        words(lines[1]),
        "Living room Jim's iPhone 192.168.68.20 aa:bb:cc:dd:ee:01 5 GHz Jim"
    );
    assert_eq!(
        words(lines[2]),
        "Living room Old laptop (offline) 192.168.68.31 aa:bb:cc:dd:ee:02 2.4 GHz"
    );
    // The columns line up.
    assert_eq!(lines[0].find("NAME"), lines[1].find("Jim's"));
    assert_eq!(lines[0].find("IP"), lines[2].find("192."));
}

#[tokio::test]
async fn json_output_parses() {
    let env = env().await;
    let out = lar(&env, &["presence", "--json", "--clients"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let v: Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(v["adult_home"], json!(true));
    let names: Vec<&str> = v["people"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Halmi", "Jim", "Stacy"]);
    assert_eq!(v["people"][1]["state"], "home");
    assert_eq!(v["clients"].as_array().unwrap().len(), 2);

    let out = lar(&env, &["presence", "--json"]).await;
    let v: Value = serde_json::from_str(&out.stdout).unwrap();
    assert!(v["clients"].is_null());
}

#[tokio::test]
async fn no_trackers_says_so_and_exits_0() {
    let env = env_with(vec![state("sensor.x", "1", json!({}))], None).await;
    let out = lar(&env, &["presence"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.stdout,
        "No one is tracked. Add people to plugins/deco.yaml; `lar presence --clients` lists the devices.\n"
    );
}

#[tokio::test]
async fn a_failing_deco_clients_call_still_prints_the_people() {
    let env = env_with(
        people(),
        Some(Err(HubError::Failed("the Deco is not answering".into()))),
    )
    .await;
    let out = lar(&env, &["presence", "--clients"]).await;
    assert_eq!(out.code, 1);
    assert!(out.stdout.contains("Jim     home"), "{}", out.stdout);
    assert!(
        out.stderr.contains("the Deco is not answering"),
        "{}",
        out.stderr
    );
}

#[tokio::test]
async fn no_server_exits_2() {
    let env = env().await;
    env.cancel.cancel();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let out = lar(&env, &["presence"]).await;
    assert_eq!(out.code, 2, "{}", out.stderr);
}
