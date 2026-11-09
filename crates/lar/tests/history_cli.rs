//! `lar history` against `lar_api::router` with `FakeHub` and `FakeHistory`, on a loopback port.

use std::process::{Command, Stdio};
use std::sync::Arc;

use jiff::Timestamp;
use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, router, serve};
use lar_core::MemoryKv;
use lar_history::testing::{FakeHistory, FakeQuery};
use lar_history::{PeriodState, Stat};
use serde_json::json;
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "test-token-abc123";

struct Env {
    dir: tempfile::TempDir,
    cancel: CancellationToken,
    history: Arc<FakeHistory>,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

fn reading(id: &str, state: &str, at: &str, unit: Option<&str>) -> PeriodState {
    let mut attributes = serde_json::Map::new();
    if let Some(u) = unit {
        attributes.insert("unit_of_measurement".into(), json!(u));
    }
    PeriodState {
        entity_id: id.into(),
        state: state.into(),
        attributes,
        last_changed: ts(at),
    }
}

async fn env() -> Env {
    let history = Arc::new(FakeHistory::new());
    let hub = Arc::new(FakeHub::new());
    hub.set_history(history.clone());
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
    Env {
        dir,
        cancel,
        history,
    }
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
            .env("TZ", "America/Los_Angeles")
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

fn period_query(env: &Env) -> lar_history::PeriodQuery {
    match env.history.queries().last() {
        Some(FakeQuery::Period(q)) => q.clone(),
        other => panic!("expected a period query, got {other:?}"),
    }
}

fn with<'a>(base: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
    base.iter().chain(extra).copied().collect()
}

#[tokio::test]
async fn since_span_asks_for_now_minus_that_span() {
    let env = env().await;
    let before = Timestamp::now();
    let out = lar(&env, &["history", "sensor.a", "--since", "2h"]).await;
    let after = Timestamp::now();
    assert_eq!(out.code, 1, "{}", out.stderr);
    let q = period_query(&env);
    assert_eq!(q.entity_ids, vec!["sensor.a".to_string()]);
    let two_h = jiff::SignedDuration::from_hours(2);
    let slack = jiff::SignedDuration::from_secs(1);
    assert!(q.start >= before - two_h - slack);
    assert!(q.start <= after - two_h + slack);
    assert!(q.end >= before - slack && q.end <= after + slack);
}

#[tokio::test]
async fn since_rfc3339_passes_through_including_an_offset() {
    let env = env().await;
    lar(
        &env,
        &["history", "sensor.a", "--since", "2026-11-08T00:00:00Z"],
    )
    .await;
    assert_eq!(period_query(&env).start, ts("2026-11-08T00:00:00Z"));
    let out = lar(
        &env,
        &[
            "history",
            "sensor.a",
            "--since",
            "2026-11-08T00:00:00+02:00",
            "--until",
            "2026-11-08T12:00:00Z",
        ],
    )
    .await;
    assert_eq!(out.code, 1, "{}", out.stderr);
    let q = period_query(&env);
    assert_eq!(q.start, ts("2026-11-07T22:00:00Z"));
    assert_eq!(q.end, ts("2026-11-08T12:00:00Z"));
}

#[tokio::test]
async fn bad_arguments_exit_1() {
    let env = env().await;
    let cases: [&[&str]; 4] = [
        &["--since", "5y"],
        &["--since", "yesterday"],
        &["--until", "noon"],
        &[
            "--since",
            "2026-11-08T00:00:00Z",
            "--until",
            "2026-11-07T00:00:00Z",
        ],
    ];
    for extra in cases {
        let all = with(&["history", "sensor.a"], extra);
        let out = lar(&env, &all).await;
        assert_eq!(out.code, 1, "{all:?}: {}", out.stderr);
        assert!(out.stderr.contains("--"), "{}", out.stderr);
    }
    assert!(env.history.queries().is_empty());
}

#[tokio::test]
async fn numeric_table_and_csv() {
    let env = env().await;
    env.history.set_period(vec![vec![
        reading("sensor.t", "21.5", "2026-11-08T18:00:00Z", Some("°C")),
        reading("sensor.t", "22", "2026-11-08T19:30:00Z", Some("°C")),
    ]]);
    let args = ["history", "sensor.t", "--since", "2026-11-08T00:00:00Z"];
    let out = lar(&env, &args).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.stdout,
        "2026-11-08 10:00:00  21.5 °C\n2026-11-08 11:30:00  22 °C\n"
    );
    let out = lar(&env, &with(&args, &["--csv"])).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.stdout,
        "time,state\n2026-11-08T18:00:00Z,21.5\n2026-11-08T19:30:00Z,22\n"
    );
}

