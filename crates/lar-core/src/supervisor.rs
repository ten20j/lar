//! The plugin supervisor: sets plugins up, runs them, and restarts them when they fail.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use lar_plugin_api::{
    Attributes, BoxFuture, Ctx, CtxBackend, EntityDesc, EntityId, Health, Integration,
    PluginConfig, PluginError, PublishError, Setup,
};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::actions::ActionRegistry;
use crate::backend::CoreBackend;
use crate::bus::Bus;
use crate::clock::Clock;
use crate::kv::Kv;
use crate::state::StateMachine;

/// How long a plugin's `setup` may take.
pub const SETUP_TIMEOUT: Duration = Duration::from_secs(5);
/// The first wait before retrying a failed setup or restarting a failed `run`.
pub const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
/// The longest wait between retries; the wait doubles up to this.
pub const MAX_BACKOFF: Duration = Duration::from_secs(300);
/// A `run` that lasted this long counts as healthy, and the next failure starts at
/// [`INITIAL_BACKOFF`] again.
pub const HEALTHY_AFTER: Duration = Duration::from_secs(600);
/// How long `shutdown` waits for plugin tasks before aborting them.
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// Everything the supervisor needs from the rest of the program.
pub struct SupervisorDeps {
    /// Where plugin states go.
    pub states: Arc<StateMachine>,
    /// Where health events go.
    pub bus: Bus,
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// The shared HTTP client.
    pub http: reqwest::Client,
    /// Cancelled at shutdown.
    pub cancel: CancellationToken,
    /// Durable key-value storage behind the plugins' `Ctx::kv_*`.
    pub kv: Arc<dyn Kv>,
}

/// Aborts the task when dropped, so aborting a supervisor task never leaves a plugin's
/// `run` task behind.
struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What the supervisor shares between its per-plugin tasks.
struct Shared {
    backend: Arc<CoreBackend>,
    registry: Arc<ActionRegistry>,
    clock: Arc<dyn Clock>,
    http: reqwest::Client,
    /// Cancelled at shutdown; each plugin's own token is a child of it.
    root: CancellationToken,
}

enum Attempt {
    /// Set up and registered.
    Ready(Arc<dyn Integration>),
    /// Failed in a way that may pass; try again with the plugin handed back.
    Retry(Box<dyn Integration>, PluginConfig, String),
    /// Failed in a way retrying cannot fix.
    Fatal(String),
}

impl Shared {
    /// Runs `setup` once, in its own task so a panic can't take the supervisor down.
    async fn try_setup(
        &self,
        domain: &'static str,
        mut plugin: Box<dyn Integration>,
        ctx: Ctx,
        config: PluginConfig,
    ) -> Attempt {
        let task = tokio::spawn(async move {
            let r = tokio::time::timeout(SETUP_TIMEOUT, plugin.setup(&ctx, &config)).await;
            (plugin, config, ctx, r)
        });
        let (plugin, config, ctx, result) = match task.await {
            Ok(t) => t,
            // The plugin was moved into the task and is gone with it.
            Err(e) => return Attempt::Fatal(format!("setup panicked: {}", describe(e))),
        };
        let setup = match result {
            Ok(Ok(setup)) => setup,
            Ok(Err(e)) => return Attempt::Retry(plugin, config, format!("setup failed: {e}")),
            Err(_) => {
                let msg = format!("setup timed out after {} s", SETUP_TIMEOUT.as_secs());
                return Attempt::Retry(plugin, config, msg);
            }
        };
        let plugin: Arc<dyn Integration> = Arc::from(plugin);
        match self.register(domain, &plugin, ctx, setup) {
            Ok(()) => Attempt::Ready(plugin),
            Err(msg) => Attempt::Fatal(msg),
        }
    }

    fn register(
        &self,
        domain: &'static str,
        plugin: &Arc<dyn Integration>,
        ctx: Ctx,
        setup: Setup,
    ) -> Result<(), String> {
        self.registry
            .register(domain, Arc::clone(plugin), ctx, &setup.actions)?;
        self.backend.declare_described(domain, &setup.entities);
        self.backend.set_health(domain, Health::Ok);
        Ok(())
    }

    /// Retries setup with backoff, then runs the plugin.
    async fn retry_then_run(
        self: Arc<Self>,
        domain: &'static str,
        mut plugin: Box<dyn Integration>,
        ctx: Ctx,
        mut config: PluginConfig,
        cancel: CancellationToken,
    ) {
        let mut backoff = INITIAL_BACKOFF;
        loop {
            tokio::select! {
                () = cancel.cancelled() => return,
                () = self.clock.sleep(backoff) => {}
            }
            match self.try_setup(domain, plugin, ctx.clone(), config).await {
                Attempt::Ready(plugin) => {
                    info!(plugin = domain, "setup succeeded on retry");
                    return self.run_loop(domain, plugin, ctx, cancel).await;
                }
                Attempt::Retry(p, c, msg) => {
                    warn!(plugin = domain, "{msg}; retrying in {:?}", backoff * 2);
                    self.backend.set_health(domain, Health::Down(msg));
                    plugin = p;
                    config = c;
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                }
                Attempt::Fatal(msg) => {
                    error!(plugin = domain, "{msg}");
                    self.backend.set_health(domain, Health::Down(msg));
                    return;
                }
            }
        }
    }

