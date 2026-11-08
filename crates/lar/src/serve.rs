//! `lar serve` and `lar check`: wires config, store, plugins, the runner and the API.
//!
//! F0b moved Phase 0's code here and made it compile against the Phase 1 signatures. Card W1
//! finishes it: the `api-token` file, the monitor, `--log-file`, per-plugin setup in `check`.
//! Until cards R and C1 land, the runner and the loader are stubs, so this cannot run yet.

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use lar_api::ApiState;
use lar_api::auth::Auth;
use lar_automation::trigger::Location;
use lar_automation::{Runner, RunnerDeps};
use lar_config::Config;
use lar_core::http::{HttpOptions, Roots};
use lar_core::{
    ActionDispatcher, Bus, Kv, KvError, StateMachine, StateReader, Supervisor, SupervisorDeps,
    SystemClock,
};
use lar_plugin_api::{BoxFuture, Event, State};
use lar_store::{Backend, Store, StoreHandle};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::hub::{LarHub, LarHubDeps};
use crate::plugins::new_plugin;

/// The whole shutdown, from signal to exit, must fit in this (plan section 5.8).
const SHUTDOWN_BUDGET: Duration = Duration::from_secs(5);

/// The home's position, if `lar.yaml` gives latitude and longitude.
fn location(config: &Config) -> Option<Location> {
    Some(Location {
        latitude: config.lar.latitude?,
        longitude: config.lar.longitude?,
        elevation: config.lar.elevation.unwrap_or(0.0),
    })
}

/// Every problem in an already-parsed config that the loader can't see: unknown plugin domains,
/// a bad time zone and automation errors. Returned as ready-to-print lines.
fn semantic_problems(config: &Config) -> Vec<String> {
    let mut out = Vec::new();
    for (domain, plugin) in &config.plugins {
        if new_plugin(domain).is_none() {
            out.push(format!(
                "{}: unknown plugin `{domain}` (not compiled into this build)",
                plugin.path.display()
            ));
        }
    }
    if let Err(e) = time_zone(config) {
        out.push(format!("{}: {e}", config.dir.join("lar.yaml").display()));
    }
    if let Err(problems) = Runner::validate(
        &config.automations,
        &config.scripts,
        location(config).as_ref(),
    ) {
        let prefix = config.dir.join("automations");
        out.extend(
            problems
                .into_iter()
                .map(|p| format!("{}: {p}", prefix.display())),
        );
    }
    out
}

/// `lar check --config <dir>`.
pub fn check(dir: &Path) -> ExitCode {
    let problems = match lar_config::load(dir) {
        Ok(config) => semantic_problems(&config),
        Err(errors) => errors.0.iter().map(ToString::to_string).collect(),
    };
    if problems.is_empty() {
        println!("{}: ok", dir.display());
        return ExitCode::SUCCESS;
    }
    for p in &problems {
        println!("{p}");
    }
    ExitCode::from(1)
}

fn time_zone(config: &Config) -> anyhow::Result<jiff::tz::TimeZone> {
    match &config.lar.time_zone {
        Some(name) => {
            jiff::tz::TimeZone::get(name).with_context(|| format!("unknown time_zone `{name}`"))
        }
        None => Ok(jiff::tz::TimeZone::system()),
    }
}

fn backend() -> Backend {
    #[cfg(feature = "store-sqlite")]
    return Backend::Sqlite;
    #[cfg(not(feature = "store-sqlite"))]
    return Backend::Redb;
}

/// Logs to stderr. Card W1 adds the `--log-file` tee.
fn init_logging(_log_file: Option<&Path>) {
    use tracing_subscriber::filter::{LevelFilter, Targets};
    use tracing_subscriber::prelude::*;

    let spec = std::env::var("LAR_LOG").unwrap_or_else(|_| "info".to_owned());
    let (targets, bad) = match spec.parse::<Targets>() {
        Ok(t) => (t, false),
        Err(_) => (Targets::new().with_default(LevelFilter::INFO), true),
    };
    let layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_filter(targets);
    tracing_subscriber::registry().with(layer).init();
    if bad {
        warn!("LAR_LOG={spec:?} is not a valid filter; using info");
    }
}

