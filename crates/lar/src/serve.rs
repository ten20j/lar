//! `lar serve` and `lar check`: wires config, store, plugins, the runner and the API.
//!
//! Startup order: validate the config (including each plugin's offline setup), open the store and
//! the history file, write the API token file, start plugins, the runner and the monitor, serve the API, print READY.
//! Shutdown runs in reverse: monitor, runner, plugins, API, store; the token file goes last.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context;
use lar_api::ApiState;
use lar_api::auth::Auth;
use lar_automation::trigger::Location;
use lar_automation::{MonitorDeps, Runner, RunnerDeps};
use lar_config::Config;
use lar_config::model::{Step, StepKind};
use lar_core::http::{HttpOptions, Roots};
use lar_core::{
    ActionDispatcher, Bus, Kv, KvError, StateMachine, StateReader, Supervisor, SupervisorDeps,
    SystemClock,
};
use lar_history::{HistoryHandle, HistoryReader, HistoryStore, RecorderDeps, Rules, Timings};
use lar_platform::logfile::LogFile;
use lar_plugin_api::{BoxFuture, Event, State};
use lar_store::{Backend, Store, StoreHandle};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use crate::hub::{LarHub, LarHubDeps};
use crate::plugins::new_plugin;

/// The whole shutdown, from signal to exit, must fit in this (plan section 5.8).
const SHUTDOWN_BUDGET: Duration = Duration::from_secs(5);

/// The log file rotates to `<path>.1` at this size.
const LOG_FILE_MAX_BYTES: u64 = 10 * 1024 * 1024;

/// The home's position, if `lar.yaml` gives latitude and longitude.
fn location(config: &Config) -> Option<Location> {
    Some(Location {
        latitude: config.lar.latitude?,
        longitude: config.lar.longitude?,
        elevation: config.lar.elevation.unwrap_or(0.0),
    })
}

/// Appends the action of every call step, however deeply nested.
fn call_actions<'a>(steps: &'a [Step], out: &mut Vec<&'a str>) {
    for step in steps {
        match &step.kind {
            StepKind::Call { action, .. } => out.push(action),
            StepKind::Repeat { sequence, .. } => call_actions(sequence, out),
            StepKind::If { then, else_, .. } => {
                call_actions(then, out);
                call_actions(else_, out);
            }
            StepKind::Parallel(branches) => {
                for b in branches {
                    call_actions(b, out);
                }
            }
            _ => {}
        }
    }
}

/// Runs every configured plugin's `setup` offline. Returns the problems, and the actions the
/// plugins declare (`None` if any setup failed, since then the list is incomplete).
fn plugin_problems(config: &Config) -> (Vec<String>, Option<BTreeSet<String>>) {
    let mut problems = Vec::new();
    let mut actions = BTreeSet::new();
    let mut complete = true;
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return (vec![format!("cannot start runtime: {e}")], None),
    };
    lar_core::http::install_crypto_provider();
    for (domain, cfg) in &config.plugins {
        let Some(plugin) = new_plugin(domain) else {
            complete = false; // already reported as unknown
            continue;
        };
        match rt.block_on(Supervisor::validate(plugin, cfg)) {
            Ok(setup) => {
                actions.extend(
                    setup
                        .actions
                        .iter()
                        .map(|a| format!("{}.{}", a.domain, a.name)),
                );
            }
            Err(e) => {
                complete = false;
                let path = cfg.path.display().to_string();
                // Parse errors already carry `path:line:col`.
                if e.contains(&path) {
                    problems.push(e);
                } else {
                    problems.push(format!("{path}: {e}"));
                }
            }
        }
    }
    (problems, complete.then_some(actions))
}

/// Call steps whose action no plugin declares and that isn't a script.
fn unknown_actions(config: &Config, known: &BTreeSet<String>) -> Vec<String> {
    let scripts: BTreeSet<String> = config
        .scripts
        .iter()
        .map(|s| format!("script.{}", s.id))
        .collect();
    let mut out = Vec::new();
    let files = config
        .automations
        .iter()
        .map(|a| {
            (
                config
                    .dir
                    .join("automations")
                    .join(format!("{}.yaml", a.id)),
                &a.actions,
            )
        })
        .chain(config.scripts.iter().map(|s| {
            (
                config.dir.join("scripts").join(format!("{}.yaml", s.id)),
                &s.sequence,
            )
        }));
    for (path, steps) in files {
        let mut calls = Vec::new();
        call_actions(steps, &mut calls);
        for action in calls {
            if !known.contains(action) && !scripts.contains(action) {
                out.push(format!("{}: unknown action {action}", path.display()));
            }
        }
    }
    out
}