    /// Runs the plugin's `run`, restarting it with backoff until cancelled.
    async fn run_loop(
        &self,
        domain: &'static str,
        plugin: Arc<dyn Integration>,
        ctx: Ctx,
        cancel: CancellationToken,
    ) {
        let mut backoff = INITIAL_BACKOFF;
        loop {
            let started = tokio::time::Instant::now();
            let (p, c) = (Arc::clone(&plugin), ctx.clone());
            let mut task = AbortOnDrop(tokio::spawn(async move { p.run(c).await }));
            let outcome = (&mut task.0).await;
            if cancel.is_cancelled() {
                return;
            }
            let reason = match outcome {
                Ok(Ok(())) => "run returned before cancellation".to_owned(),
                Ok(Err(e)) => format!("run failed: {e}"),
                Err(e) => format!("run panicked: {}", describe(e)),
            };
            if started.elapsed() >= HEALTHY_AFTER {
                backoff = INITIAL_BACKOFF;
            }
            warn!(plugin = domain, "{reason}; restarting in {backoff:?}");
            self.backend.set_health(domain, Health::Down(reason));
            self.backend
                .mark_unavailable(&self.backend.entities(domain));
            tokio::select! {
                () = cancel.cancelled() => return,
                () = self.clock.sleep(backoff) => {}
            }
            backoff = (backoff * 2).min(MAX_BACKOFF);
            self.backend.set_health(domain, Health::Ok);
        }
    }
}

/// A readable reason for a task that ended without a result.
fn describe(e: tokio::task::JoinError) -> String {
    if !e.is_panic() {
        return "task cancelled".to_owned();
    }
    let payload = e.into_panic();
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_owned()
    }
}

/// One plugin's place in the supervisor: its cancellation token and the task running its retry
/// or run loop. A plugin that failed fatally has no task.
struct Slot {
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
}

/// A backend for [`Supervisor::validate`]: accepts everything, stores nothing.
struct ThrowawayBackend;

impl CtxBackend for ThrowawayBackend {
    fn publish(
        &self,
        _domain: &'static str,
        _entity: &EntityId,
        _state: String,
        _attributes: Attributes,
    ) -> Result<(), PublishError> {
        Ok(())
    }

    fn set_health(&self, _domain: &'static str, _health: Health) {}

    fn now(&self) -> jiff::Timestamp {
        jiff::Timestamp::now()
    }

    fn add_entities(
        &self,
        _domain: &'static str,
        _entities: &[EntityDesc],
    ) -> Result<(), PublishError> {
        Ok(())
    }

    fn kv_get(
        &self,
        _domain: &'static str,
        _key: &str,
    ) -> BoxFuture<'static, Result<Option<Vec<u8>>, PluginError>> {
        Box::pin(async { Ok(None) })
    }

    fn kv_put(&self, _domain: &'static str, _key: &str, _value: Vec<u8>) {}
}

/// Runs plugins and restarts them when they fail.
pub struct Supervisor {
    shared: Arc<Shared>,
    // Plain lock, never held across an await: `apply` changes slots after `start` returned.
    slots: Mutex<HashMap<&'static str, Slot>>,
    /// Serializes `apply`, so two replacements of one domain can't interleave.
    applying: tokio::sync::Mutex<()>,
}

impl Supervisor {
    /// Runs every plugin's setup (5 s timeout each) before returning, so the registry is
    /// complete when automations arm. Failed setups are retried in the background.
    pub async fn start(
        plugins: Vec<(Box<dyn Integration>, PluginConfig)>,
        deps: SupervisorDeps,
    ) -> (Arc<Supervisor>, Arc<ActionRegistry>) {
        let backend = Arc::new(CoreBackend::new(
            Arc::clone(&deps.states),
            deps.bus.clone(),
            Arc::clone(&deps.clock),
            Arc::clone(&deps.kv),
        ));
        let registry = Arc::new(ActionRegistry::new(Arc::clone(&backend)));
        let shared = Arc::new(Shared {
            backend,
            registry: Arc::clone(&registry),
            clock: deps.clock,
            http: deps.http,
            root: deps.cancel,
        });
        let supervisor = Arc::new(Supervisor {
            shared,
            slots: Mutex::new(HashMap::new()),
            applying: tokio::sync::Mutex::new(()),
        });
        for (plugin, config) in plugins {
            // Failures are already logged and reported as health.
            let _ = supervisor.apply(plugin, config).await;
        }
        (supervisor, registry)
    }