fn http_options() -> HttpOptions {
    // On Linux, the platform verifier fails outright when the system has no CA bundle (minimal
    // images, some Pi setups), so Linux builds should enable `webpki-roots` to carry their own.
    #[cfg(feature = "webpki-roots")]
    let roots = Roots::Webpki;
    #[cfg(not(feature = "webpki-roots"))]
    let roots = Roots::Platform;
    HttpOptions {
        roots,
        ..HttpOptions::default()
    }
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("{msg}");
    ExitCode::from(1)
}

/// `lar serve --config <dir>`.
pub fn serve(
    dir: &Path,
    exit_when_ready: bool,
    log_file: Option<&Path>,
    started: Instant,
) -> ExitCode {
    init_logging(log_file);
    lar_core::http::install_crypto_provider();

    let config = match lar_config::load(dir) {
        Ok(c) => c,
        Err(errors) => return fail(errors),
    };
    let problems = semantic_problems(&config);
    if !problems.is_empty() {
        return fail(problems.join("\n"));
    }
    let tz = match time_zone(&config) {
        Ok(tz) => tz,
        Err(e) => return fail(e),
    };

    // Store I/O is blocking, so it happens here, before the runtime exists.
    let store_path = if config.lar.store.path.is_relative() {
        config.dir.join(&config.lar.store.path)
    } else {
        config.lar.store.path.clone()
    };
    let (store, saved) = match open_store(&store_path) {
        Ok(v) => v,
        Err(e) => return fail(format!("{}: {e:#}", store_path.display())),
    };

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return fail(format!("cannot start runtime: {e}")),
    };
    match rt.block_on(run(config, tz, store, saved, exit_when_ready, started)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e:#}");
            fail(format!("{e:#}"))
        }
    }
}

fn open_store(path: &Path) -> anyhow::Result<(Box<dyn Store>, Vec<State>)> {
    let mut store = lar_store::open(backend(), path).context("cannot open the store")?;
    let saved = store.load_states().context("cannot read saved states")?;
    Ok((store, saved))
}

