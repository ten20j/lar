# Lar Phase 0: implementation plan (the spike)

*Companion to [rust-home-hub-plan.md](rust-home-hub-plan.md) (revision 5), called "the main plan" below. Covers Phase 0 only (main plan §6). Drafted 2026-11-07. The work is cut into small, parallel chunks, each one a Sonnet subagent can finish on its own. Nothing has been built yet.*

---

## 1. What Phase 0 delivers

Main plan §6: *"Workspace, release profile, minimal state machine, scheduler, one HTTP plugin. Measure the real footprint on the M1 and a Pi."* Exit: *baseline numbers published; budgets in §3 confirmed or revised.*

Phase 0 builds the thinnest Lar that is **shaped like Phase 1**: every heavy dependency Phase 1 will carry is in the binary and doing real work, so the numbers mean something. Then it measures that binary on the M1 and a Pi, and leaves behind the harness and CI gate that keep the numbers honest from then on.

**It touches nothing in the house.** No HA changes, no device credentials, no cloud accounts. The only outside service is ntfy.sh, which needs no account. HA keeps running everything.

### 1.1 Questions Phase 0 answers

| # | Question | Main plan | Answered by |
|---|---|---|---|
| Q1 | Real binary size, idle memory, idle CPU and startup of a Phase-1-shaped Lar. Are the §3 budgets right? | §3, §6 | W, wave 5 |
| Q2 | `opt-level` `s`, `z` or `3`? | §3 | X1 |
| Q3 | SQLite (`rusqlite`) or `redb`? | §5.1 | X2 |
| Q4 | Which HTTP client and TLS root store? (§5.6 names none) | missing | T, X4 |
| Q5 | Pi build: glibc or static musl? System allocator or mimalloc? | §9 | X3 |
| Q6 | Does the §5.3 `Integration` trait work for streaming plugins and action routing? | §5.3 | §5.4 below, A2, D |
| Q7 | Does the scheduler survive DST, a sleeping Mac and clock jumps? | §4.1, §8 | B1, B2 |
| Q8 | Can `serde-saphyr` read HA-style YAML: tagged triggers, line numbers in errors, `!secret`? | §5.4, §5.6 | C |
| Q9 | Does `panic = "unwind"` really isolate a crashing plugin on the single-threaded runtime? | §3, §5.1 | A2 |

### 1.2 Additions beyond §6's one-line scope, and why

- **A read-only REST API (axum).** axum and hyper's server are a big part of the final binary, so leaving them out would understate the baseline. It's also how tests and the harness see inside Lar.
- **minijinja, rendering one template.** Same reason: Phase 1's automation engine is built on it.
- **A config loader for the §5.4 directory layout.** The YAML stack's size, and the HA-syntax questions in Q8, are cheapest to settle now.
- **Both storage backends.** Main plan §5.1 asks Phase 0 to choose.
- **The CI budget gate.** Main plan §3 says CI enforces the baseline "from then on".

### 1.3 Out of scope

The rest of the §5.2 engine (conditions, `wait_template`, `repeat`, other trigger types); Home Connect, LG and Pushover; web UI pages (except the optional U probe); service install; HA import; Windows; the HomeKit bridge; API authentication (Phase 0 binds to localhost only, and refuses anything else).

---

## 2. Findings from today's checks (2026-11-07)

- **No Rust toolchain on the Mac mini.** `rustc`, `cargo` and `rustup` aren't installed. Installing it comes first (§13).
- **This folder isn't a git repository.** Parallel agents work in git worktrees, so F starts with `git init`.
- **reqwest 0.13's default `rustls` feature uses aws-lc-rs, not ring**, and adds `rustls-platform-verifier`. To keep main plan §3's "rustls with ring, no OpenSSL", Lar uses `default-features = false` with `rustls-no-provider` and installs ring's provider itself (card T). cargo-deny bans aws-lc-rs so this can't creep back.
- **Licenses to allow-list:** `webpki-roots` is CDLA-Permissive-2.0, `ring` is `Apache-2.0 AND ISC`, `argh` is BSD-3-Clause, `minijinja` is Apache-2.0 only. All are compatible with MIT/Apache-2.0.
- **Several key crates are on major versions newer than an agent may remember:** reqwest 0.13, redb 4, minijinja 3, schemars 1, serde-saphyr 2, axum 0.8, rusqlite 0.41, toml 1. Every chunk reads docs.rs for the pinned version before writing code (rule 1).
- `std::fs::File::lock` is stable, so the harness needs no file-locking crate.

---

## 3. How the work is split

### 3.1 Waves

```
Wave 0   F   foundation + contracts (one agent; everything else builds on it)
         │
Wave 1   ├─ A1  state machine + event bus         ├─ E1  SQLite store + writer thread
(10 in   ├─ B1  schedule math (DST)               ├─ E2  redb store
parallel)├─ C   config loader                     ├─ G   REST API
         ├─ D   ntfy plugin + mock ntfy server    ├─ T   HTTP client + TLS
         ├─ H   footprint harness (local)         └─ I   CI, cargo-deny, budgets file
         │
Wave 2   ├─ A2  action registry + supervisor      (needs A1)
         ├─ B2  timer loop + automation runner    (needs B1)
         ├─ J   cross builds + Pi runner          (needs H)
         └─ U   optional: UI cost probe           (needs G)
         │
Wave 3   W   wire up the `lar` binary + end-to-end test (one agent)
         │
Wave 4   X1 opt-level · X2 store · X3 Pi libc/allocator · X4 bloat review
         │
Wave 5   quiet re-measure, 6 h soak on M1 (no Pi), baseline report, main plan updates (main session + Jim)
```

### 3.2 Why this split works for parallel agents

- **Contracts first.** F writes every shared type and trait signature (§5) and creates every file as a compiling stub. After F, no chunk needs another chunk's code to compile, only the frozen signatures.
- **Each file has one owner.** Every card lists the files it owns. Two agents never edit the same file, so merges are conflict-free except for `Cargo.lock` (§3.4).
- **A fake for every boundary.** `FakeBackend`/`fake_ctx`, `FakeClock`, a fake `StateReader`, a fake dispatcher and the mock ntfy server let each chunk test alone.
- **No hidden judgment calls.** Wherever a chunk could make a choice others depend on (DST rules, HA state semantics, JSON shapes, file layout), its card states the answer and gives exact test cases.

### 3.3 Running the agents (orchestrator checklist)

- The main session orchestrates. Each chunk is an `Agent` call with `model: sonnet` and `isolation: worktree`. Its prompt is **§4 (rules) + §5 (contracts) + its card**, and it may read the main plan for background.
- **Run at most 3–4 agents at once on the Mac mini.** It has 8 GB and the HA VM holds about 6 GB. Point every worktree at one shared `CARGO_TARGET_DIR` (for example `~/.cache/lar-target`) and set `CARGO_BUILD_JOBS=4`, so dependencies compile once and builds take turns. Tests use the dev profile; release (LTO) builds happen only in H, W and the X chunks.
- **Agents' shell sandbox rejects `source`, heredocs and `$HOME`,** and `cargo` isn't on PATH in a fresh shell. Every brief gives the literal form: `CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo …`. Agents write files with the Write tool, not heredocs.
- Review each diff against its card before merging. Send fixes back to the **same** agent (`SendMessage`), not a new one.
- After each wave merges, run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `cargo test --workspace --all-features`.
- **No measurements while anything else builds.** The harness lock stops two measurements overlapping; the numbers used for decisions are re-measured in wave 5 on a quiet machine.
- A chunk that needs a contract change stops and reports. The orchestrator decides, edits the contract on `main`, and tells affected agents to rebase.

### 3.4 Cargo.lock

F declares every dependency Phase 0 needs (§5.1), so `Cargo.lock` is complete after F, and chunks don't add crates. If a merge still conflicts on `Cargo.lock`, take `main`'s version and run `cargo check --workspace` to fill in the rest.

---

## 4. Rules for every chunk (paste into every brief)

1. **Read first:** main plan §1, §3 and §5; this document's §2 and §5; your card. Before using any crate from §5.1, read its docs.rs page for the pinned version. Your memory of these APIs may be out of date.
2. **Stay in your files.** Edit only the files your card says you own. If you need a change anywhere else, especially in a §5 contract, don't make it: finish what you can, and put a "contract change request" with the exact diff in your report.
3. **No new dependencies.** Use only `[workspace.dependencies]`. If you truly need another crate, ask in your report and say why.
4. **Lar runs on tokio's single-threaded (`current_thread`) runtime. Never block it:** no file or database I/O, no `std::thread::sleep`, no CPU-heavy loops in async code. Never hold a `std::sync` lock across `.await`. Every long-running loop also waits on cancellation and exits within 1 s of it.
5. **Errors:** no `unwrap()`/`expect()` outside tests unless a comment says why it can't fail. No `unsafe`. Library crates return `thiserror` types; `anyhow` only in the binary, xtask and plugin internals.
6. **Tests are deterministic.** No real network: tests that need it are `#[ignore]` and named `*_live`. Pure timing logic uses `#[tokio::test(start_paused = true)]` with `FakeClock`. Paused time doesn't mix with real sockets (tokio auto-advances the clock while tasks wait on I/O), so socket tests use real time with short timeouts instead. Keep each test's real waiting under 3 s unless your card says otherwise, and never depend on the machine's time zone.
7. **Docs:** a one-line doc comment on every public item. Comments explain *why*, not what.
8. **Done** means all of these pass in your worktree, and then you commit to your branch:
   ```
   cargo fmt --all --check
   cargo clippy -p <your crate> --all-targets --all-features -- -D warnings
   cargo test -p <your crate> --all-features
   ```