/// Every problem in an already-parsed config that the loader can't see: unknown plugin domains,
/// a bad time zone, plugin setup errors, automation errors and unknown actions. Returned as
/// ready-to-print lines.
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
    let lar_yaml = config.dir.join("lar.yaml");
    let mut history_problems = lar_config::history::validate(&config.lar.history);
    if history_problems.is_empty()
        && let Err(more) = Rules::from_config(&config.lar.history)
    {
        history_problems = more;
    }
    out.extend(
        history_problems
            .into_iter()
            .map(|p| format!("{}: {p}", lar_yaml.display())),
    );
    let (problems, known) = plugin_problems(config);
    out.extend(problems);
    if let Some(known) = known {
        out.extend(unknown_actions(config, &known));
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

/// Logs to stderr, and to `log_file` too when given (rotated at 10 MB).
fn init_logging(log_file: Option<&Path>) {
    use tracing_subscriber::filter::{LevelFilter, Targets};
    use tracing_subscriber::prelude::*;

    let spec = std::env::var("LAR_LOG").unwrap_or_else(|_| "info".to_owned());
    let bad = spec.parse::<Targets>().is_err();
    let filter = || {
        spec.parse::<Targets>()
            .unwrap_or_else(|_| Targets::new().with_default(LevelFilter::INFO))
    };
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_filter(filter());
    let mut file_error = None;
    let file = log_file.and_then(|path| match LogFile::open(path, LOG_FILE_MAX_BYTES) {
        Ok(f) => Some(
            tracing_subscriber::fmt::layer()
                .with_writer(f)
                .with_ansi(false)
                .with_filter(filter()),
        ),
        Err(e) => {
            file_error = Some(format!("cannot open the log file {}: {e}", path.display()));
            None
        }
    });
    tracing_subscriber::registry()
        .with(stderr)
        .with(file)
        .init();
    if bad {
        warn!("LAR_LOG={spec:?} is not a valid filter; using info");
    }
    if let Some(e) = file_error {
        warn!("{e}; logging to stderr only");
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

    // The history file is opened here for the same reason as the store.
    let history = match open_history(&config) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };

    // Written here, before the runtime exists, because it is file I/O. The guard deletes it when
    // `serve` returns, on every path.
    let token = Auth::generate_token();
    let _token_file = match TokenFile::write(&config.dir, &token) {
        Ok(t) => t,
        Err(e) => return fail(format!("cannot write the API token file: {e}")),
    };

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return fail(format!("cannot start runtime: {e}")),
    };
    let run = run(
        config,
        tz,
        Stores {
            store,
            saved,
            history,
        },
        token,
        exit_when_ready,
        started,
    );
    match rt.block_on(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e:#}");
            fail(format!("{e:#}"))
        }
    }
}

/// `<config>/api-token`, deleted on drop.
struct TokenFile(PathBuf);

impl TokenFile {
    /// Writes the token with mode 0600 to a temporary file and renames it into place, so the
    /// real file never exists with other permissions or partial content.
    fn write(dir: &Path, token: &str) -> std::io::Result<TokenFile> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = dir.join("api-token");
        let tmp = dir.join("api-token.tmp");
        // A stale temp file from a crash would keep its old mode.
        let _ = std::fs::remove_file(&tmp);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        let result = file
            .write_all(token.as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| std::fs::rename(&tmp, &path));
        if let Err(e) = result {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(TokenFile(path))
    }
}

impl Drop for TokenFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn open_store(path: &Path) -> anyhow::Result<(Box<dyn Store>, Vec<State>)> {
    let mut store = lar_store::open(backend(), path).context("cannot open the store")?;
    let saved = store.load_states().context("cannot read saved states")?;
    Ok((store, saved))
}

/// The history file and its rules, opened before the runtime starts.
type HistoryParts = Option<(Box<dyn HistoryStore>, Arc<Rules>)>;

/// What `serve` opens before the runtime exists.
struct Stores {
    store: Box<dyn Store>,
    saved: Vec<State>,
    history: HistoryParts,
}

/// Opens `history.db` (path relative to the config dir) unless history is off or not compiled in.
fn open_history(config: &Config) -> Result<HistoryParts, String> {
    let h = &config.lar.history;
    if !h.enabled {
        return Ok(None);
    }
    open_history_file(config)
}