async fn run(
    config: Config,
    tz: jiff::tz::TimeZone,
    store: Box<dyn Store>,
    saved: Vec<State>,
    exit_when_ready: bool,
    started: Instant,
) -> anyhow::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    // Hooked before anything starts, so an early SIGTERM is never lost.
    let mut term = signal(SignalKind::terminate()).context("cannot hook SIGTERM")?;

    let cancel = CancellationToken::new();
    let clock = Arc::new(SystemClock);
    let bus = Bus::new();
    let states = Arc::new(StateMachine::new(bus.clone(), clock.clone()));
    info!("restored {} saved state(s)", saved.len());
    states.restore(saved);

    // Subscribed before the supervisor starts so no early change is missed. It has its own
    // token because it must outlive the plugins, which can still publish while shutting down.
    let store_cancel = CancellationToken::new();
    let store = Arc::new(StoreHandle::spawn(store));
    let subscriber = tokio::spawn(store_subscriber(
        bus.subscribe(),
        Arc::clone(&states),
        Arc::clone(&store),
        store_cancel.clone(),
    ));

    let kv: Arc<dyn Kv> = Arc::new(StoreKv(Arc::clone(&store)));
    let http = lar_core::http::client(&http_options()).context("cannot build the HTTP client")?;
    let plugins = config
        .plugins
        .iter()
        .filter_map(|(domain, cfg)| new_plugin(domain).map(|p| (p, cfg.clone())))
        .collect();
    let (supervisor, registry) = Supervisor::start(
        plugins,
        SupervisorDeps {
            states: Arc::clone(&states),
            bus: bus.clone(),
            clock: clock.clone(),
            http,
            cancel: cancel.clone(),
            kv: Arc::clone(&kv),
        },
    )
    .await;

    let runner = Runner::start(
        config.automations.clone(),
        config.scripts.clone(),
        RunnerDeps {
            clock,
            tz,
            states: Arc::clone(&states) as Arc<dyn StateReader>,
            bus,
            dispatcher: Arc::clone(&registry) as Arc<dyn ActionDispatcher>,
            kv: Arc::clone(&kv),
            location: location(&config),
            catch_up: config.lar.catch_up,
            redact: config.redact.clone(),
            cancel: cancel.clone(),
        },
    )
    .await
    .map_err(|problems| anyhow::anyhow!(problems.join("\n")));

    let api = match &runner {
        Ok(runner) => {
            // Card W1: write this token to `<config>/api-token` (mode 0600) and start the monitor.
            let auth = Auth::new(Arc::clone(&kv), Auth::generate_token());
            let hub = LarHub::new(LarHubDeps {
                states: Arc::clone(&states) as Arc<dyn StateReader>,
                supervisor: Arc::clone(&supervisor),
                registry,
                runner: Arc::clone(runner),
                config_dir: config.dir.clone(),
            });
            let router = lar_api::router(ApiState {
                hub: Arc::new(hub),
                auth,
            });
            lar_api::serve(config.lar.api.listen, router, cancel.clone())
                .await
                .map_err(anyhow::Error::from)
                .with_context(|| format!("cannot start the API on {}", config.lar.api.listen))
        }
        Err(_) => Err(anyhow::anyhow!("automations did not start")),
    };

    let ready = runner.is_ok() && api.is_ok();
    if ready {
        println!("READY {}", started.elapsed().as_millis());
        if std::io::stdout().flush().is_err() {
            warn!("stdout is closed; READY was not delivered");
        }
        if !exit_when_ready {
            tokio::select! {
                _ = term.recv() => info!("SIGTERM received; shutting down"),
                _ = tokio::signal::ctrl_c() => info!("Ctrl-C received; shutting down"),
            }
        }
    }

    // Order matters: timers first (no new actions), then plugins, then the API, and the store
    // last so it sees every change the others made on the way down.
    cancel.cancel();
    let deadline = tokio::time::Instant::now() + SHUTDOWN_BUDGET;
    let mut api_error = None;
    let steps = async {
        if let Ok(runner) = &runner {
            runner.shutdown().await;
        }
        supervisor.shutdown().await;
        match api {
            Ok(server) => server.wait().await,
            Err(e) => api_error = Some(e),
        }
    };
    if tokio::time::timeout_at(deadline, steps).await.is_err() {
        warn!("shutdown took longer than {SHUTDOWN_BUDGET:?}; giving up on stragglers");
    }
    store_cancel.cancel();
    if tokio::time::timeout_at(deadline, subscriber).await.is_err() {
        warn!("store did not close in time");
    }
    // The runner's error is the root cause when both failed.
    match (runner, api_error) {
        (Err(e), _) | (Ok(_), Some(e)) => Err(e),
        (Ok(_), None) => Ok(()),
    }
}

/// Lets plugins and the runner keep durable key-value data in the store's `kv` table.
struct StoreKv(Arc<StoreHandle>);

impl Kv for StoreKv {
    fn get(&self, key: &str) -> BoxFuture<'static, Result<Option<Vec<u8>>, KvError>> {
        let store = Arc::clone(&self.0);
        let key = key.to_owned();
        Box::pin(async move { store.get_kv(key).await.map_err(|e| KvError(e.to_string())) })
    }

    fn put(&self, key: &str, value: Vec<u8>) {
        self.0.put_kv(key.to_owned(), value);
    }
}

/// Writes every state change to the store; on `Lagged`, rewrites everything from the state map.
async fn store_subscriber(
    mut rx: tokio::sync::broadcast::Receiver<Event>,
    states: Arc<StateMachine>,
    store: Arc<StoreHandle>,
    cancel: CancellationToken,
) {
    let save_all = |store: &StoreHandle| {
        for s in states.all() {
            store.put_state(s);
        }
    };
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            event = rx.recv() => match event {
                Ok(Event::StateChanged { new, .. }) => store.put_state(new),
                Ok(_) => {}
                Err(RecvError::Lagged(n)) => {
                    warn!("store subscriber lagged by {n} events; re-saving all states");
                    save_all(&store);
                }
                Err(RecvError::Closed) => break,
            },
        }
    }
    // Whatever is already queued still gets written.
    loop {
        match rx.try_recv() {
            Ok(Event::StateChanged { new, .. }) => store.put_state(new),
            Ok(_) => {}
            Err(TryRecvError::Lagged(_)) => save_all(&store),
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    if let Err(e) = store.close().await {
        error!("closing the store failed: {e}");
    }
}