9. **Report back** in at most 40 lines: what you built, the files you touched, the number of tests and their result, the exact commands you ran, anything that differs from your card and why, contract change requests, open questions, and any numbers you measured.

---

## 5. Contracts (written by F, frozen once F merges)

The signatures below are binding. F makes them compile, with `todo!()` bodies where another chunk owns the implementation. F may fix compile errors but not change meaning. Pseudocode comments (`/* … */`) show intent, not exact fields.

### 5.1 Workspace dependencies

All with `default-features = false` unless the Features column says "default".

| Crate | Version | Features | Notes |
|---|---|---|---|
| tokio | 1.54 | `rt`, `macros`, `time`, `net`, `signal`, `sync`, `io-util` | `current_thread` only; tests may add `rt-multi-thread` as a dev feature |
| tokio-util | 0.7 | default | `CancellationToken` |
| reqwest | 0.13 | `rustls-no-provider`, `json` | no `http2`, `stream`, `charset` or `system-proxy`; streams are read with `Response::chunk()` |
| rustls | 0.23 | `ring`, `std`, `tls12` | ring provider installed explicitly (T) |
| webpki-roots | 1.0 | | optional, compared with the platform verifier (T, X4) |
| serde | 1 | `derive` | |
| serde_json | 1 | default | |
| serde-saphyr | 2.1 | default | |
| jiff | 0.2 | default | uses the OS time zone database on macOS and Linux |
| minijinja | 3.1 | default for now | X4 trims |
| axum | 0.8 | `http1`, `tokio`, `json` | |
| rusqlite | 0.41 | `bundled` | lar-store feature `sqlite` |
| redb | 4.5 | default | lar-store feature `redb` |
| schemars | 1.2 | `derive` | |
| async-trait | 0.1 | default | `dyn Integration` needs it |
| thiserror | 2 | default | |
| anyhow | 1 | default | |
| tracing | 0.1 | default | |
| tracing-subscriber | 0.3 | `fmt`, `std`, `ansi` | no `env-filter` (it pulls in regex); use `filter::Targets` |
| clap | 4.6 | `std`, `derive`, `help`, `usage`, `error-context` | X4 may swap it for `argh` or `lexopt` |
| rust-embed | 8 | default | only with the optional `ui` feature (U) |
| mimalloc | 0.1 | default | only for X3 |
| *dev:* tower | 0.5 | `util` | axum tests |
| *dev:* tempfile | 3 | default | |
| *dev:* rcgen | 0.14 | default | local TLS server for X1 |
| *xtask only:* toml 1, serde, serde_json, clap, anyhow | | | xtask isn't part of the lar binary |

### 5.2 Crate and file map (who owns what)

This folder becomes the workspace root; the two plan files stay at the top.

```
Cargo.toml  rust-toolchain.toml  .gitignore  .cargo/config.toml
LICENSE-MIT  LICENSE-APACHE                                               [F]
deny.toml  budgets.toml  .github/workflows/ci.yml                         [I]
crates/
  lar-plugin-api/src/  lib.rs types.rs integration.rs ctx.rs testing.rs   [F]
  lar-core/src/        lib.rs clock.rs                                    [F]
                       state.rs bus.rs          tests/state.rs            [A1]
                       http.rs                  tests/http.rs examples/https_get.rs [T]
                       actions.rs backend.rs supervisor.rs
                                                tests/supervisor.rs       [A2]
  lar-config/src/      lib.rs model.rs                                    [F]
                       load.rs secrets.rs       tests/                    [C]
  lar-automation/src/  lib.rs                                             [F]
                       schedule.rs              tests/schedule.rs         [B1]
                       runner.rs template.rs    tests/runner.rs           [B2]
  lar-store/src/       lib.rs conformance.rs                              [F]
                       sqlite.rs writer.rs      tests/sqlite.rs tests/writer.rs
                                                examples/write_latency.rs [E1]
                       redb.rs                  tests/redb.rs             [E2]
  lar-api/src/         lib.rs states.rs         tests/                    [G]
                       ui.rs  assets/                                     [U]
  lar/src/             main.rs (stub from F)                              [F, then W]
                       everything else, tests/e2e.rs                      [W]
plugins/ntfy/          (crate lar-plugin-ntfy)                            [D]
tools/mock-ntfy/       (lib + bin)                                        [D]
xtask/src/             main.rs model.rs                                   [F]
                       size.rs idle.rs startup.rs budgets.rs sample.rs
                                                xtask/tests/              [H]
                       cross.rs remote.rs       xtask/remote/sample.sh    [J]
dev/config/  dev/ci-config/                                               [W]
bench/results/         JSON written by the harness (committed)
bench/findings/        one file per experiment                            [X1–X4]
bench/BASELINE.md      the published baseline                             [wave 5]
```

`lar-config` is new compared with main plan §5.5; it keeps config parsing testable on its own. `lar-platform` and `lar-hap` aren't needed yet. F writes every `lib.rs` with all its `mod` lines, so no chunk touches another chunk's `lib.rs`.

### 5.3 Toolchain and release profiles

`rust-toolchain.toml` pins the exact current stable version (binary size changes between compiler releases, so the baseline names its toolchain; bumping it is a deliberate PR that re-measures), with `rustfmt`, `clippy` and the targets `aarch64-apple-darwin`, `aarch64-unknown-linux-gnu`, `aarch64-unknown-linux-musl`, `armv7-unknown-linux-gnueabihf`, `x86_64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`. Edition 2024. License `MIT OR Apache-2.0`.

```toml
[profile.release]
opt-level = "z"        # chosen by X1 (wave 4)
lto = "fat"
codegen-units = 1
strip = true
panic = "unwind"       # deliberate: a panicking plugin is restarted, not fatal (main plan §3)

[profile.release-o3]
inherits = "release"
opt-level = 3

[profile.release-oz]
inherits = "release"
opt-level = "z"

[profile.bloat]        # cargo-bloat needs symbols
inherits = "release"
strip = false
```

Cargo features (all additive):

| Crate | Features |
|---|---|
| `lar` (bin) | default `["ntfy", "store-sqlite"]`; also `store-redb`, `ui`, `webpki-roots`, `mimalloc` |
| `lar-store` | default `["sqlite"]`; also `redb`, `conformance` |
| `lar-core` | `webpki-roots` |
| `lar-plugin-api` | `testing` |
| `lar-api` | `ui` |

### 5.4 `lar-plugin-api`

This revises main plan §5.3's trait: it adds `run` (the long-running part the supervisor restarts), routes actions by `domain.name` as HA does, and passes the plugin's config file unparsed so the plugin's own errors can name file and line.

