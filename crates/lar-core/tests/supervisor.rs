//! Tests for the action registry, plugin backend and supervisor (card A2).

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::Timestamp;
use lar_core::supervisor::{INITIAL_BACKOFF, SETUP_TIMEOUT, SHUTDOWN_GRACE};
use lar_core::{
    ActionDispatcher, ActionRegistry, Bus, CoreBackend, DispatchError, FakeClock, MemoryKv,
    StateMachine, StateReader, Supervisor, SupervisorDeps,
};
use lar_plugin_api::testing::test_http_client;
use lar_plugin_api::{
    ActionCall, Attributes, Ctx, EntityDesc, EntityId, Event, Health, Integration, PluginConfig,
    PluginError, PublishError, UNAVAILABLE, UNKNOWN,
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

// ---- Card A: entity routing, runtime entities, plugin storage, reloadable plugins ----

fn entity_call(domain: &str, name: &str, targets: &[&str]) -> ActionCall {
    let mut c = call(domain, name);
    c.target = targets.iter().map(|t| id(t)).collect();
    c
}

#[tokio::test(start_paused = true)]
async fn entity_actions_are_grouped_by_owner_in_order_of_first_appearance() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (a, _) = TestPlugin::new("a");
    let a = a
        .entity("switch.a1")
        .entity_action("switch", "turn_on")
        .call_log(&log);
    let (b, _) = TestPlugin::new("b");
    let b = b
        .entity("switch.b1")
        .entity("switch.b2")
        .entity_action("switch", "turn_on")
        .call_log(&log);
    let (sup, reg, _env) = start(vec![a.boxed(), b.boxed()]).await;

    let r = reg
        .call(entity_call(
            "switch",
            "turn_on",
            &["switch.b1", "switch.a1", "switch.b2"],
        ))
        .await
        .unwrap();
    assert_eq!(r["b"]["plugin"], "b");
    assert_eq!(
        r["b"]["targets"],
        serde_json::json!(["switch.b1", "switch.b2"])
    );
    assert_eq!(r["a"]["plugin"], "a");
    assert_eq!(r["a"]["targets"], serde_json::json!(["switch.a1"]));
    assert_eq!(
        *log.lock().unwrap(),
        vec!["b:switch.b1,switch.b2".to_owned(), "a:switch.a1".to_owned()]
    );

    // One owner: its response comes back unwrapped.
    let r = reg
        .call(entity_call("switch", "turn_on", &["switch.a1"]))
        .await
        .unwrap();
    assert_eq!(r["plugin"], "a");
    assert_eq!(reg.names(), vec!["switch.turn_on".to_owned()]);
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn entity_call_without_a_target_is_refused() {
    let (a, _) = TestPlugin::new("a");
    let a = a.entity("switch.a1").entity_action("switch", "turn_on");
    let (sup, reg, _env) = start(vec![a.boxed()]).await;
    match reg.call(call("switch", "turn_on")).await {
        Err(DispatchError::NoTarget(s)) => assert_eq!(s, "switch.turn_on"),
        other => panic!("unexpected {other:?}"),
    }
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn entity_call_on_an_unowned_entity_is_refused() {
    let (a, _) = TestPlugin::new("a");
    let a = a.entity("switch.a1").entity_action("switch", "turn_on");
    let (sup, reg, _env) = start(vec![a.boxed()]).await;
    match reg
        .call(entity_call(
            "switch",
            "turn_on",
            &["switch.a1", "switch.ghost"],
        ))
        .await
    {
        Err(DispatchError::UnknownEntity(s)) => assert_eq!(s, "switch.ghost"),
        other => panic!("unexpected {other:?}"),
    }
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn entity_call_on_an_owner_without_the_action_is_refused() {
    let (a, _) = TestPlugin::new("a");
    let a = a.entity("switch.a1").entity_action("switch", "turn_on");
    let (c, _) = TestPlugin::new("c");
    let c = c.entity("light.c1").entity_action("light", "turn_on");
    let (sup, reg, _env) = start(vec![a.boxed(), c.boxed()]).await;
    match reg
        .call(entity_call("switch", "turn_on", &["switch.a1", "light.c1"]))
        .await
    {
        Err(DispatchError::NotSupported { entity, action }) => {
            assert_eq!(entity, "light.c1");
            assert_eq!(action, "switch.turn_on");
        }
        other => panic!("unexpected {other:?}"),
    }
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn entity_calls_stop_at_the_first_error() {
    let (a, _) = TestPlugin::new("a");
    let a = a.entity("switch.a1").entity_action("switch", "fail");
    let (b, _) = TestPlugin::new("b");
    let b = b.entity("switch.b1").entity_action("switch", "fail");
    let (sup, reg, _env) = start(vec![a.boxed(), b.boxed()]).await;
    assert!(matches!(
        reg.call(entity_call("switch", "fail", &["switch.a1", "switch.b1"]))
            .await,
        Err(DispatchError::Plugin(PluginError::BadData(_)))
    ));
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn service_collisions_and_service_entity_clashes_register_nothing() {
    // Service then service.
    let (a, _) = TestPlugin::new("a");
    let a = a.action("switch", "turn_on");
    let (b, _) = TestPlugin::new("b");
    let b = b
        .entity("sensor.b")
        .action("x", "other")
        .action("switch", "turn_on");
    // Service then entity.
    let (c, _) = TestPlugin::new("c");
    let c = c
        .entity("sensor.c")
        .entity_action("y", "other")
        .entity_action("switch", "turn_on");
    let (sup, reg, env) = start(vec![a.boxed(), b.boxed(), c.boxed()]).await;
    assert_eq!(reg.names(), vec!["switch.turn_on".to_owned()]);
    let health = sup.health();
    assert!(matches!(&health[1].1, Health::Down(m) if m.contains("already registered by a")));
    assert!(matches!(&health[2].1, Health::Down(m) if m.contains("already registered by a")));
    assert!(env.states.get("sensor.b").is_none());
    assert!(env.states.get("sensor.c").is_none());
    sup.shutdown().await;

    // Entity then service.
    let (a, _) = TestPlugin::new("a");
    let a = a.entity("switch.a1").entity_action("switch", "turn_on");
    let (b, _) = TestPlugin::new("b");
    let b = b.action("x", "other").action("switch", "turn_on");
    let (sup, reg, _env) = start(vec![a.boxed(), b.boxed()]).await;
    assert_eq!(reg.names(), vec!["switch.turn_on".to_owned()]);
    assert!(matches!(&sup.health()[1].1, Health::Down(m) if m.contains("entity action")));
    sup.shutdown().await;
}

fn core_backend() -> (Arc<CoreBackend>, Arc<StateMachine>, Arc<MemoryKv>) {
    let bus = Bus::new();
    let clock = FakeClock::new("2026-11-07T20:00:00Z".parse::<Timestamp>().unwrap());
    let states = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
    let kv = Arc::new(MemoryKv::default());
    let backend = Arc::new(CoreBackend::new(states.clone(), bus, clock, kv.clone()));
    (backend, states, kv)
}

fn ctx_for(domain: &'static str, backend: &Arc<CoreBackend>) -> Ctx {
    Ctx::new(
        domain,
        backend.clone(),
        test_http_client(),
        CancellationToken::new(),
    )
}

fn desc(e: &str, name: Option<&str>) -> EntityDesc {
    EntityDesc {
        id: id(e),
        name: name.map(str::to_owned),
    }
}

#[tokio::test]
async fn add_entities_declares_conflicts_and_names() {
    let (backend, states, _kv) = core_backend();
    backend.declare("a", &[id("sensor.a1")]);
    let (ca, cb) = (ctx_for("a", &backend), ctx_for("b", &backend));

    // Publishing works afterwards, and the name becomes friendly_name.
    ca.add_entities(&[desc("sensor.new", Some("Pretty Name"))])
        .unwrap();
    assert_eq!(states.get("sensor.new").unwrap().state, UNKNOWN);
    assert_eq!(backend.owner_of(&id("sensor.new")), Some("a"));
    ca.publish(&id("sensor.new"), "5", Attributes::new())
        .unwrap();
    let s = states.get("sensor.new").unwrap();
    assert_eq!(s.state, "5");
    assert_eq!(s.attributes["friendly_name"], "Pretty Name");

    // A plugin-provided friendly_name wins.
    let mut attrs = Attributes::new();
    attrs.insert("friendly_name".into(), "Mine".into());
    ca.publish(&id("sensor.new"), "6", attrs).unwrap();
    assert_eq!(
        states.get("sensor.new").unwrap().attributes["friendly_name"],
        "Mine"
    );

    // A conflict is reported and none of the batch is added.
    match cb.add_entities(&[desc("sensor.b2", None), desc("sensor.new", None)]) {
        Err(PublishError::OwnedByOther { entity, owner }) => {
            assert_eq!(entity, id("sensor.new"));
            assert_eq!(owner, "a");
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(states.get("sensor.b2").is_none());
    assert_eq!(backend.owner_of(&id("sensor.b2")), None);
    assert!(matches!(
        cb.publish(&id("sensor.b2"), "1", Attributes::new()),
        Err(PublishError::NotOwned(_))
    ));
    // The same plugin may add an entity again.
    ca.add_entities(&[desc("sensor.new", None)]).unwrap();
}

#[tokio::test]
async fn plugins_get_separate_kv_namespaces() {
    let (backend, _states, kv) = core_backend();
    let (ca, cb) = (ctx_for("a", &backend), ctx_for("b", &backend));
    ca.kv_put("tokens", b"from a".to_vec());
    cb.kv_put("tokens", b"from b".to_vec());
    let keys: Vec<String> = kv.snapshot().keys().cloned().collect();
    assert_eq!(keys, vec!["plugin/a/tokens", "plugin/b/tokens"]);
    assert_eq!(ca.kv_get("tokens").await.unwrap(), Some(b"from a".to_vec()));
    assert_eq!(cb.kv_get("tokens").await.unwrap(), Some(b"from b".to_vec()));
    assert_eq!(ca.kv_get("missing").await.unwrap(), None);
    ca.kv_put_json("j", &serde_json::json!({ "n": 1 }));
    let v: serde_json::Value = cb.kv_get_json("j").await.unwrap().unwrap_or_default();
    assert!(v.is_null(), "b must not see a's key");
    let v: serde_json::Value = ca.kv_get_json("j").await.unwrap().unwrap();
    assert_eq!(v["n"], 1);
}

#[tokio::test(start_paused = true)]
async fn apply_replaces_a_running_plugin() {
    let (p1, probe) = TestPlugin::new("a");
    let p1 = p1
        .generation(1)
        .entity("sensor.a")
        .action("x", "echo")
        .action("x", "old_only");
    let (sup, reg, env) = start(vec![p1.boxed()]).await;
    sleep(Duration::from_millis(10)).await;
    assert_eq!(probe.run_starts().len(), 1);
    assert_eq!(reg.call(call("x", "echo")).await.unwrap()["generation"], 1);
    assert!(reg.call(call("x", "old_only")).await.is_err());

    let (p2, probe2) = TestPlugin::with_probe("a", probe.clone());
    let p2 = p2.generation(2).entity("sensor.a").action("x", "echo");
    let (p2, cfg) = p2.boxed();
    sup.apply(p2, cfg).await.unwrap();
    sleep(Duration::from_millis(10)).await;

    // The old run saw cancellation; the new one started.
    assert_eq!(probe2.run_cancelled(), 1);
    assert_eq!(probe.run_starts().len(), 2);
    assert_eq!(reg.call(call("x", "echo")).await.unwrap()["generation"], 2);
    assert!(matches!(
        reg.call(call("x", "old_only")).await,
        Err(DispatchError::UnknownAction(_))
    ));
    assert_eq!(reg.names(), vec!["x.echo".to_owned()]);
    assert_eq!(sup.health(), vec![("a", Health::Ok)]);
    assert!(env.states.get("sensor.a").is_some());
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn apply_with_a_failing_setup_retries_until_a_good_apply_replaces_it() {
    let (sup, reg, _env) = start(vec![]).await;
    let (bad, bad_probe) = TestPlugin::new("a");
    let bad = bad
        .generation(1)
        .action("x", "echo")
        .setup_script(&[SetupStep::Fail; 10]);
    let (bad, cfg) = bad.boxed();
    let err = sup.apply(bad, cfg).await.unwrap_err();
    assert!(err.contains("scripted failure"), "{err}");
    assert!(matches!(sup.health()[0].1, Health::Down(_)));
    sleep(Duration::from_millis(1500)).await;
    assert_eq!(bad_probe.setups(), 2, "still retrying");

    let (good, good_probe) = TestPlugin::new("a");
    let good = good.generation(2).action("x", "echo");
    let (good, cfg) = good.boxed();
    sup.apply(good, cfg).await.unwrap();
    assert_eq!(sup.health(), vec![("a", Health::Ok)]);
    let seen = bad_probe.setups();
    sleep(Duration::from_secs(60)).await;
    assert_eq!(bad_probe.setups(), seen, "the retry loop is gone");
    assert_eq!(good_probe.setups(), 1);
    assert_eq!(reg.call(call("x", "echo")).await.unwrap()["generation"], 2);
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn apply_starts_a_domain_that_was_not_running() {
    let (a, _) = TestPlugin::new("a");
    let (sup, reg, env) = start(vec![a.boxed()]).await;
    let (b, probe) = TestPlugin::new("b");
    let (b, cfg) = b.entity("sensor.b").action("x", "echo").boxed();
    sup.apply(b, cfg).await.unwrap();
    sleep(Duration::from_millis(10)).await;
    assert_eq!(probe.run_starts().len(), 1);
    assert_eq!(sup.health(), vec![("a", Health::Ok), ("b", Health::Ok)]);
    assert_eq!(state_of(&env, "sensor.b"), UNKNOWN);
    assert_eq!(reg.call(call("x", "echo")).await.unwrap()["plugin"], "b");
    sup.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn validate_touches_neither_registry_nor_states() {
    let (a, _) = TestPlugin::new("a");
    let cfg = PluginConfig::default();
    let (sup, reg, env) = start(vec![a.boxed()]).await;
    let before = (reg.names(), env.states.all().len());

    let (v, probe) = TestPlugin::new("v");
    let v = v.entity("sensor.v").action("x", "v_action");
    let setup = Supervisor::validate(Box::new(v), &cfg).await.unwrap();
    assert_eq!(probe.setups(), 1);
    assert_eq!(setup.entities.len(), 1);
    assert_eq!(setup.actions.len(), 1);
    assert_eq!((reg.names(), env.states.all().len()), before);
    assert!(env.states.get("sensor.v").is_none());
    assert_eq!(sup.health().len(), 1);

    // Errors and hangs come back as messages.
    let (f, _) = TestPlugin::new("f");
    let f = f.setup_script(&[SetupStep::Fail]);
    let err = Supervisor::validate(Box::new(f), &cfg).await.unwrap_err();
    assert!(err.contains("scripted failure"), "{err}");
    let (h, _) = TestPlugin::new("h");
    let h = h.setup_script(&[SetupStep::Hang]);
    let err = Supervisor::validate(Box::new(h), &cfg).await.unwrap_err();
    assert!(err.contains("timed out"), "{err}");
    sup.shutdown().await;
}
