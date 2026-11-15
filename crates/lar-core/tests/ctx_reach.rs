//! Plugins may read other plugins' states and watch the event bus (Phase 7 plan D96, card F0).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use jiff::Timestamp;
use lar_core::{Bus, FakeClock, MemoryKv, StateMachine, Supervisor, SupervisorDeps};
use lar_plugin_api::testing::test_http_client;
use lar_plugin_api::{
    ActionCall, Attributes, Ctx, EntityDesc, EntityId, Event, Integration, PluginConfig,
    PluginError, Setup,
};
use tokio::sync::broadcast::Receiver;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

/// Declares `switch.a`, and publishes `on` as soon as it runs.
struct PluginA;

#[async_trait]
impl Integration for PluginA {
    fn domain(&self) -> &'static str {
        "a"
    }
    fn config_schema(&self) -> schemars::Schema {
        schemars::json_schema!({ "type": "object" })
    }
    async fn setup(&mut self, _ctx: &Ctx, _config: &PluginConfig) -> Result<Setup, PluginError> {
        Ok(Setup {
            entities: vec![EntityDesc {
                id: EntityId::new("switch.a").unwrap(),
                name: None,
            }],
            actions: vec![],
        })
    }
    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        ctx.publish(&EntityId::new("switch.a").unwrap(), "on", Attributes::new())
            .map_err(|e| PluginError::Other(e.into()))?;
        ctx.cancelled().await;
        Ok(())
    }
    async fn call(&self, _: &Ctx, call: ActionCall) -> Result<serde_json::Value, PluginError> {
        Err(PluginError::UnknownAction(call.name))
    }
}

/// What plugin B saw.
#[derive(Default)]
struct Seen {
    /// `ctx.state("switch.a")` once the event arrived.
    state_of_a: Mutex<Option<String>>,
    /// The new state of every `switch.a` event, in order.
    events: Mutex<Vec<String>>,
    /// `ctx.state` of an entity nobody owns.
    unknown: Mutex<Option<bool>>,
}

/// Takes a receiver in `setup`, then reads what A published.
struct PluginB {
    rx: Mutex<Option<Receiver<Event>>>,
    seen: Arc<Seen>,
}

#[async_trait]
impl Integration for PluginB {
    fn domain(&self) -> &'static str {
        "b"
    }
    fn config_schema(&self) -> schemars::Schema {
        schemars::json_schema!({ "type": "object" })
    }
    async fn setup(&mut self, ctx: &Ctx, _config: &PluginConfig) -> Result<Setup, PluginError> {
        *self.rx.lock().unwrap_or_else(PoisonError::into_inner) = Some(ctx.subscribe());
        Ok(Setup::default())
    }
    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        let rx = self
            .rx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(mut rx) = rx else {
            return Ok(());
        };
        *self
            .seen
            .unknown
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(ctx.state("sensor.nobody").is_none());
        loop {
            tokio::select! {
                () = ctx.cancelled() => return Ok(()),
                event = rx.recv() => {
                    let Ok(Event::StateChanged { entity_id, new, .. }) = event else { continue };
                    if entity_id.as_str() != "switch.a" {
                        continue;
                    }
                    self.seen.events.lock().unwrap_or_else(PoisonError::into_inner).push(new.state.clone());
                    if new.state == "on" {
                        *self.seen.state_of_a.lock().unwrap_or_else(PoisonError::into_inner) =
                            ctx.state("switch.a").map(|s| s.state.clone());
                    }
                }
            }
        }
    }
    async fn call(&self, _: &Ctx, call: ActionCall) -> Result<serde_json::Value, PluginError> {
        Err(PluginError::UnknownAction(call.name))
    }
}

#[tokio::test(start_paused = true)]
async fn plugin_b_reads_and_watches_what_plugin_a_publishes() {
    let bus = Bus::new();
    let clock = FakeClock::new("2026-11-14T20:00:00Z".parse::<Timestamp>().unwrap());
    let states = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
    let cancel = CancellationToken::new();
    let deps = SupervisorDeps {
        states,
        bus,
        clock,
        http: test_http_client(),
        cancel,
        kv: Arc::new(MemoryKv::default()),
    };
    let seen = Arc::new(Seen::default());
    let b = PluginB {
        rx: Mutex::new(None),
        seen: seen.clone(),
    };
    // B is listed first, so it subscribes before A's entity is even declared.
    let plugins: Vec<(Box<dyn Integration>, PluginConfig)> = vec![
        (Box::new(b), PluginConfig::default()),
        (Box::new(PluginA), PluginConfig::default()),
    ];
    let (sup, _registry) = Supervisor::start(plugins, deps).await;
    sleep(Duration::from_millis(500)).await;

    // The receiver taken in `setup` got the `StateChanged` published in `run`.
    let events = seen.events.lock().unwrap().clone();
    assert_eq!(events.last().map(String::as_str), Some("on"), "{events:?}");
    // And `state` shows the same value.
    assert_eq!(seen.state_of_a.lock().unwrap().as_deref(), Some("on"));
    // An entity nobody owns reads as None.
    assert_eq!(*seen.unknown.lock().unwrap(), Some(true));
    sup.shutdown().await;
}