```rust
// ---- types.rs ----
pub type Attributes = serde_json::Map<String, serde_json::Value>;

/// "domain.object_id"; each part non-empty, lowercase ASCII letters, digits and '_'.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EntityId(String);
impl EntityId {
    pub fn new(s: impl Into<String>) -> Result<Self, InvalidEntityId>;
    pub fn domain(&self) -> &str;
    pub fn object_id(&self) -> &str;
    pub fn as_str(&self) -> &str;
}

/// One entity's state, shaped like HA's state object.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub entity_id: EntityId,
    pub state: String,                 // at most MAX_STATE_LEN characters
    pub attributes: Attributes,
    pub last_changed: jiff::Timestamp,
    pub last_updated: jiff::Timestamp,
}
pub const MAX_STATE_LEN: usize = 255;  // counted in chars, as HA does
pub const UNAVAILABLE: &str = "unavailable";
pub const UNKNOWN: &str = "unknown";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", content = "reason", rename_all = "snake_case")]
pub enum Health { Ok, Degraded(String), Down(String) }

/// Everything that travels on the event bus.
#[derive(Clone, Debug)]
pub enum Event {
    StateChanged { entity_id: EntityId, old: Option<Arc<State>>, new: Arc<State> },
    PluginHealth { domain: &'static str, health: Health },
    AutomationRan {
        id: String,
        scheduled: Option<jiff::Timestamp>,   // None for "run now"
        started: jiff::Timestamp,
        result: Result<(), String>,
    },
}

pub struct EntityDesc { pub id: EntityId, pub name: Option<String> }
/// An action a plugin handles: domain "notify" + name "ntfy" is `notify.ntfy`.
pub struct ActionDesc { pub domain: String, pub name: String }
#[derive(Clone, Debug)]
pub struct ActionCall { pub domain: String, pub name: String, pub target: Vec<EntityId>, pub data: serde_json::Value }
pub struct Setup { pub entities: Vec<EntityDesc>, pub actions: Vec<ActionDesc> }

/// A plugin's YAML file, unparsed, with `!secret` values already substituted by lar-config.
pub struct PluginConfig { pub path: PathBuf, pub text: String, pub redact: Vec<String> }
impl PluginConfig {
    /// serde-saphyr; the error message includes path:line:column, and every `redact` value
    /// is replaced with `<secret>` (serde errors often quote the offending value).
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T, PluginError>;
}

#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("config: {0}")] Config(String),
    #[error("unknown action {0}")] UnknownAction(String),
    #[error("bad action data: {0}")] BadData(String),
    #[error(transparent)] Other(#[from] anyhow::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error("{0} is not an entity of this plugin")] NotOwned(EntityId),
    #[error("state is longer than 255 characters")] TooLong,
}

// ---- integration.rs ----
#[async_trait]
pub trait Integration: Send + Sync + 'static {
    /// For example "ntfy".
    fn domain(&self) -> &'static str;
    /// Drives validation now and the generated settings form later (main plan §5.4).
    fn config_schema(&self) -> schemars::Schema;
    /// Parse config; declare entities and actions. Must not wait on the network.
    async fn setup(&mut self, ctx: &Ctx, config: &PluginConfig) -> Result<Setup, PluginError>;
    /// Long-running work such as event streams. Runs in its own task; the supervisor restarts it
    /// with backoff if it returns Err or panics. Return Ok(()) only after ctx.cancelled().
    async fn run(&self, ctx: Ctx) -> Result<(), PluginError> {
        ctx.cancelled().await;
        Ok(())
    }
    /// Handle an action declared in Setup. The return value is the action's response data.
    async fn call(&self, ctx: &Ctx, call: ActionCall) -> Result<serde_json::Value, PluginError>;
}

// ---- ctx.rs ----
/// What core gives a plugin. Cheap to clone.
#[derive(Clone)]
pub struct Ctx { /* domain, Arc<dyn CtxBackend>, reqwest::Client, CancellationToken */ }
impl Ctx {
    pub fn new(domain: &'static str, backend: Arc<dyn CtxBackend>, http: reqwest::Client, cancel: CancellationToken) -> Self;
    pub fn domain(&self) -> &'static str;
    pub fn publish(&self, entity: &EntityId, state: impl Into<String>, attributes: Attributes) -> Result<(), PublishError>;
    pub fn set_health(&self, health: Health);
    pub fn http(&self) -> &reqwest::Client;
    pub fn now(&self) -> jiff::Timestamp;
    pub async fn cancelled(&self);
    pub fn is_cancelled(&self) -> bool;
}
/// Implemented by lar-core (A2) and by testing::FakeBackend.
pub trait CtxBackend: Send + Sync + 'static {
    fn publish(&self, domain: &'static str, entity: &EntityId, state: String, attributes: Attributes) -> Result<(), PublishError>;
    fn set_health(&self, domain: &'static str, health: Health);
    fn now(&self) -> jiff::Timestamp;
}

// ---- testing.rs (feature "testing"; F writes it in full) ----
/// Accepts every publish and records it, plus every health change.
pub struct FakeBackend {
    pub published: Mutex<Vec<(EntityId, String, Attributes)>>,
    pub health: Mutex<Vec<Health>>,
    /* now: Mutex<Timestamp>, settable */
}
pub fn fake_ctx(domain: &'static str) -> (Ctx, Arc<FakeBackend>, CancellationToken);
/// Installs ring as the process-wide rustls provider (idempotent) and returns a plain client.
pub fn test_http_client() -> reqwest::Client;
```

### 5.5 `lar-core`

```rust
// ---- lib.rs (F) ----
pub trait StateReader: Send + Sync + 'static {
    fn get(&self, entity_id: &str) -> Option<Arc<State>>;
    /// Sorted by entity_id.
    fn all(&self) -> Vec<Arc<State>>;
}

#[async_trait]
pub trait ActionDispatcher: Send + Sync + 'static {
    async fn call(&self, call: ActionCall) -> Result<serde_json::Value, DispatchError>;
}

#[derive(Debug, thiserror::Error)]
pub enum DispatchError {
    #[error("no plugin handles {0}")] UnknownAction(String),
    #[error("{action} timed out after {secs} s")] Timeout { action: String, secs: u64 },
    #[error("plugin {0} panicked")] Panicked(String),
    #[error(transparent)] Plugin(#[from] PluginError),
}

// ---- clock.rs (F writes it in full; it's short) ----
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> jiff::Timestamp;
    /// Monotonic sleep. Wall time can jump meanwhile (Mac sleep, NTP), so callers re-read now().
    fn sleep(&self, d: std::time::Duration) -> Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
}
pub struct SystemClock;
/// Test clock: now() = base + (paused tokio time elapsed since creation) + total jumps.
/// sleep() is tokio::time::sleep, so start_paused tests run instantly.
pub struct FakeClock { /* base: Timestamp, start: tokio::time::Instant, jump: Mutex<SignedDuration> */ }
impl FakeClock {
    pub fn new(base: jiff::Timestamp) -> Arc<Self>;
    /// Moves the wall clock without moving monotonic time, like a Mac waking up.
    pub fn jump(&self, by: jiff::SignedDuration);
}

// ---- bus.rs, state.rs (A1) ----
#[derive(Clone)]
pub struct Bus { /* broadcast::Sender<Event> */ }
impl Bus {
    pub const CAPACITY: usize = 1024;
    pub fn new() -> Self;
    pub fn send(&self, event: Event);                  // having no receivers is fine
    pub fn subscribe(&self) -> broadcast::Receiver<Event>;
}
pub struct StateMachine { /* RwLock<HashMap<EntityId, Arc<State>>>, Bus, Arc<dyn Clock> */ }
impl StateMachine {
    pub fn new(bus: Bus, clock: Arc<dyn Clock>) -> Self;
    /// Some(new) if anything changed, None if identical. Emits StateChanged.
    pub fn set(&self, id: &EntityId, state: impl Into<String>, attributes: Attributes)
        -> Result<Option<Arc<State>>, PublishError>;
    /// Loads persisted states at startup, without events.
    pub fn restore(&self, states: Vec<State>);
    pub fn mark_unavailable(&self, ids: &[EntityId]);
}
impl StateReader for StateMachine { /* … */ }

// ---- http.rs (T) ----
pub struct HttpOptions { pub connect_timeout: Duration, pub tcp_keepalive: Duration, pub user_agent: String, pub roots: Roots }
pub enum Roots { Platform, #[cfg(feature = "webpki-roots")] Webpki }
impl Default for HttpOptions { /* 10 s, 60 s, "lar/<version>", Roots::Platform */ }
/// Installs ring as the process-wide rustls provider. Idempotent.
pub fn install_crypto_provider();
pub fn client(opts: &HttpOptions) -> Result<reqwest::Client, HttpError>;

// ---- actions.rs, backend.rs, supervisor.rs (A2) ----
pub struct ActionRegistry { /* … */ }        // impl ActionDispatcher
pub struct CoreBackend { /* … */ }           // impl CtxBackend
pub struct SupervisorDeps {
    pub states: Arc<StateMachine>, pub bus: Bus, pub clock: Arc<dyn Clock>,
    pub http: reqwest::Client, pub cancel: CancellationToken,
}
pub struct Supervisor { /* … */ }
impl Supervisor {
    /// Runs every plugin's setup (5 s timeout each) before returning, so the registry is
    /// complete when automations arm. Failed setups are retried in the background.
    pub async fn start(plugins: Vec<(Box<dyn Integration>, PluginConfig)>, deps: SupervisorDeps)
        -> (Supervisor, Arc<ActionRegistry>);
    pub fn health(&self) -> Vec<(&'static str, Health)>;
    /// Cancels, waits up to 5 s, then aborts what's left.
    pub async fn shutdown(self);
}
```

### 5.6 `lar-config`

Directory layout (main plan §5.4):

```
<config dir>/
  lar.yaml                 required
  secrets.yaml             optional, never committed
  plugins/<domain>.yaml    one per enabled plugin; the file stem is the plugin's domain
  automations/<id>.yaml    one automation per file; the file stem must equal its `id`
```

```rust
// ---- model.rs (F) ----
pub struct Config {
    pub dir: PathBuf,
    pub lar: LarConfig,
    pub plugins: BTreeMap<String, PluginConfig>,   // key = domain
    pub automations: Vec<Automation>,
}

#[derive(Deserialize)] #[serde(deny_unknown_fields)]
pub struct LarConfig {
    pub time_zone: Option<String>,                 // IANA name; None = the system's zone
    #[serde(default)] pub api: ApiConfig,          // default listen 127.0.0.1:8124
    #[serde(default)] pub store: StoreConfig,      // default path "lar.db", relative to the config dir
}
pub struct ApiConfig { pub listen: SocketAddr }
pub struct StoreConfig { pub path: PathBuf }

/// HA's current automation syntax (`triggers:` / `trigger:`, `actions:` / `action:`).
#[derive(Deserialize)] #[serde(deny_unknown_fields)]
pub struct Automation {
    pub id: String,
    pub alias: Option<String>,
    pub description: Option<String>,
    pub triggers: Vec<Trigger>,
    pub actions: Vec<ActionStep>,
    #[serde(default)] pub mode: Mode,
}
#[derive(Deserialize)] #[serde(tag = "trigger", rename_all = "snake_case")]
pub enum Trigger {
    Time { at: String, #[serde(default)] weekday: OneOrMany<String> },
}
#[derive(Deserialize)] #[serde(deny_unknown_fields)]
pub struct ActionStep {
    pub action: String,                            // "notify.ntfy"
    #[serde(default)] pub target: Option<Target>,
    #[serde(default)] pub data: serde_json::Map<String, serde_json::Value>,
}
pub struct Target { pub entity_id: OneOrMany<String> }
#[derive(Default)] pub enum Mode { #[default] Single }
#[serde(untagged)] pub enum OneOrMany<T> { One(T), Many(Vec<T>) }   // + into_vec(), Default = empty

/// Display: "path:line:column: message" (line/column omitted when unknown).
pub struct ConfigError { pub path: PathBuf, pub line: Option<usize>, pub column: Option<usize>, pub message: String }
pub struct ConfigErrors(pub Vec<ConfigError>);

// ---- load.rs (C) ----
pub fn load(dir: &Path) -> Result<Config, ConfigErrors>;
```