    /// Starts a plugin, or replaces a running one with a fresh instance and config (D8).
    /// Err carries the setup error; on a retryable error the plugin keeps retrying in the background.
    pub async fn apply(
        &self,
        plugin: Box<dyn Integration>,
        config: PluginConfig,
    ) -> Result<(), String> {
        let _serial = self.applying.lock().await;
        let shared = &self.shared;
        let domain = plugin.domain();

        let old = self
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(domain);
        if let Some(Slot { cancel, task }) = old {
            cancel.cancel();
            if let Some(mut task) = task
                && tokio::time::timeout(SHUTDOWN_GRACE, &mut task)
                    .await
                    .is_err()
            {
                warn!(
                    plugin = domain,
                    "old instance ignored cancellation; aborting"
                );
                task.abort();
                let _ = task.await;
            }
        }
        shared.registry.unregister(domain);
        shared
            .backend
            .mark_unavailable(&shared.backend.entities(domain));

        let cancel = shared.root.child_token();
        let ctx = Ctx::new(
            domain,
            Arc::clone(&shared.backend) as Arc<dyn CtxBackend>,
            shared.http.clone(),
            cancel.clone(),
        );
        let (task, result) = match shared.try_setup(domain, plugin, ctx.clone(), config).await {
            Attempt::Ready(plugin) => {
                info!(plugin = domain, "plugin is up");
                let (s, c) = (Arc::clone(shared), cancel.clone());
                let task = tokio::spawn(async move { s.run_loop(domain, plugin, ctx, c).await });
                (Some(task), Ok(()))
            }
            Attempt::Retry(plugin, config, msg) => {
                warn!(plugin = domain, "{msg}; retrying in the background");
                shared.backend.set_health(domain, Health::Down(msg.clone()));
                let (s, c) = (Arc::clone(shared), cancel.clone());
                let task = tokio::spawn(async move {
                    s.retry_then_run(domain, plugin, ctx, config, c).await;
                });
                (Some(task), Err(msg))
            }
            Attempt::Fatal(msg) => {
                error!(plugin = domain, "{msg}");
                shared.backend.set_health(domain, Health::Down(msg.clone()));
                (None, Err(msg))
            }
        };
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(domain, Slot { cancel, task });
        result
    }

    /// Runs `setup` against a throwaway context (no states, no registry, kv always empty).
    pub async fn validate(
        plugin: Box<dyn Integration>,
        config: &PluginConfig,
    ) -> Result<Setup, String> {
        let http =
            crate::http::client(&crate::http::HttpOptions::default()).map_err(|e| e.to_string())?;
        let ctx = Ctx::new(
            plugin.domain(),
            Arc::new(ThrowawayBackend),
            http,
            CancellationToken::new(),
        );
        let config = config.clone();
        let mut plugin = plugin;
        // Its own task, so a panic in `setup` is an error, not a crash.
        let task = tokio::spawn(async move {
            tokio::time::timeout(SETUP_TIMEOUT, plugin.setup(&ctx, &config)).await
        });
        match task.await {
            Ok(Ok(Ok(setup))) => Ok(setup),
            Ok(Ok(Err(e))) => Err(format!("setup failed: {e}")),
            Ok(Err(_)) => Err(format!(
                "setup timed out after {} s",
                SETUP_TIMEOUT.as_secs()
            )),
            Err(e) => Err(format!("setup panicked: {}", describe(e))),
        }
    }

    /// Each plugin's current health, sorted by domain.
    pub fn health(&self) -> Vec<(&'static str, Health)> {
        let slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let mut out: Vec<(&'static str, Health)> = slots
            .keys()
            .map(|&d| {
                let h = self
                    .shared
                    .backend
                    .health(d)
                    .unwrap_or_else(|| Health::Down("starting".to_owned()));
                (d, h)
            })
            .collect();
        out.sort_by_key(|(d, _)| *d);
        out
    }

    /// The entities `domain` declared (at setup or while running), sorted.
    pub fn entities_of(&self, domain: &str) -> Vec<EntityId> {
        let slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        match slots.keys().find(|d| **d == domain) {
            Some(&d) => {
                drop(slots);
                self.shared.backend.entities(d)
            }
            None => Vec::new(),
        }
    }

    /// Cancels, waits up to 5 s, then aborts what's left.
    pub async fn shutdown(&self) {
        self.shared.root.cancel();
        // Taken out so the lock is not held across an await.
        let mut tasks: Vec<JoinHandle<()>> = {
            let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            slots.values_mut().filter_map(|s| s.task.take()).collect()
        };
        let drained = tokio::time::timeout(SHUTDOWN_GRACE, async {
            for t in &mut tasks {
                let _ = t.await;
            }
        })
        .await;
        if drained.is_err() {
            warn!("plugin task(s) ignored shutdown; aborting");
            for t in &tasks {
                t.abort();
            }
            for t in tasks {
                let _ = t.await;
            }
        }
    }
}