#[cfg(feature = "history")]
fn open_history_file(config: &Config) -> Result<HistoryParts, String> {
    let h = &config.lar.history;
    let path = if h.path.is_relative() {
        config.dir.join(&h.path)
    } else {
        h.path.clone()
    };
    let rules = Rules::from_config(h).map_err(|p| {
        format!(
            "{}: {}",
            config.dir.join("lar.yaml").display(),
            p.join("\n")
        )
    })?;
    let store = lar_history::sqlite::SqliteHistory::open(&path)
        .map_err(|e| format!("{}: cannot open the history file: {e}", path.display()))?;
    Ok(Some((Box::new(store), Arc::new(rules))))
}

#[cfg(not(feature = "history"))]
fn open_history_file(_config: &Config) -> Result<HistoryParts, String> {
    Ok(None)
}

async fn run(
    config: Config,
    tz: jiff::tz::TimeZone,
    stores: Stores,
    token: String,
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
    let Stores {
        store,
        saved,
        history,
    } = stores;
    info!("restored {} saved state(s)", saved.len());
    states.restore(saved);

    // The recorder subscribes inside `spawn`, so it too starts before any plugin can publish.
    // Like the store subscriber it has its own token: it outlives the plugins.
    let history_cancel = CancellationToken::new();
    let (history_reader, recorder) = match history {
        Some((hstore, rules)) => {
            let handle = Arc::new(HistoryHandle::spawn(hstore, Arc::clone(&rules)));
            let task = lar_history::spawn(RecorderDeps {
                bus: bus.clone(),
                states: Arc::clone(&states) as Arc<dyn StateReader>,
                clock: clock.clone(),
                sink: Arc::clone(&handle) as Arc<dyn lar_history::Sink>,
                rules,
                timings: Timings {
                    flush_every: config.lar.history.flush_interval,
                    ..Timings::default()
                },
                cancel: history_cancel.clone(),
            });
            (Some(handle as Arc<dyn HistoryReader>), Some(task))
        }
        None => (None, None),
    };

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
            clock: clock.clone(),
            tz: tz.clone(),
            states: Arc::clone(&states) as Arc<dyn StateReader>,
            bus: bus.clone(),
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

    // The monitor alerts through the plugins, so it starts once they and the runner are up.
    let monitor = match (&runner, &config.lar.monitor) {
        (Ok(_), Some(cfg)) => Some(lar_automation::monitor::spawn(
            cfg.clone(),
            MonitorDeps {
                bus,
                dispatcher: Arc::clone(&registry) as Arc<dyn ActionDispatcher>,
                clock,
                tz,
                cancel: cancel.clone(),
            },
        )),
        _ => None,
    };

    // The API outlives the runner and the plugins, so it has its own token.
    let api_cancel = CancellationToken::new();
    let api = match &runner {
        Ok(runner) => {
            let auth = Auth::new(Arc::clone(&kv), token);
            let hub = LarHub::new(LarHubDeps {
                states: Arc::clone(&states) as Arc<dyn StateReader>,
                supervisor: Arc::clone(&supervisor),
                registry,
                runner: Arc::clone(runner),
                config_dir: config.dir.clone(),
                history: history_reader,
            });
            let router = lar_api::router(ApiState {
                hub: Arc::new(hub),
                auth,
            });
            lar_api::serve(config.lar.api.listen, router, api_cancel.clone())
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

    // Order matters: the monitor and timers first (no new actions or alerts), then plugins, then
    // the API, and the store last so it sees every change the others made on the way down.
    cancel.cancel();
    let deadline = tokio::time::Instant::now() + SHUTDOWN_BUDGET;
    let mut api_error = None;
    let steps = async {
        if let Some(monitor) = monitor {
            drop(monitor.await); // a panicked monitor has nothing more to say
        }
        if let Ok(runner) = &runner {
            runner.shutdown().await;
        }
        supervisor.shutdown().await;
        api_cancel.cancel();
        match api {
            Ok(server) => server.wait().await,
            Err(e) => api_error = Some(e),
        }
    };
    if tokio::time::timeout_at(deadline, steps).await.is_err() {
        warn!("shutdown took longer than {SHUTDOWN_BUDGET:?}; giving up on stragglers");
    }
    store_cancel.cancel();
    history_cancel.cancel();
    if tokio::time::timeout_at(deadline, subscriber).await.is_err() {
        warn!("store did not close in time");
    }
    if let Some(recorder) = recorder
        && tokio::time::timeout_at(deadline, recorder).await.is_err()
    {
        warn!("history did not close in time");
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