### 5.7 `lar-store`

```rust
// ---- lib.rs (F) ----
/// Synchronous on purpose: it only runs on the writer thread, never on the async runtime.
pub trait Store: Send + 'static {
    fn load_states(&mut self) -> Result<Vec<State>, StoreError>;
    /// Durable (fsync'd) when it returns: alarm state will live here in Phase 6.
    fn put_state(&mut self, state: &State) -> Result<(), StoreError>;
    fn delete_state(&mut self, id: &EntityId) -> Result<(), StoreError>;
    fn get_kv(&mut self, key: &str) -> Result<Option<Vec<u8>>, StoreError>;
    fn put_kv(&mut self, key: &str, value: &[u8]) -> Result<(), StoreError>;
}
pub enum Backend { #[cfg(feature = "sqlite")] Sqlite, #[cfg(feature = "redb")] Redb }
pub fn open(backend: Backend, path: &Path) -> Result<Box<dyn Store>, StoreError>;

// ---- writer.rs (E1) ----
/// Owns the writer thread. Writes queue in order and never block the caller.
pub struct StoreHandle { /* … */ }
impl StoreHandle {
    pub fn spawn(store: Box<dyn Store>) -> Self;
    pub fn put_state(&self, state: Arc<State>);
    pub fn put_kv(&self, key: String, value: Vec<u8>);
    pub async fn get_kv(&self, key: String) -> Result<Option<Vec<u8>>, StoreError>;
    /// Drains the queue, then closes the store.
    pub async fn close(self) -> Result<(), StoreError>;
}

// ---- conformance.rs (F writes it in full; feature "conformance") ----
/// Seven cases: empty store loads empty; put then load; overwrite keeps one row; delete;
/// kv round trip and missing key = None; data survives drop and reopen; 1,000 states round trip.
pub fn run_all(open: &dyn Fn(&Path) -> Box<dyn Store>);
```

Both backends store each `State` as JSON under its entity id.

### 5.8 The `lar` command line and the xtask harness

```
lar serve --config <dir> [--exit-when-ready]
    stdout gets exactly one line, `READY <ms>`, when automations are live (ms since main() began).
    Logs go to stderr.
    "Live" = config loaded, states restored, scheduler armed, API listening.
    Plugins connect in the background and don't delay READY.
    SIGTERM or Ctrl-C: graceful shutdown, exit 0 within 5 s.
lar check --config <dir>
    Prints one `path:line:column: message` per problem. Exit 0 if valid, 1 if not.
lar --version
```

F's stub prints `READY 0` and then waits for SIGTERM (or exits at once with `--exit-when-ready`), so H can build the harness before W exists.

```
cargo xtask size    [--target T] [--profile P] [--features F] [--no-default-features]
cargo xtask idle    --config <dir> [--duration 10m] [--warmup 60s] [--interval 30s] [--host <ssh alias>] [--target T] [--profile P] [--features F]
cargo xtask startup --config <dir> [--runs 20] [--host <ssh alias>]
cargo xtask cross   --target T [--profile P] [--features F]
cargo xtask budgets <result.json>...      # exit 1 if anything is over budget
```

Every command writes `bench/results/<date>-<host>-<target>-<profile>-<kind>.json` and prints a Markdown table. The schema (`xtask/src/model.rs`, F):

```json
{
  "schema": 1,
  "kind": "size",
  "git": { "rev": "abc1234", "dirty": false },
  "date": "2026-11-08T10:00:00Z",
  "host": { "name": "mac-mini", "os": "macOS 26.1", "arch": "aarch64", "model": "Macmini9,1", "mem_bytes": 8589934592 },
  "build": { "target": "aarch64-apple-darwin", "profile": "release", "features": ["ntfy", "store-sqlite"], "rustc": "rustc 1.xx.0" },
  "size": { "stripped_bytes": 0 },
  "idle": {
    "duration_s": 600,
    "rss_bytes": { "p50": 0, "max": 0, "last": 0 },
    "pss_bytes": null,
    "phys_footprint_bytes": null,
    "cpu_pct_of_one_core": 0.0,
    "threads": 0,
    "wakeups_per_min": 0.0,
    "shutdown_ms": 0
  },
  "startup": { "runs": 20, "ready_ms_p50": 0, "ready_ms_p95": 0, "wall_ms_p50": 0 }
}
```

Only the block that matches `kind` (`size`, `idle` or `startup`) is present. Values the OS can't provide are `null`, never guessed.

---

## 6. Wave 0

### F: Foundation and contracts

- **Owns:** the root files marked [F] in §5.2, every crate's `Cargo.toml`, every [F] source file, and a compiling stub of every other source file.
- **Steps:**
  1. `git init`. `.gitignore`: `target/`, `*.db`, `secrets.yaml`, `/tmp/lar-measure.lock`. First commit: the two plan files.
  2. `rust-toolchain.toml`, workspace `Cargo.toml` (`[workspace.dependencies]` from §5.1, `[workspace.package]`, profiles from §5.3), license files, `.cargo/config.toml` with the alias `xtask = "run --package xtask --"`.
  3. Every crate in §5.2 with its manifest and the features from §5.3. Each crate depends only on what its contracts need (for example `lar-config` → `lar-plugin-api`; `lar-automation` → `lar-core`, `lar-config`).
  4. The contracts in §5.4–§5.8, with `clock.rs`, `testing.rs`, `conformance.rs`, `EntityId` and `PluginConfig::parse` fully implemented.
  5. Every other file in §5.2 exists, declares the public items from §5 with `todo!()` bodies, and compiles. The `lar` stub follows §5.8. `xtask/src/main.rs` parses the five commands and calls stubs.
- **Tests:** `EntityId` (`sensor.ntfy_last_message` is valid; `Sensor.x`, `sensor`, `sensor.`, `.x`, `a.b.c` and `sensor.x-y` are not); `FakeClock` under paused time (advance 10 s → `now()` is 10 s later; `jump(3 h)` → 3 h later with no sleeping); `PluginConfig::parse` errors name the path and line; `fake_ctx` records a publish.
- **Done when:** `cargo check --workspace --all-features --all-targets` passes; F's tests pass; `cargo run -p lar -- serve --config . --exit-when-ready` prints `READY 0`; `cargo xtask --help` lists the five commands; all committed on `main`.
- **Size:** the largest chunk (about 800 lines), but mostly transcribing §5, which is why it suits Sonnet. The orchestrator reviews F's diff closely before wave 1 starts, because everything else builds on it.

---

## 7. Wave 1 (10 chunks in parallel)

### A1: State machine and event bus

- **Owns:** `crates/lar-core/src/state.rs`, `bus.rs`, `crates/lar-core/tests/state.rs`.
- **Build:** `Bus` and `StateMachine` as in §5.5. Store states in a `std::sync::RwLock<HashMap<EntityId, Arc<State>>>`. Send the event before releasing the lock, so two updates to one entity always reach the bus (and the store) in order; `broadcast::send` never blocks.
- **Semantics (HA's; don't change):**

  | Call | Result |
  |---|---|
  | `set` on a new entity | `last_changed = last_updated = now`; event with `old: None` |
  | `set` with the same state and attributes | nothing stored, no event, returns `Ok(None)` |
  | `set` with a different state | both timestamps become now |
  | `set` with the same state, different attributes | `last_updated` = now; `last_changed` unchanged |
  | state longer than 255 characters | `Err(PublishError::TooLong)`; nothing stored |
  | `restore` | inserts as-is, no events |
  | `mark_unavailable` | state `unavailable`, attributes kept; normal `set` rules (no event if already unavailable) |

- **Tests:** every row above; `all()` is sorted; events for one entity arrive in call order; a subscriber that falls more than `CAPACITY` events behind gets `Lagged` (document that subscribers then resync from `all()`); 8 tasks on a multi-thread test runtime, each setting 1,000 different entities, lose nothing.
- **Size:** about 300 lines.

### B1: Schedule math (DST-safe)

- **Owns:** `crates/lar-automation/src/schedule.rs`, `crates/lar-automation/tests/schedule.rs`.
- **Build:**
  ```rust
  pub struct DailyAt { pub time: jiff::civil::Time, pub weekdays: Vec<jiff::civil::Weekday> }  // empty = every day
  impl DailyAt { pub fn parse(at: &str, weekday: &[String]) -> Result<Self, ScheduleError>; }
  /// Earliest instant strictly after `after` when the local clock in `tz` reads `time` on an allowed weekday.
  pub fn next_fire(spec: &DailyAt, tz: &jiff::tz::TimeZone, after: jiff::Timestamp) -> jiff::Timestamp;
  ```
