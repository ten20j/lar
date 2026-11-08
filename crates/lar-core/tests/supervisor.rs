//! Tests for the action registry, plugin backend and supervisor (card A2).

mod support;

use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use lar_core::supervisor::{INITIAL_BACKOFF, SETUP_TIMEOUT, SHUTDOWN_GRACE};
use lar_core::{
    ActionDispatcher, ActionRegistry, Bus, DispatchError, FakeClock, MemoryKv, StateMachine,
    StateReader, Supervisor, SupervisorDeps,
};
use lar_plugin_api::testing::test_http_client;
use lar_plugin_api::{
    ActionCall, EntityId, Event, Health, Integration, PluginConfig, PluginError, UNAVAILABLE,
    UNKNOWN,
};
use support::{RunStep, SetupStep, TestPlugin};
use tokio::time::{Instant, sleep};
use tokio_util::sync::CancellationToken;

struct Env {
    states: Arc<StateMachine>,
    bus: Bus,
    cancel: CancellationToken,
}

fn deps() -> (SupervisorDeps, Env) {
    let bus = Bus::new();
    let clock = FakeClock::new("2026-11-07T20:00:00Z".parse::<Timestamp>().unwrap());
    let states = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
    let cancel = CancellationToken::new();
    let deps = SupervisorDeps {
        states: states.clone(),
        bus: bus.clone(),
        clock,
        http: test_http_client(),
        cancel: cancel.clone(),
        kv: Arc::new(MemoryKv::default()),
    };
    (
        deps,
        Env {
            states,
            bus,
            cancel,
        },
    )
}

async fn start(
    plugins: Vec<(Box<dyn Integration>, PluginConfig)>,
) -> (Arc<Supervisor>, Arc<ActionRegistry>, Env) {
    let (deps, env) = deps();
    let (sup, reg) = Supervisor::start(plugins, deps).await;
    (sup, reg, env)
}

fn id(s: &str) -> EntityId {
    EntityId::new(s).unwrap()
}

fn call(domain: &str, name: &str) -> ActionCall {
    ActionCall {
        domain: domain.into(),
        name: name.into(),
        target: vec![],
        data: serde_json::json!({ "x": 1 }),
    }
}

fn state_of(env: &Env, e: &str) -> String {
    env.states.get(e).unwrap().state.clone()
}

