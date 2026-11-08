//! The client commands against `lar_api::router` with `FakeHub`, on a real loopback port.
//!
//! The real binary runs as a child process (on a blocking thread, so the server keeps answering)
//! against a temporary config directory holding `lar.yaml` and `api-token`.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::Arc;

use lar_api::auth::Auth;
use lar_api::testing::FakeHub;
use lar_api::{ApiState, HubError, PluginInfo, router, serve};
use lar_core::MemoryKv;
use lar_plugin_api::{
    AutomationInfo, Health, RunOutcome, RunRecord, RunSummary, StepResult, StepTrace,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

const TOKEN: &str = "test-token-abc123";

struct Env {
    hub: Arc<FakeHub>,
    dir: tempfile::TempDir,
    cancel: CancellationToken,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// Starts the API and writes a config directory pointing at it.
async fn env_with(listen_host: &str, file_token: &str) -> Env {
    let hub = Arc::new(FakeHub::new());
    let auth = Auth::new(Arc::new(MemoryKv::default()), TOKEN.into());
    let app = router(ApiState {
        hub: hub.clone(),
        auth,
    });
    let cancel = CancellationToken::new();
    let server = serve("127.0.0.1:0".parse().unwrap(), app, cancel.clone())
        .await
        .unwrap();
    let port = server.local_addr.port();
    tokio::spawn(server.wait());
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("lar.yaml"),
        format!("api:\n  listen: {listen_host}:{port}\n"),
    )
    .unwrap();
    // Trailing newline: the client must trim it.
    std::fs::write(dir.path().join("api-token"), format!("{file_token}\n")).unwrap();
    Env { hub, dir, cancel }
}

async fn env() -> Env {
    env_with("127.0.0.1", TOKEN).await
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

async fn lar_with(
    args: Vec<String>,
    stdin: Option<&'static str>,
    envs: Vec<(String, String)>,
) -> Out {
    tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lar"));
        cmd.args(&args)
            .env_remove("LAR_CONFIG")
            .envs(envs)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        if let Some(text) = stdin {
            input.write_all(text.as_bytes()).unwrap();
        }
        drop(input);
        let out = child.wait_with_output().unwrap();
        Out {
            code: out.status.code().unwrap(),
            stdout: String::from_utf8(out.stdout).unwrap(),
            stderr: String::from_utf8(out.stderr).unwrap(),
        }
    })
    .await
    .unwrap()
}

/// `lar <args> --config <dir>`.
async fn lar(env: &Env, args: &[&str]) -> Out {
    let mut all: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    all.push("--config".into());
    all.push(env.dir.path().to_str().unwrap().into());
    lar_with(all, None, Vec::new()).await
}

fn ts(s: &str) -> jiff::Timestamp {
    s.parse().unwrap()
}

fn step(path: &str, kind: &str, ms: u64, result: StepResult, summary: &str) -> StepTrace {
    StepTrace {
        path: path.into(),
        kind: kind.into(),
        summary: summary.into(),
        started: ts("2026-01-02T03:04:05Z"),
        duration_ms: ms,
        result,
    }
}

fn record(outcome: RunOutcome, steps: Vec<StepTrace>) -> RunRecord {
    RunRecord {
        id: "midnight@1".into(),
        automation: "midnight".into(),
        alias: Some("Midnight tasks".into()),
        trigger: "manual".into(),
        scheduled: None,
        started: ts("2026-01-02T03:04:05Z"),
        finished: ts("2026-01-02T03:04:06Z"),
        outcome,
        steps,
    }
}

#[tokio::test]
async fn run_prints_header_trace_and_outcome() {
    let env = env().await;
    env.hub.script_run_automation(
        "midnight",
        Ok(record(
            RunOutcome::Ok,
            vec![
                step("actions/0", "call", 12, StepResult::Ok, "pushover.send"),
                step("actions/1", "delay", 3, StepResult::Skipped, "delay 5s"),
            ],
        )),
    );
    let out = lar(&env, &["run", "midnight"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let lines: Vec<&str> = out.stdout.lines().collect();
    assert!(lines[0].contains("midnight@1") && lines[0].contains("Midnight tasks"));
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("path  kind  duration  result  summary"))
    );
    assert!(
        lines.contains(&"actions/0  call  12ms  ok  pushover.send"),
        "{lines:?}"
    );
    assert!(
        lines.contains(&"actions/1  delay  3ms  skipped  delay 5s"),
        "{lines:?}"
    );
    assert_eq!(lines.last(), Some(&"outcome: ok"));
    assert_eq!(env.hub.run_requests(), vec!["midnight".to_owned()]);
}