#[tokio::test]
async fn text_table_and_csv_show_durations() {
    let env = env().await;
    env.history.set_period(vec![vec![
        reading("climate.o", "off", "2026-11-08T18:00:00Z", None),
        reading("climate.o", "heat", "2026-11-08T20:03:00Z", None),
        reading("climate.o", "off", "2026-11-08T20:08:00Z", None),
    ]]);
    let args = ["history", "climate.o", "--since", "2026-11-08T00:00:00Z"];
    let out = lar(&env, &args).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(
        out.stdout,
        "2026-11-08 10:00:00  off   for 2h 3m\n\
         2026-11-08 12:03:00  heat  for 5m\n\
         2026-11-08 12:08:00  off   still\n"
    );
    let out = lar(&env, &with(&args, &["--csv"])).await;
    assert_eq!(
        out.stdout,
        "time,state\n2026-11-08T18:00:00Z,off\n2026-11-08T20:03:00Z,heat\n2026-11-08T20:08:00Z,off\n"
    );
}

#[tokio::test]
async fn stats_print_four_columns() {
    let env = env().await;
    env.history.set_statistics(vec![(
        "sensor.t".into(),
        vec![
            Stat {
                start: ts("2026-11-08T18:00:00Z"),
                mean: 21.5,
                min: 20.0,
                max: 23.25,
                secs: 3600.0,
            },
            Stat {
                start: ts("2026-11-08T19:00:00Z"),
                mean: 22.0,
                min: 21.0,
                max: 24.0,
                secs: 3600.0,
            },
        ],
    )]);
    let args = [
        "history",
        "sensor.t",
        "--stats",
        "hour",
        "--since",
        "2026-11-08T00:00:00Z",
    ];
    let out = lar(&env, &args).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{}", out.stdout);
    assert!(lines[0].starts_with("2026-11-08 10:00:00"));
    // Date, time, mean, min and max.
    assert_eq!(lines[0].split_whitespace().count(), 5, "{}", lines[0]);
    assert!(
        lines[0].ends_with("21.50      20.00      23.25"),
        "{}",
        lines[0]
    );
    match env.history.queries().last() {
        Some(FakeQuery::Statistics(q)) => {
            assert_eq!(q.period, lar_history::Period::Hour);
            assert_eq!(q.start, ts("2026-11-08T00:00:00Z"));
        }
        other => panic!("{other:?}"),
    }
    let out = lar(&env, &with(&args, &["--csv"])).await;
    assert_eq!(
        out.stdout,
        "start,mean,min,max\n2026-11-08T18:00:00Z,21.50,20.00,23.25\n2026-11-08T19:00:00Z,22.00,21.00,24.00\n"
    );
}

#[tokio::test]
async fn no_rows_exit_1() {
    let env = env().await;
    let cases: [&[&str]; 2] = [&[], &["--stats", "5minute"]];
    for extra in cases {
        let out = lar(&env, &with(&["history", "sensor.t"], extra)).await;
        assert_eq!(out.code, 1);
        assert!(
            out.stderr.contains("no history for sensor.t in that range"),
            "{}",
            out.stderr
        );
    }
}

#[tokio::test]
async fn no_server_exits_2() {
    let env = env().await;
    env.cancel.cancel();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let out = lar(&env, &["history", "sensor.t"]).await;
    assert_eq!(out.code, 2, "{}", out.stderr);
}