#[tokio::test(start_paused = true)]
async fn panicking_run_is_restarted_with_growing_delays() {
    let (p, probe) = TestPlugin::new("a");
    let p = p
        .entity("sensor.a")
        .run_script(&[RunStep::Panic, RunStep::Panic, RunStep::Panic]);
    let (sup, _reg, env) = start(vec![p.boxed()]).await;
    assert_eq!(state_of(&env, "sensor.a"), UNKNOWN);

    sleep(Duration::from_millis(500)).await;
    assert_eq!(state_of(&env, "sensor.a"), UNAVAILABLE);
    assert!(matches!(sup.health()[0].1, Health::Down(_)));

    sleep(Duration::from_secs(8)).await;
    let starts = probe.run_starts();
    assert_eq!(starts.len(), 4);
    assert_eq!(starts[1] - starts[0], Duration::from_secs(1));
    assert_eq!(starts[2] - starts[1], Duration::from_secs(2));
    assert_eq!(starts[3] - starts[2], Duration::from_secs(4));
    // The fourth run is healthy.
    assert_eq!(sup.health()[0].1, Health::Ok);
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn backoff_resets_after_a_healthy_stretch() {
    let (p, probe) = TestPlugin::new("a");
    let p = p.run_script(&[
        RunStep::Panic,
        RunStep::Panic,
        RunStep::HealthyThenErr(Duration::from_secs(660)),
        RunStep::Err,
    ]);
    let (sup, _reg, _env) = start(vec![p.boxed()]).await;
    sleep(Duration::from_secs(800)).await;
    let starts = probe.run_starts();
    assert_eq!(starts.len(), 5);
    // After 11 healthy minutes the wait is back to the initial 1 s, not 4 s.
    assert_eq!(
        starts[3] - (starts[2] + Duration::from_secs(660)),
        INITIAL_BACKOFF
    );
    // And the next failure waits 2 s, as the doubling restarts.
    assert_eq!(starts[4] - starts[3], Duration::from_secs(2));
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn failing_setup_is_retried() {
    let (p, probe) = TestPlugin::new("a");
    let p = p
        .entity("sensor.a")
        .action("light", "echo")
        .setup_script(&[SetupStep::Fail, SetupStep::Fail]);
    let (sup, reg, env) = start(vec![p.boxed()]).await;
    assert_eq!(probe.setups(), 1);
    assert!(matches!(sup.health()[0].1, Health::Down(_)));
    assert!(matches!(
        reg.call(call("light", "echo")).await,
        Err(DispatchError::UnknownAction(_))
    ));
    assert!(env.states.get("sensor.a").is_none());

    sleep(Duration::from_millis(1500)).await;
    assert_eq!(probe.setups(), 2);
    sleep(Duration::from_secs(2)).await;
    assert_eq!(probe.setups(), 3);
    assert_eq!(sup.health()[0].1, Health::Ok);
    assert_eq!(state_of(&env, "sensor.a"), UNKNOWN);
    assert_eq!(probe.run_starts().len(), 1);
    reg.call(call("light", "echo")).await.unwrap();
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn hanging_setup_times_out_then_retries() {
    let (p, probe) = TestPlugin::new("a");
    let p = p.setup_script(&[SetupStep::Hang]);
    let t0 = Instant::now();
    let (sup, _reg, _env) = start(vec![p.boxed()]).await;
    assert_eq!(t0.elapsed(), SETUP_TIMEOUT);
    assert_eq!(probe.setups(), 1);
    sleep(Duration::from_secs(2)).await;
    assert_eq!(probe.setups(), 2);
    assert_eq!(sup.health()[0].1, Health::Ok);
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn calls_reach_the_right_plugin() {
    let (a, _) = TestPlugin::new("a");
    let (b, _) = TestPlugin::new("b");
    let a = a.action("notify", "a");
    let b = b.action("notify", "b").action("notify", "echo");
    let a = a.action("notify", "echo2");
    let (sup, reg, _env) = start(vec![a.boxed(), b.boxed()]).await;

    // "echo" is only declared by b.
    let r = reg.call(call("notify", "echo")).await.unwrap();
    assert_eq!(r["plugin"], "b");
    assert_eq!(r["data"]["x"], 1);
    // a declares notify.a, which its call() doesn't know: its own error comes back.
    assert!(matches!(
        reg.call(call("notify", "a")).await,
        Err(DispatchError::Plugin(PluginError::UnknownAction(_)))
    ));
    match reg.call(call("notify", "nope")).await {
        Err(DispatchError::UnknownAction(s)) => assert_eq!(s, "notify.nope"),
        other => panic!("unexpected {other:?}"),
    }
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn panicking_call_is_contained() {
    let (a, _) = TestPlugin::new("a");
    let a = a.action("x", "panic").action("x", "echo");
    let (sup, reg, _env) = start(vec![a.boxed()]).await;
    match reg.call(call("x", "panic")).await {
        Err(DispatchError::Panicked(d)) => assert_eq!(d, "a"),
        other => panic!("unexpected {other:?}"),
    }
    let r = reg.call(call("x", "echo")).await.unwrap();
    assert_eq!(r["plugin"], "a");
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn hanging_call_times_out() {
    let (a, _) = TestPlugin::new("a");
    let a = a.action("x", "hang");
    let (sup, reg, _env) = start(vec![a.boxed()]).await;
    let t0 = Instant::now();
    match reg.call(call("x", "hang")).await {
        Err(DispatchError::Timeout { action, secs }) => {
            assert_eq!(action, "x.hang");
            assert_eq!(secs, 30);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(t0.elapsed(), Duration::from_secs(30));
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn publishing_an_undeclared_entity_is_refused() {
    let (a, _) = TestPlugin::new("a");
    let a = a.entity("sensor.mine").action("x", "publish");
    let (b, _) = TestPlugin::new("b");
    let b = b.entity("sensor.theirs");
    let (sup, reg, env) = start(vec![a.boxed(), b.boxed()]).await;

    let mut ok = call("x", "publish");
    ok.target = vec![id("sensor.mine")];
    reg.call(ok).await.unwrap();
    assert_eq!(state_of(&env, "sensor.mine"), "on");

    for target in ["sensor.theirs", "sensor.undeclared"] {
        let mut bad = call("x", "publish");
        bad.target = vec![id(target)];
        match reg.call(bad).await {
            Err(DispatchError::Plugin(PluginError::BadData(m))) => {
                assert!(m.contains("is not an entity of this plugin"), "{m}");
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(state_of(&env, "sensor.theirs"), UNKNOWN);
    assert!(env.states.get("sensor.undeclared").is_none());
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_is_quick_for_good_plugins_and_aborts_stuck_ones() {
    let (a, _) = TestPlugin::new("a");
    let (sup, _reg, _env) = start(vec![a.boxed()]).await;
    sleep(Duration::from_millis(10)).await;
    let t0 = Instant::now();
    sup.shutdown().await;
    assert!(t0.elapsed() < Duration::from_secs(1));

    let (s, _) = TestPlugin::new("s");
    let s = s.run_script(&[RunStep::Stuck]);
    let (sup, _reg, _env) = start(vec![s.boxed()]).await;
    sleep(Duration::from_millis(10)).await;
    let t0 = Instant::now();
    sup.shutdown().await;
    assert_eq!(t0.elapsed(), SHUTDOWN_GRACE);
}

#[tokio::test(start_paused = true)]
async fn duplicate_action_marks_the_second_plugin_down_without_retry() {
    let (a, _) = TestPlugin::new("a");
    let a = a.action("light", "toggle");
    let (b, pb) = TestPlugin::new("b");
    let b = b.entity("sensor.b").action("light", "toggle");
    let (sup, reg, env) = start(vec![a.boxed(), b.boxed()]).await;

    let health = sup.health();
    assert_eq!(health[0], ("a", Health::Ok));
    assert_eq!(
        health[1],
        (
            "b",
            Health::Down("action light.toggle is already registered by a".into())
        )
    );
    sleep(Duration::from_secs(30)).await;
    assert_eq!(pb.setups(), 1);
    assert!(pb.run_starts().is_empty());
    assert!(env.states.get("sensor.b").is_none());
    assert_eq!(reg.names(), vec!["light.toggle".to_owned()]);
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn health_events_are_sent_only_on_change() {
    let (a, _) = TestPlugin::new("a");
    let a = a.run_script(&[RunStep::Err]);
    let (deps, env) = deps();
    let mut rx = env.bus.subscribe();
    let (sup, _reg) = Supervisor::start(vec![a.boxed()], deps).await;
    sleep(Duration::from_secs(5)).await;
    let mut healths = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let Event::PluginHealth { domain, health } = ev {
            assert_eq!(domain, "a");
            healths.push(health);
        }
    }
    // Ok after setup, Down after the failed run, Ok after the restart.
    assert_eq!(healths.len(), 3);
    assert_eq!(healths[0], Health::Ok);
    assert!(matches!(healths[1], Health::Down(_)));
    assert_eq!(healths[2], Health::Ok);
    env.cancel.cancel();
    sup.shutdown().await;
}