#[tokio::test]
async fn run_exit_codes_follow_the_outcome() {
    let env = env().await;
    for (id, outcome, code) in [
        ("a", RunOutcome::Stopped("done".into()), 0),
        ("b", RunOutcome::ConditionsFalse, 0),
        ("c", RunOutcome::Failed("boom".into()), 1),
        ("d", RunOutcome::Missed("late".into()), 1),
        ("e", RunOutcome::Cancelled("restart".into()), 1),
    ] {
        env.hub
            .script_run_automation(id, Ok(record(outcome, Vec::new())));
        let out = lar(&env, &["run", id]).await;
        assert_eq!(out.code, code, "{id}: {}", out.stderr);
        assert!(
            out.stdout.contains("outcome:"),
            "{id}: the outcome is printed either way"
        );
    }
}

#[tokio::test]
async fn run_shows_failed_step_and_exits_1() {
    let env = env().await;
    env.hub.script_run_automation(
        "midnight",
        Ok(record(
            RunOutcome::Failed("step failed".into()),
            vec![step(
                "actions/0",
                "call",
                7,
                StepResult::Failed("503".into()),
                "lg.start",
            )],
        )),
    );
    let out = lar(&env, &["run", "midnight"]).await;
    assert_eq!(out.code, 1);
    assert!(
        out.stdout
            .contains("actions/0  call  7ms  failed: 503  lg.start"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("outcome: failed: step failed"));
}

#[tokio::test]
async fn run_unknown_automation_exits_1_with_the_message() {
    let env = env().await;
    env.hub.script_run_automation(
        "nope",
        Err(HubError::NotFound("no automation `nope`".into())),
    );
    let out = lar(&env, &["run", "nope"]).await;
    assert_eq!(out.code, 1);
    assert!(
        out.stderr.contains("no automation `nope`"),
        "{}",
        out.stderr
    );
}

#[tokio::test]
async fn call_sends_targets_and_data_and_prints_the_response() {
    let env = env().await;
    env.hub
        .script_call("light", "turn_on", Ok(json!({"answer": 42})));
    let out = lar(
        &env,
        &[
            "call",
            "light.turn_on",
            "--target",
            "light.a",
            "--target",
            "light.b",
            "--data",
            r#"{"brightness": 200}"#,
        ],
    )
    .await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let printed: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(printed["service_response"], json!({"answer": 42}));
    let calls = env.hub.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].domain.as_str(), calls[0].name.as_str()),
        ("light", "turn_on")
    );
    let targets: Vec<&str> = calls[0].target.iter().map(|t| t.as_str()).collect();
    assert_eq!(targets, ["light.a", "light.b"]);
    assert_eq!(calls[0].data, json!({"brightness": 200}));
}

#[tokio::test]
async fn call_with_one_target_and_no_data() {
    let env = env().await;
    let out = lar(&env, &["call", "switch.toggle", "--target", "switch.x"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let calls = env.hub.calls();
    assert_eq!(calls[0].target.len(), 1);
    assert_eq!(calls[0].target[0].as_str(), "switch.x");
}

#[tokio::test]
async fn call_failures_exit_1_and_bad_input_never_reaches_the_hub() {
    let env = env().await;
    env.hub.script_call(
        "x",
        "y",
        Err(HubError::BadRequest("unknown action x.y".into())),
    );
    let out = lar(&env, &["call", "x.y"]).await;
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("unknown action x.y"), "{}", out.stderr);

    env.hub
        .script_call("x", "z", Err(HubError::Failed("plugin exploded".into())));
    let out = lar(&env, &["call", "x.z"]).await;
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("plugin exploded"));

    let before = env.hub.calls().len();
    for args in [
        vec!["call", "nodot"],
        vec!["call", "a.b", "--data", "{not json"],
        vec!["call", "a.b", "--data", "[1]"],
    ] {
        let out = lar(&env, &args).await;
        assert_eq!(out.code, 1, "{args:?}: {}", out.stderr);
    }
    assert_eq!(env.hub.calls().len(), before);
}