- **Rules (decided; don't change):**
  - Walk local dates starting at `after`'s local date. For each allowed date, turn `date + time` into an instant with jiff's **compatible** disambiguation, and return the first candidate strictly after `after`.
  - So a time inside a spring-forward gap fires once, moved forward by the gap's length (02:30 becomes 03:30 PDT), as RFC 5545 and JavaScript's Temporal do.
  - A time inside a fall-back fold fires once, at its first occurrence. The repeat is never returned.
  - `at` accepts `H:MM`, `HH:MM` and `HH:MM:SS`. Weekdays use HA's `mon` … `sun`. Anything else is an error that quotes the bad value.
- **Exact cases** (`America/Los_Angeles` unless noted; all instants UTC). Every case below, the Santiago gap and the sweep were checked against Python's `zoneinfo` (whose default fold handling matches "compatible") on 2026-11-07, so if a case fails, suspect the code, not the table.

  | # | `at` | weekday | `after` | expected | what it checks |
  |---|---|---|---|---|---|
  | 1 | 00:00 | | 2026-11-07T20:00:00Z | 2026-11-08T08:00:00Z | ordinary day (PST) |
  | 2 | 00:00 | | 2026-11-08T08:00:00Z | 2026-11-09T08:00:00Z | strictly after |
  | 3 | 00:00 | | 2027-03-13T20:00:00Z | 2027-03-14T08:00:00Z | spring-forward day; midnight is still PST |
  | 4 | 00:00 | | 2027-03-14T08:00:00Z | 2027-03-15T07:00:00Z | next fire is 23 h later |
  | 5 | 00:00 | | 2026-10-31T19:00:00Z | 2026-11-01T07:00:00Z | fall-back day; midnight is still PDT |
  | 6 | 00:00 | | 2026-11-01T07:00:00Z | 2026-11-02T08:00:00Z | next fire is 25 h later |
  | 7 | 02:30 | | 2027-03-14T08:00:00Z | 2027-03-14T10:30:00Z | inside the gap, so 03:30 PDT |
  | 8 | 02:30 | | 2027-03-14T10:30:00Z | 2027-03-15T09:30:00Z | back to normal |
  | 9 | 01:30 | | 2026-11-01T07:00:00Z | 2026-11-01T08:30:00Z | first 01:30 (PDT) |
  | 10 | 01:30 | | 2026-11-01T08:30:00Z | 2026-11-02T09:30:00Z | the repeated 01:30 PST (09:30Z on Nov 1) is skipped |
  | 11 | 00:00 | mon | 2026-11-07T20:00:00Z | 2026-11-09T08:00:00Z | Saturday to Monday |
  | 12 | 00:00 | | 2026-12-31T20:00:00Z | 2027-01-01T08:00:00Z | year boundary |
  | 13 | 12:00 | | 2028-02-28T20:00:00Z | 2028-02-29T20:00:00Z | leap day |
  | 14 | 00:00 (zone `UTC`) | | 2026-11-07T23:59:59Z | 2026-11-08T00:00:00Z | trivial zone |

  Plus:
  - **Midnight inside a gap.** Use a zone whose DST gap covers 00:00 (America/Santiago on 2026-09-06 in today's tz database). The test first asserts with jiff that 00:00 on the chosen date really is in a gap, so a time zone database change fails loudly instead of silently testing nothing. Then it asserts the trigger fires exactly once that day, at 01:00 local.
  - **A sweep.** For every day of 2026–2028 in `America/Los_Angeles`, `America/Santiago` and `Australia/Lord_Howe` (a 30-minute DST shift), at 00:00, 01:30 and 02:30: exactly one fire per local date, and consecutive fires 22–26 h apart.
- **Size:** about 250 lines, mostly tests.

### C: Config loader

- **Owns:** `crates/lar-config/src/load.rs`, `secrets.rs`, `crates/lar-config/tests/` (with `tests/fixtures/`).
- **Build:** `load(dir)` as in §5.6.
  - Read `lar.yaml` (required), every `plugins/*.yaml` (kept as text in `PluginConfig`, not parsed here) and every `automations/*.yaml`. Ignore other files.
  - Collect **every** error before returning, each with its path and, where serde-saphyr provides them, line and column.
  - Check that: `time_zone` is a real IANA zone (`jiff::tz::TimeZone::get`); each automation `id` matches `[a-z0-9_]+`, equals its file stem and is unique; each `action` looks like `domain.name`; each automation has at least one trigger and one action; plugin file stems match `[a-z0-9_]+`.
  - Leave parsing trigger times to `lar-automation`; `lar check` runs both.
- **Spike questions (report what you find; if an approach still fails after a few honest attempts, write down why and move on):**
  1. Does serde-saphyr handle the internally tagged `Trigger` enum? If it can't, propose the smallest model change.
  2. Do its errors carry line and column? Paste one real error message into your report.
  3. **`!secret`.** Can Lar resolve HA's `!secret name` tag (value from `secrets.yaml`)? Try, in order: (a) any tag hook serde-saphyr offers; (b) a text pre-pass that swaps `!secret name` for the YAML-quoted value without changing line numbers. Implement (a) or (b) in `secrets.rs` if it comes out clean, and apply it to `lar.yaml`, automation files and `PluginConfig.text`. Secret values must never appear in error messages or logs, and a test must prove it. If neither works, report that and leave secrets out of Phase 0.
- **Fixtures:** `valid/` (the shape of W's dev config, including a secret), `bad_yaml/`, `unknown_field/`, `dup_id/`, `id_mismatch/`, `bad_tz/`, `missing_lar_yaml/`, and `two_errors/` (both must be reported).
- **Size:** about 400 lines.

### D: ntfy plugin and mock ntfy server

- **Owns:** `plugins/ntfy/**`, `tools/mock-ntfy/**`.
- **Why ntfy:** it needs no account, and it exercises both patterns Phase 1 needs: an outbound HTTPS POST (like Pushover) and a long-lived event stream that has to notice when it goes stale (like Home Connect, whose stale connections are why HA's midnight automation reloads it today).
- **Config** (`plugins/ntfy.yaml`; the struct derives `JsonSchema`):
  ```yaml
  server: https://ntfy.sh     # default
  topic: lar-p0-xxxxxxxx      # required
  subscribe: true             # default
  idle_timeout_secs: 120      # default; reconnect if nothing (keepalives included) arrives for this long
  ```
- **Entity:** `sensor.ntfy_last_message`. Its state is the message text cut to 255 **characters**, never splitting a UTF-8 character. Attributes: `title`, `priority`, `tags`, `ntfy_id`, `time` (RFC 3339).
- **Action `notify.ntfy`:** data `message` (required), `title`, `priority` (1–5), `tags` (list). Publish as JSON (`POST {server}` with `{"topic", "message", "title", "priority", "tags"}`). Return ntfy's response JSON. A non-2xx reply becomes an error with the status and the first 200 characters of the body.
- **Stream (`run`):** `GET {server}/{topic}/json`, read with `Response::chunk()`, split on newlines, parse each line. `open` → health Ok; `keepalive` → nothing (no state writes while idle); `message` → update the sensor; other events → ignore. A line that isn't valid JSON → `warn!` and carry on.
  - Reconnect when the stream ends, fails, or is silent for longer than `idle_timeout_secs`. Reconnect with `since=<last message id>` so nothing is missed (the first connection has no `since`).
  - Back off 1 s, 2 s, 4 s … up to 5 min, ±20 % jitter, and reset after a connection has stayed up for 60 s. Health is `Degraded("reconnecting")` while waiting. Make the backoff base adjustable inside the crate (not in YAML) so tests run fast.
  - Leave `run` within 1 s of `ctx.cancelled()`.
- **mock-ntfy** (`tools/mock-ntfy`, a library plus a small binary, plain HTTP, axum): accepts JSON publishes and fans them out to `/{topic}/json` subscribers; sends `open`, then keepalives at a set interval; honours `since=<id>`; has test hooks to drop every stream, go silent, and answer publishes with 500. The binary, `mock-ntfy --listen 127.0.0.1:18080 --keepalive-secs 45`, prints `LISTENING <addr>`. D's tests, W's end-to-end test and CI's footprint job all use it.
- **Tests** (against mock-ntfy, real time, short timeouts; see rule 6):
  1. a publish sends the right JSON and returns the id;
  2. a published message comes back on the stream and sets the sensor with every attribute;
  3. keepalives don't publish anything;
  4. a bad line is skipped;
  5. a dropped stream reconnects with `since=<last id>`, and a message sent during the gap still arrives;
  6. a silent stream reconnects after `idle_timeout_secs`;
  7. a 500 on publish becomes an error that includes the status;
  8. a 300-character message with multibyte characters gives a state of exactly 255 characters;
  9. cancellation ends `run` within 1 s;
  10. `publish_and_receive_live` (`#[ignore]`) against the real ntfy.sh.
- **Size:** about 600 lines, the biggest wave 1 card. If the agent struggles, split it into D1 (plugin) and D2 (mock).

### E1: SQLite store and writer thread

- **Owns:** `crates/lar-store/src/sqlite.rs`, `writer.rs`, `crates/lar-store/tests/sqlite.rs`, `tests/writer.rs`, `examples/write_latency.rs`.
- **Build:**
  - `SqliteStore`: `PRAGMA journal_mode=WAL`, `synchronous=FULL` (alarm state must survive a power cut), `busy_timeout=5000`. Tables `states(entity_id TEXT PRIMARY KEY, json TEXT NOT NULL)` and `kv(key TEXT PRIMARY KEY, value BLOB NOT NULL)`. `PRAGMA user_version = 1` for future migrations. Each `put_*` is one transaction.
  - `StoreHandle` (`writer.rs`): one named OS thread (`lar-store`) fed by a `std::sync::mpsc` channel. Requests that need an answer (`get_kv`, `close`) carry a `tokio::sync::oneshot`. Writes happen in order. A failed write is logged with `error!` and counted; it never kills the thread.
  - `examples/write_latency.rs --backend sqlite|redb --count 1000 --path <file>`: prints p50/p99 `put_state` latency. X2 runs it on the Pi.
- **Tests:** the conformance suite on SQLite; 1,000 queued writes, then close and reopen, and the last value wins; `close` drains the queue; a write error (read-only file) is reported and the thread keeps running.
- **Report:** p50/p99 from `write_latency` on the Mac (release build).
- **Size:** about 350 lines.

### E2: redb store

- **Owns:** `crates/lar-store/src/redb.rs`, `crates/lar-store/tests/redb.rs`.
- **Build:** `RedbStore` with tables `states` (`&str` → `&[u8]` JSON) and `kv` (`&str` → `&[u8]`). Each write is its own transaction, committed with immediate durability. redb 4's API differs from older versions; read docs.rs first.
- **Tests:** the conformance suite on redb; opening a file that isn't a redb database gives a clear error.
- **Size:** about 150 lines.

### G: REST API (read-only)

- **Owns:** `crates/lar-api/src/lib.rs`, `states.rs`, `crates/lar-api/tests/`.
- **Build:**
  ```rust
  pub fn router(states: Arc<dyn StateReader>) -> axum::Router;
  /// Binds, starts serving in a spawned task, and returns once listening.
  /// Refuses any non-loopback address: Phase 0 has no authentication.
  pub async fn serve(listen: SocketAddr, router: axum::Router, cancel: CancellationToken) -> Result<BoundServer, ApiError>;
  pub struct BoundServer { pub local_addr: SocketAddr, /* task handle */ }
  ```
  HA's response shapes:

  | Route | Response |
  |---|---|
  | `GET /api/` | `200 {"message": "API running."}` |
  | `GET /api/states` | `200`, an array sorted by `entity_id`; each item has `entity_id`, `state`, `attributes`, `last_changed`, `last_updated` (RFC 3339, UTC) |
  | `GET /api/states/{entity_id}` | `200` with one state, or `404 {"message": "Entity not found."}` |

  Everything else is 404. axum 0.8 writes path parameters as `/{entity_id}`.
- **Tests:** every route via `tower::ServiceExt::oneshot` with a fake `StateReader`; exact field names and timestamp format; `serve` refuses `0.0.0.0` and a LAN address; `serve` on `127.0.0.1:0` reports the real port and stops on cancel.
- **Size:** about 200 lines.

### T: HTTP client and TLS

- **Owns:** `crates/lar-core/src/http.rs`, `crates/lar-core/tests/http.rs`, `crates/lar-core/examples/https_get.rs`.
- **Build:** `install_crypto_provider()` and `client()` as in §5.5. rustls with the **ring** provider, set explicitly; HTTP/1.1 only; connect timeout; TCP keepalive (it lets long-lived streams notice a dead peer even when nothing is being sent); user agent `lar/<version>`; no default request timeout (streams are long-lived; callers set timeouts per request). Roots: the platform verifier by default, `webpki-roots` behind the cargo feature.
- **Checks to report:**
  1. `cargo tree -p lar-core -e normal -i aws-lc-rs` and `-i openssl-sys` both find nothing. If aws-lc-rs still sneaks in, find which feature pulls it.
  2. The stripped release size of `examples/https_get.rs` with platform roots and with webpki roots, on macOS.
  3. Whether the platform verifier works on Linux with no CA bundle installed, as in a `FROM scratch` container (main plan §9). Test it if Docker is available; otherwise reason from the crate docs and say which you did. If it can't work there, that argues for webpki-roots on Linux.
- **Tests:** the client builds; calling `install_crypto_provider` twice is fine; `https_get_live` (`#[ignore]`) fetches `https://ntfy.sh/v1/health`.
- **Size:** about 150 lines.

### H: Footprint harness (local)

- **Owns:** `xtask/src/size.rs`, `idle.rs`, `startup.rs`, `budgets.rs`, `sample.rs`, `xtask/tests/` (with captured tool output in `xtask/tests/fixtures/`).
- **Build** the `size`, `idle`, `startup` and `budgets` commands from §5.8, writing §5.8's JSON:
  - `size`: build with the given target, profile and features; record the stripped binary's size. If `cargo-bloat` is installed, also save `cargo bloat --profile bloat --crates -n 25` next to the JSON.
  - `idle`: start `lar serve`, wait for `READY`, warm up, sample at each interval from outside the process, then send SIGTERM and time the shutdown.
    - Linux: `/proc/<pid>/status` (`VmRSS`, `Threads`, and `voluntary_ctxt_switches` as the wakeup count), `/proc/<pid>/smaps_rollup` (`Pss`), `/proc/<pid>/stat` (`utime` + `stime`, with the tick rate from `getconf CLK_TCK`).
    - macOS: `ps -o rss=,time= -p <pid>`; the `footprint` tool for phys_footprint; `top -l 2 -pid <pid> -stats pid,idlew,th` for idle wakeups and threads. Check each tool's `man` page for the exact flags. Parse defensively and record `null` rather than guess.
  - `startup`: run `lar serve --exit-when-ready` N times; record the `READY` ms and the wall time from spawn to exit.
  - `budgets`: compare results with `budgets.toml` (format in card I) and exit 1 with a readable table if anything is over.
  - Hold `/tmp/lar-measure.lock` (via `std::fs::File::lock`) during `idle` and `startup`, so parallel agents take turns.
  - When `--host` is given, call `crate::remote::idle` / `crate::remote::startup` (stubs in J's `remote.rs`) instead of measuring locally. Don't edit `remote.rs` or `main.rs`.
  - Find built binaries through `cargo metadata`'s `target_directory`, so a shared `CARGO_TARGET_DIR` works.
- **Tests:** parsers against captured output from both operating systems; budget comparisons (under, over, ratchet with a zero baseline skipped); an end-to-end `idle --duration 5s --warmup 1s --interval 1s` against F's stub `lar`.
- **Size:** about 500 lines.

### I: CI, license checks and the budgets file

- **Owns:** `.github/workflows/ci.yml`, `deny.toml`, `budgets.toml`.
- **Build:**
  - `deny.toml`. Allowed licenses: `MIT`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `Unicode-3.0`, `Unlicense`, `CDLA-Permissive-2.0`. Anything else fails (main plan §10: no GPL code). Banned crates: `openssl`, `openssl-sys`, `native-tls`, `aws-lc-rs`, `aws-lc-sys` (main plan §3: rustls with ring, no OpenSSL). Advisories on.
  - `budgets.toml`:
    ```toml
    # Ceilings from main plan §3. They apply to Jim's full plugin set; Phase 0's binary sits well below.
    [ceiling]
    binary_bytes = 15_000_000
    idle_rss_bytes = 20_000_000
    idle_cpu_pct_of_one_core = 0.5
    ready_ms = 1000

    # A PR that grows a measured number by more than this must update its [baseline] in the same PR,
    # so growth is always a visible, reviewed decision.
    [ratchet]
    max_growth_pct = 3

    # Filled in during wave 5, for the default features and the release profile.
    # 0 means not measured yet, and the ratchet skips it.
    [baseline."x86_64-unknown-linux-gnu"]
    binary_bytes = 0
    idle_rss_bytes = 0
    # … one table per target in §5.3
    ```
  - `ci.yml` jobs:
    - `lint`: fmt and clippy with `-D warnings`.
    - `test`: ubuntu-latest and macos-latest, `--all-features`.
    - `deny`: `cargo deny check`.
    - `cross`: cargo-zigbuild for `aarch64-unknown-linux-gnu`, `aarch64-unknown-linux-musl`, `armv7-unknown-linux-gnueabihf` and `x86_64-unknown-linux-musl`; `cargo xtask size` for each; upload the JSON.
    - `footprint` (ubuntu): start `mock-ntfy --listen 127.0.0.1:18080`, then `cargo xtask idle --duration 60s --config dev/ci-config` and `cargo xtask startup --config dev/ci-config`, then `cargo xtask budgets` on the result files this job just wrote (not the committed history in `bench/results/`); write the table to the job summary.
    - Cache with `Swatinem/rust-cache`.
  - The `footprint` job goes green only after W adds `dev/ci-config` in wave 3.
- **Done when:** `cargo deny check` passes locally, and `actionlint` passes if it's installed. The workflow first runs for real once the GitHub repo exists (§13).
- **Size:** about 200 lines of YAML and TOML.

---

## 8. Wave 2 (4 chunks in parallel)

### A2: Action registry, plugin backend, supervisor

- **Needs:** A1 merged.
- **Owns:** `crates/lar-core/src/actions.rs`, `backend.rs`, `supervisor.rs`, `crates/lar-core/tests/supervisor.rs` (test plugins in `tests/support/`).
- **Build** as in §5.5:
  - `CoreBackend`: `publish` succeeds only for entities the plugin declared in `setup` (otherwise `NotOwned`), then calls `StateMachine::set`. `set_health` records the health and emits `PluginHealth` when it changes.
  - `Supervisor::start`: run each plugin's `setup` with a 5 s timeout. On success, register its entities (state `unknown` unless one was restored) and its actions; a second plugin claiming an existing action name is an error. On failure, mark the plugin `Down` and retry setup in the background with backoff. Then spawn `run` in its own task. If it returns `Err` or panics (`JoinError::is_panic`): log it, set `Down`, mark its entities `unavailable`, wait (1 s, doubling, up to 5 min; reset after 10 min healthy), and start `run` again.
  - `ActionRegistry::call`: look up `domain.name`, then run the plugin's `call` in a spawned task with a 30 s timeout, so a panic or a hang becomes a `DispatchError`, never a crash.
  - `shutdown`: cancel, wait up to 5 s for every `run` task, then abort the rest.
- **Tests** with small test plugins:
  1. a plugin whose `run` panics is restarted with growing delays, its entities are `unavailable` in between, and the test process carries on;
  2. a failing `setup` is retried;
  3. calls reach the right plugin; an unknown action gives `UnknownAction`;
  4. a panicking `call` gives `Panicked`, and the next call to that plugin works;
  5. a hanging `call` gives `Timeout` (paused time);
  6. publishing an undeclared entity gives `NotOwned`;
  7. shutdown takes under 1 s for a well-behaved plugin and aborts a stuck one after 5 s.
- **Size:** about 500 lines.

### B2: Timer loop and automation runner

- **Needs:** B1 merged.
- **Owns:** `crates/lar-automation/src/runner.rs`, `template.rs`, `crates/lar-automation/tests/runner.rs`.
- **Build:**
  ```rust
  pub struct RunnerDeps {
      pub clock: Arc<dyn Clock>, pub tz: jiff::tz::TimeZone,
      pub dispatcher: Arc<dyn ActionDispatcher>, pub bus: Bus, pub cancel: CancellationToken,
  }
  pub struct Runner { /* … */ }
  impl Runner {
      /// Used by `lar check`.
      pub fn validate(automations: &[Automation]) -> Result<(), Vec<String>>;
      /// Every timer is armed when this returns.
      pub fn start(automations: Vec<Automation>, deps: RunnerDeps) -> Result<Runner, Vec<String>>;
      pub async fn run_now(&self, id: &str) -> Result<(), RunError>;
      pub fn next_fires(&self) -> Vec<(String, jiff::Timestamp)>;
  }
  ```
  - **Timer loop** (one task per automation): `deadline = next_fire(…)`. Then loop: read `clock.now()`; if the deadline has passed, stop waiting; otherwise `clock.sleep(min(deadline − now, 5 min))`. Re-reading the wall clock at least every 5 minutes means a sleeping Mac, an NTP step or a manual clock change can delay a run by 5 minutes at most. (Rust's monotonic clock on macOS doesn't advance while the Mac sleeps.)
  - **Late or missed:** woken up to 30 min after the deadline → run now, and log how late. Later than that → don't run; log `missed`, emit `AutomationRan` with an error, and compute the next deadline from now. Never run twice for one deadline. This in-process window is the start of main plan §8's catch-up; keeping it across restarts is Phase 1.
  - With several triggers, the earliest deadline wins.
  - **Mode `single`:** if a run is still going when the next one is due, skip the new one with a warning.
  - **Running:** for each step in order, render every string inside `data` with minijinja (recursively; non-strings unchanged), split `action` at the first `.`, and call the dispatcher. Stop at the first error. Emit `AutomationRan` with the scheduled time, start time and result.
  - **Templates (`template.rs`):** one shared `minijinja::Environment` with `UndefinedBehavior::Strict` (a typo should fail loudly, not send an empty alert). Globals: `now()` (RFC 3339 string in the home time zone) and, per run, `trigger` (`trigger.platform = "time"`, `trigger.now`). Phase 1 grows this into HA's helpers.
- **Tests** (paused time, `FakeClock`, a fake dispatcher that records calls):
  1. fires at the deadline, then again 24 h later;
  2. the wall clock jumps 3 h past a deadline → `missed`, no run, and the next day still fires;
  3. a jump 10 min past → exactly one late run;
  4. a jump 1 h backward after arming → no early run, it fires when the wall clock reaches the deadline, and never twice;
  5. a template renders `now()` and `trigger.platform`; an undefined variable fails the run;
  6. a dispatcher error stops the remaining steps and is reported;
  7. `single` mode skips an overlapping run;
  8. `run_now` runs at once and doesn't disturb the schedule;
  9. cancellation stops every timer task.
- **Size:** about 450 lines.

### J: Cross builds and the Pi runner

- **Needs:** H merged; Jim's Pi for the live check (§13).
- **Owns:** `xtask/src/cross.rs`, `remote.rs`, `xtask/remote/sample.sh`.
- **Build:**
  - `cross`: `cargo zigbuild` for a target. For glibc targets, pin the Pi OS's glibc version (check with `ldd --version` on the Pi; Raspberry Pi OS Bookworm has 2.36), as in `aarch64-unknown-linux-gnu.2.36`. Then record the size as `size` does.
  - `idle --host <alias>` and `startup --host <alias>`: copy the binary, the config dir and `sample.sh` to `~/lar-bench/` with `scp`; run with `ssh`. `sample.sh` (POSIX `sh` and `awk`, no bash) starts `lar`, waits for `READY`, samples `/proc` the same way H's Linux sampler does, and prints one line per sample; xtask parses the lines into the same JSON. Record the Pi's model (`/proc/device-tree/model`), OS (`/etc/os-release`), kernel and memory.
  - Never leave `lar` running on the Pi, even if the ssh session drops (`trap` in `sample.sh`, plus killing any leftover at the start of the next run).
- **Tests:** the parser for `sample.sh` output; `sh -n`, plus `shellcheck` if installed. macOS has no `/proc`, so the live check is a manual run on the Pi.
- **Size:** about 300 lines.

### U (optional): UI cost probe

- **Needs:** G merged.
- **Owns:** `crates/lar-api/src/ui.rs`, `crates/lar-api/assets/`.
- **Build:** behind the `ui` feature, `GET /` renders one minijinja template listing entities and plugin health, with a vendored, minified htmx served from the binary by rust-embed. No JavaScript framework and no build step (main plan §5.4). Check htmx's license and record it.
- **Measure:** `cargo xtask size` with and without `ui`, and report the difference. Main plan §5.4 expects "a few hundred KB, to be measured".
- **Size:** about 150 lines plus the htmx file.

---

## 9. Wave 3

### W: Wire up the `lar` binary, plus the end-to-end test

- **Owns:** `crates/lar/src/**`, `crates/lar/tests/e2e.rs`, `dev/config/**`, `dev/ci-config/**`.
- **Build `lar serve`** in this order:
  1. Take `Instant::now()` first thing in `main`; parse the command line (clap).
  2. Log to stderr with `tracing-subscriber`'s `fmt` layer and a `Targets` filter read from `LAR_LOG` (default `info`).
  3. `lar_core::http::install_crypto_provider()`.
  4. Build a `current_thread` tokio runtime with `enable_all`.
  5. Load the config and run `Runner::validate`. On any error, print them all and exit 1.
  6. Open the store (backend chosen by the `store-*` feature; a relative path resolves against the config dir), `load_states`, `StateMachine::restore`, then `StoreHandle::spawn`.
  7. Spawn the store subscriber: every `StateChanged` → `StoreHandle::put_state`; on `Lagged`, re-save every state from `all()`.
  8. Build the HTTP client; `Supervisor::start` with the compiled-in plugins (`#[cfg(feature = "ntfy")]`).
  9. `Runner::start`; `lar_api::serve` on `api.listen`.
  10. Print `READY <ms>` to stdout and flush. With `--exit-when-ready`, shut down now.
  11. On SIGTERM or Ctrl-C: cancel; stop the runner, supervisor and API; `StoreHandle::close()`; exit 0, all within 5 s.
  - The `mimalloc` feature sets the global allocator (for X3).
- **`lar check`:** load, validate, print problems, exit 0 or 1.
- **Configs:**
  - `dev/config/`: `lar.yaml` (Jim's time zone from §13, API on `127.0.0.1:8124`), `plugins/ntfy.yaml` (real ntfy.sh; topic from `secrets.yaml` if C made `!secret` work, otherwise from a gitignored file), and `automations/spike_tick.yaml`:
    ```yaml
    id: spike_tick
    alias: Phase 0 midnight tick
    triggers:
      - trigger: time
        at: "00:00:00"
    actions:
      - action: notify.ntfy
        data:
          title: Lar
          message: "Midnight tick at {{ now() }}"
    ```
  - `dev/ci-config/`: the same shape, pointed at `mock-ntfy` on `http://127.0.0.1:18080`.
- **End-to-end test** (`tests/e2e.rs`, real time, under 30 s):
  1. Start mock-ntfy in-process. Write a temp config whose `time_zone` is fixed (so the machine's zone doesn't matter) and whose trigger is 3 s from now in that zone.
  2. Run the real binary (`env!("CARGO_BIN_EXE_lar")`) and wait for `READY`.
  3. Assert the mock receives the publish with the rendered message, and `GET /api/states/sensor.ntfy_last_message` shows it (it came back over the stream).
  4. SIGTERM; assert exit 0 within 5 s.
  5. Start again; assert the sensor's last message is there at `READY`, restored from the store.
  6. `lar check` on a broken config exits 1 and prints `path:line`.
- **Then:** first numbers on the Mac (`cargo xtask size`; `cargo xtask idle --duration 5m --config dev/config`), included in the report. These aren't the baseline yet.
- **Size:** about 400 lines.

---

## 10. Wave 4: experiments (parallel builds; measurements take turns)

Each experiment is one agent on its own branch. It writes `bench/findings/X<n>-<topic>.md` with what it measured, the numbers (pointing at the result JSON), a recommendation under the rule below, and a patch if code or config should change. The orchestrator decides and applies. Experiment agents do all their builds first, then measure under the harness lock. Their numbers guide; wave 5 re-measures the winner on a quiet machine.

| | Question | Measure | Default rule (the orchestrator can override) |
|---|---|---|---|
| X1 | `opt-level` `s`, `z` or `3` | size; startup; a TLS bench (`crates/lar-core/examples/tls_bench.rs`: 20 handshakes against a local rustls server with rcgen certificates); on the Mac and the Pi | Keep `s`. Switch to `z` if it's ≥ 8 % smaller and nothing is > 15 % slower. Switch to `3` only if something is > 30 % faster on the Pi. |
| X2 | SQLite or redb | binary difference; idle RSS difference; `write_latency` p50/p99 on the Mac's SSD and the Pi's SD card; a crash test (`kill -9` at random moments during a write loop, 100 times, then open the store and check the last acknowledged write is there) | SQLite, unless redb saves > 1 MB of binary or > 1 MB of RSS: the `sqlite3` CLI makes it inspectable, and SQL suits Phase 1's run history and traces. Whichever wins must pass the crash test. |
| X3 | Pi build: glibc or static musl; system allocator or mimalloc | idle RSS, size and startup on the Pi for `aarch64-gnu`, `aarch64-musl` and `aarch64-musl` + mimalloc (plus `armv7` if the Pi runs a 32-bit OS) | Prefer static musl (simplest to ship) unless its idle RSS is > 1 MB worse or its startup > 2× slower. Add mimalloc only if it fixes a measured problem. |
| X4 | What's big, and can it shrink? | `cargo bloat --crates` on the Mac build. For any crate over 300 KB with a lighter option, build the swap and measure it: clap → argh or lexopt; minijinja features; platform verifier → webpki-roots; axum features | Recommend swaps that save > 200 KB each without losing anything Phase 1 needs. List them; don't merge them. |

> **Wave 4 decisions (2026-11-07; findings in `bench/findings/`):**
> - **X1:** `opt-level = "z"` (−21% on macOS, −8.5% on aarch64 Linux; TLS handshake +10%, startup unchanged).
> - **X2:** keep SQLite (redb saves 0.5 MB binary, 0.05 MB RSS: under the 1 MB bar; both pass 100 crash kills).
> - **X3 (size only, no Linux host):** Linux ships as static musl with `webpki-roots`, system allocator. Runtime checks still owed.
> - **X4:** trim the bundled SQLite via `LIBSQLITE3_FLAGS` (−327 KB) and serde-saphyr `deserialize` only (−48 KB). Not taken: clap → lexopt (−178 KB) and minijinja trimming (−97 KB), both under the 200 KB bar and both costing Phase 1 something.
> - Together: the macOS release binary went from 5.93 MB to **4.37 MB**.

Each X agent owns only its findings file, plus new files it creates (for example `examples/tls_bench.rs` for X1 and `crates/lar-store/examples/crash_loop.rs` for X2).

---

## 11. Wave 5: quiet measurement, soak, report (main session with Jim)

1. **Re-measure** the chosen build on a quiet machine (nothing else building): size, startup and a 10-minute idle, on the Mac and the Pi.
2. **Soak (6 h, shortened from 24 h by Jim on 2026-11-07)** on the Mac (the Pi half is skipped: there is no Pi), with the real `dev/config` (ntfy.sh, with the topic on Jim's phone). Sample every 5 minutes from outside the process (`cargo xtask idle --config dev/config --duration 6h --interval 5m`, started in the evening so the run crosses midnight PST; adding `--host pi` for the Pi, run in the background). Partway through, on the Pi only, take its network down for 3 minutes in a way that survives the ssh session dropping:
   ```bash
   sudo setsid sh -c 'ip link set wlan0 down; sleep 180; ip link set wlan0 up' >/dev/null 2>&1 &
   ```
   (Use `eth0` if the Pi is wired.)
   **Pass:** RSS at 6 h is within 10 % of RSS at 1 h, with no upward trend; the midnight tick fired once, at 00:00:00 ± 1 s, on each host and reached Jim's phone; the ntfy stream reconnected after the outage without losing a message; the log shows no unexpected plugin restarts.
3. **Write `bench/BASELINE.md`:** every §3 metric per host against its target; build settings and toolchain; the 15 biggest crates; the soak's samples as CSV; each decision with its numbers.
4. **Update the main plan:** §3 (add a measured column; confirm or revise each target; record the opt-level choice), §5.1 (store choice), §5.3 (the revised `Integration` trait from §5.4 here), §5.5 (add `lar-config`), §5.6 (add the HTTP client row, reqwest 0.13 with `rustls-no-provider` + ring, plus any X4 swaps).
5. **Lock the gate:** fill the `budgets.toml` baselines, then prove the gate works with a throwaway PR that adds a heavy dependency and watch CI fail.

---

## 12. Exit checklist

*Status 2026-11-08: Phase 0 is done. CI is live on `ten20j/lar` (private). What's left needs hardware: an ARM Linux host or a Pi.*

- [x] Every wave merged. `cargo test --workspace --all-features` passes on macOS and Linux in CI ([run 42475307009](https://github.com/ten20j/lar/actions/runs/42475307009)), with clippy, `cargo deny` and all four cross builds green.
- [x] `bench/BASELINE.md` committed. The README link waits for the repo to go public.
- [x] Each of Q1–Q9 (§1.1) has an answer recorded: Q1 in main plan §3 and `BASELINE.md`, Q2–Q9 in `BASELINE.md`'s decision table.
- [x] Main plan §3 budgets confirmed, with numbers: all unchanged, measured column added.
- [x] The 6-hour soak (crossing midnight) passed on the Mac: RSS fell from a 10.1 MB peak to 6.7 MB, and the tick fired once at 00:00:00. The Pi soak is skipped: there is no Pi. Not proven: plugin restarts (stderr wasn't kept) and phone delivery: Jim got no notification even though ntfy.sh stored the message, probably because the phone wasn't subscribed to the topic.
- [x] Main plan §3's "measured after 24 h of uptime" is reworded to match the 6 h soak; longer-run behaviour is watched during Phase 1's first week.
- [x] CI proven to fail an over-budget PR: the throwaway [ten20j/lar#1](https://github.com/ten20j/lar/pull/1) pulled in the full `regex` engine, and the `footprint` job failed both ratchets: binary 6.88 MB against a 5.88 MB limit, and idle RSS 8.61 MB against 7.89 MB. Closed unmerged. Baselines come from CI's first run.
- [x] The main plan says the "runs on a Pi Zero 2 W" claim (§3) is still untested.

**Carried into Phase 1:**
- Make `xtask idle` keep every sample (CSV) and `lar`'s stderr, so a soak can show the RSS curve and prove there were no restarts.
- Find out why macOS wakeups read 0 in one run and 624 per min in another.
- Run on ARM Linux, then a Pi, and test durability through a real power cut.
- Bump `actions/checkout` and `actions/upload-artifact` past v4 (GitHub warns they target the deprecated Node 20).

---

## 13. What Jim needs to provide

> **Answers so far (2026-11-07):** Rust is installed and the Xcode license accepted. Time zone: PST (`America/Los_Angeles`). **No Raspberry Pi**: card J's live runs, experiment X3's runtime numbers and the Pi half of the soak can't run, so Linux targets are measured by size only (cross-built) and the Pi Zero 2 W claim stays untested. zig and cargo-zigbuild: approved. GitHub repo: later, so CI is written but hasn't run.

**Before wave 0**
- **Install Rust** (it isn't on the Mac mini yet), using the official installer:
  ```bash
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  ```
- **Your home time zone** for the dev config (HA's `time_zone` setting).
- **OK to `git init` this folder** and build the code here.

**Before wave 2 (J), and for waves 4–5**
- **A Raspberry Pi** on the home network. Which model do you have? A Zero 2 W is ideal, since it's §3's minimum hardware. Raspberry Pi OS Lite 64-bit, with key-based SSH through an alias such as `ssh pi`.
- **Build tools**, installed when first needed:
  ```bash
  brew install zig
  ```
  ```bash
  cargo install --locked cargo-zigbuild cargo-bloat cargo-deny
  ```

**Before CI can run (card I)**
- **The GitHub repository** (main plan §12, decision 3): which owner, and public or private? Everything else goes ahead locally until then.

**Optional**
- The **ntfy app** on your phone, subscribed to the topic F generates, so you can watch the midnight tick arrive.

Phase 0 needs no accounts, credentials or HA changes.

---

## 14. Risks

| Risk | Mitigation |
|---|---|
| F's contracts are wrong, and ten agents build on them | The contracts are written out here; the orchestrator reviews F before wave 1; changes go through the orchestrator |
| Agents run the Mac mini out of memory (8 GB, with the HA VM holding about 6 GB) | At most 3–4 agents; a shared target dir; `CARGO_BUILD_JOBS=4`; release (LTO) builds only in H, W and the X chunks |
| CI numbers (an x86_64 GitHub runner) differ from the Mac's and the Pi's | CI is only a regression gate; the published numbers come from real hardware |
| Parallel builds disturb measurements | The harness lock; decision numbers are re-measured in wave 5 on a quiet machine |
| serde-saphyr can't handle `!secret` or the tagged triggers | C reports early; the fallbacks are a text pre-pass or a model change |
| ntfy.sh goes down during the soak | That exercises reconnect; rerun the soak if the outage lasts hours |
| The Pi isn't a Zero 2 W | Measure what's there, and mark the Zero 2 W claim untested |