#[tokio::test]
async fn status_lists_plugins_automations_and_entity_count() {
    let env = env().await;
    env.hub.set_plugins(vec![
        PluginInfo {
            domain: "pushover".into(),
            configured: true,
            health: Some(Health::Ok),
            entities: Vec::new(),
            actions: vec!["send".into()],
        },
        PluginInfo {
            domain: "lg_thinq".into(),
            configured: true,
            health: Some(Health::Down("auth expired".into())),
            entities: Vec::new(),
            actions: Vec::new(),
        },
        PluginInfo {
            domain: "ntfy".into(),
            configured: false,
            health: None,
            entities: Vec::new(),
            actions: Vec::new(),
        },
    ]);
    env.hub.set_automations(vec![
        AutomationInfo {
            id: "midnight".into(),
            alias: None,
            mode: "single".into(),
            next_fire: Some(ts("2026-01-03T08:00:00Z")),
            running: 0,
            last_run: Some(RunSummary {
                started: ts("2026-01-02T08:00:00Z"),
                finished: ts("2026-01-02T08:00:09Z"),
                outcome: RunOutcome::Ok,
            }),
        },
        AutomationInfo {
            id: "fresh".into(),
            alias: None,
            mode: "single".into(),
            next_fire: None,
            running: 0,
            last_run: None,
        },
    ]);
    let out = lar(&env, &["status"]).await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    let text = out.stdout;
    assert!(text.contains("pushover  ok"), "{text}");
    assert!(text.contains("lg_thinq  down: auth expired"), "{text}");
    assert!(text.contains("ntfy  not configured"), "{text}");
    assert!(
        text.contains("midnight  next 2026-01-03T08:00:00Z  last 2026-01-02T08:00:00Z ok"),
        "{text}"
    );
    assert!(text.contains("fresh  next none  last never"), "{text}");
    assert!(text.contains("Entities: 0"), "{text}");
}

#[tokio::test]
async fn password_reads_one_line_and_sets_it() {
    let env = env().await;
    let args = vec![
        "password".to_owned(),
        "--config".to_owned(),
        env.dir.path().to_str().unwrap().to_owned(),
    ];
    let out = lar_with(
        args.clone(),
        Some("correct horse battery\nignored\n"),
        Vec::new(),
    )
    .await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        !out.stdout.contains("correct horse"),
        "the password is not echoed back"
    );

    // Under 8 characters: the hub refuses and the command fails (1, not 2).
    let out = lar_with(args.clone(), Some("short\n"), Vec::new()).await;
    assert_eq!(out.code, 1, "{}", out.stderr);
    assert!(out.stderr.contains("HTTP 400"), "{}", out.stderr);

    let out = lar_with(args, Some(""), Vec::new()).await;
    assert_eq!(out.code, 1);
}

#[tokio::test]
async fn unreachable_hub_exits_2() {
    let env = env().await;
    // Drop the server, keeping the config that points at its port.
    env.cancel.cancel();
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    for args in [vec!["run", "x"], vec!["call", "a.b"], vec!["status"]] {
        let out = lar(&env, &args).await;
        assert_eq!(out.code, 2, "{args:?}: {}", out.stderr);
        assert!(out.stderr.contains("cannot reach Lar"), "{}", out.stderr);
    }
}

#[tokio::test]
async fn rejected_token_exits_2_and_never_prints_it() {
    let env = env_with("127.0.0.1", "wrong-token-zzz").await;
    for args in [vec!["run", "x"], vec!["call", "a.b"], vec!["status"]] {
        let out = lar(&env, &args).await;
        assert_eq!(out.code, 2, "{args:?}: {}", out.stderr);
        assert!(out.stderr.contains("token"), "{}", out.stderr);
        for text in [&out.stdout, &out.stderr] {
            assert!(
                !text.contains("wrong-token-zzz") && !text.contains(TOKEN),
                "{text}"
            );
        }
    }
}

#[tokio::test]
async fn config_comes_from_lar_config_and_wildcard_listen_means_loopback() {
    let env = env_with("0.0.0.0", TOKEN).await;
    let out = lar_with(
        vec!["status".into()],
        None,
        vec![("LAR_CONFIG".into(), env.dir.path().to_str().unwrap().into())],
    )
    .await;
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(out.stdout.contains("Entities: 0"));
}

#[tokio::test]
async fn missing_config_or_token_exits_1_with_a_hint() {
    let out = lar_with(vec!["status".into()], None, Vec::new()).await;
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("--config"), "{}", out.stderr);

    let env = env().await;
    std::fs::remove_file(env.dir.path().join("api-token")).unwrap();
    let out = lar(&env, &["status"]).await;
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("api-token"), "{}", out.stderr);
}
