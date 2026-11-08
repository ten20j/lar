# Lar Phase 1: implementation plan (midnight tasks on Lar)

*Companion to [rust-home-hub-plan.md](rust-home-hub-plan.md) (revision 6, "the main plan") and [phase-0-plan.md](phase-0-plan.md) ("the Phase 0 plan"), whose code this builds on. Covers Phase 1 only (main plan §6). Drafted 2026-11-08. The work is cut into small, parallel chunks, each one a Sonnet subagent can finish on its own. Status (2026-11-08): waves 0–4 are built and merged (the optional sun trigger S3 was skipped); wave 5 went live with Home Connect only (§11.1).*

---

## 1. What Phase 1 delivers

Main plan §6: *"The core (states, events, actions, scheduler, the automation engine from §5.2, storage, CLI, background service), plus `home_connect` (dishwasher), `lg_thinq` (dryer) and `pushover`. A small web UI: status page, 'Run now', and setup pages for Home Connect, LG and Pushover."* Exit: *"Lar runs the midnight tasks once, end to end, with no help from HA, either triggered by hand with `lar run midnight_tasks` or at 00:00. Then keep an eye on the following nights: a short push after each run for the first week, then only on failure."*

In one line: Lar takes over HA's "Midnight tasks" automation. At 00:00 it starts the Bosch dishwasher through Home Connect, then the LG dryer through ThinQ Connect, and alerts through Pushover when anything fails. It runs as a background service on the Mac mini, with a small web UI for setup and "Run now".

### 1.1 What "done" means

- The three Lar files in §5.11 run once, end to end, on Jim's real appliances, with HA's copy of the automation turned off.
- For the first week a push arrives after every run; after that, only failures are pushed (the `monitor` settings in §5.5).
- The engine supports main plan §5.2, except per-automation shadow mode, which main plan §6 already places in Phase 4.
- Size, startup and idle memory with Jim's real plugins are measured against main plan §3 and recorded in `bench/BASELINE.md`.

### 1.2 Decisions this plan makes

The main plan leaves these open or gets them slightly wrong. Each is decided here so no chunk has to decide it; wave 5 writes them back into the main plan.

| # | Decision | Why |
|---|---|---|
| D1 | **Actions aimed at entities are routed by who owns the target.** `switch.turn_on`, `select.select_option` and `button.press` can be handled by several plugins. Actions without a target, such as `notify.pushover`, keep one owner as in Phase 0. | Phase 0 routes each `domain.name` to exactly one plugin, so Home Connect and LG couldn't both offer `select.select_option`. Keeping HA's action names lets HA YAML port over almost unchanged. |
| D2 | **Plugins can add entities while running** (`Ctx::add_entities`) and **get a small key-value store** (`Ctx::kv_get` / `kv_put`, saved in the existing SQLite `kv` table). | Cloud plugins only learn their appliances from the network, which `setup` must not touch. Home Connect's refresh token has to survive restarts. |
| D3 | **Home Connect sign-in uses OAuth's Device Flow.** Lar shows a code and a link, and Jim approves it on `verify.home-connect.com`. | No redirect URI to register or reach, and it works the same from the web UI on any device. |
| D4 | **HA's "reload Home Connect" hack becomes `home_connect.refresh`**, an action that fetches fresh state from the cloud. If the fetch fails, the appliance's entities become `unavailable`. On top of that, the event stream reconnects after 120 s without a keep-alive. | On Nov 5–7 HA's stream went quiet for 2½ days while its connectivity sensor still said `on`. HA trusted the stale `run` state and skipped two nights without an alert (§2.1). |
| D5 | **LG push events over MQTT wait until Phase 2.** Phase 1 reads the dryer on demand (`lg_thinq.refresh`), polls every 5 s for up to 2 min after each command, and otherwise polls slowly (every 10 min by default). | LG's push needs AWS IoT client certificates plus an MQTT client. Phase 2 brings `rumqttc` for the Dysons anyway. The midnight task only needs reads around the start command. |
| D6 | **The web UI uses no JavaScript in Phase 1.** It's plain HTML forms with post, redirect, then get; a `<meta refresh>` on the sign-in page; templates are compiled in with `include_str!`. `rust-embed` and htmx are dropped for now. | Main plan §5.4 allows htmx, but none of Phase 1's pages need it. This keeps the UI smaller and leaves agents less to get wrong. |
| D7 | **UI login is a password**, hashed with PBKDF2 from `ring` (already in the build), and kept in a session cookie. The CLI authenticates with a random token that Lar writes to `<config dir>/api-token` (mode 0600) at startup. The API may now listen on the LAN. | This is main plan §5.4's "login required" without a new crypto dependency. |
| D8 | **Plugin settings saved in the UI are applied without restarting Lar** (`Supervisor::apply`). | A broken setting then only takes down that one plugin, not the whole process. |
| D9 | **Service install uses hand-written launchd and systemd files**, not the `service-manager` crate. Windows waits for Phase 4. | Lar needs control over KeepAlive, log paths and process type, and two short templates don't justify a dependency. |
| D10 | **The sun trigger computes sunrise and sunset itself** (NOAA's equations). It's an optional chunk that may slip to Phase 3. | The `sunrise` crate (3.0) depends on `chrono`. Nothing in Phase 1 uses the sun. |
| D11 | **Run traces are stored in the store's `kv` table**, keeping the last 20 runs per automation. | No new table or migration, and the store stays inspectable with the `sqlite3` CLI. |
| D12 | **Variables set inside a nested sequence are not visible after it.** That covers `if` branches, repeat bodies and parallel branches, and includes `wait`. | It's a simple rule. HA's own scoping has changed between releases, and none of Jim's automations depend on the difference. |
| D13 | **`now()` renders as RFC 3339** (`2026-11-08T00:00:00-08:00`), as in Phase 0, not Python's `2026-11-08 00:00:00-08:00`. | It keeps Phase 0's tested behavior. Templates that need parts use `now().hour` and similar. |
| D14 | **The WebSocket API moves to Phase 4.** | Nothing in Phase 1 uses it, and it costs binary size. |

### 1.3 Out of scope

Shadow mode, `ha-import`, editing automations in the UI (Phase 1's UI only runs them), the WebSocket API, Windows, HomeKit, MQTT, Linux or Pi runtime numbers (there's still no Linux host), TLS for the UI, HA's `choose`, `variables`, `for_each` and `event` steps, device triggers and conditions, and `script.turn_on`. The importer (Phase 4) will translate HA's device steps; for Jim's three files, §5.11 does that by hand.

---

## 2. Findings (2026-11-08)

### 2.1 The live HA automation, as it runs today

HA's live config was read through the HA web UI on 2026-11-07, in two Claude sessions run from `~/github/docker-compose` ("Midnight dishwasher script alerts" and "Lean Home Assistant on macOS"). Below is the version current at the end of that day. Device steps are rewritten with their entity ids so they're readable.

```yaml
# automation.midnight_tasks (id 1768019698590)
triggers: [{trigger: time, at: "00:00:00", weekday: [sat, sun, mon, tue, wed, thu, fri]}]
conditions: [{condition: state, entity_id: binary_sensor.adult_is_home, state: ["on"], enabled: false}]
actions:
  - action: script.run_dishwasher
    continue_on_error: true
  - wait_template: "{{ is_state('sensor.dishwasher_operation_state', 'run') }}"
    timeout: "00:02:00"
    continue_on_timeout: true
  - if: [{condition: template, value_template: "{{ not wait.completed }}"}]
    then:
      - action: notify.notify
        data: {title: "🧼 Dishwasher Error 🫧", message: "Midnight dishwasher start failed. ⚠️ Please check for an open door or authentication issues."}
  - action: script.start_dryer
mode: single

# script.run_dishwasher
sequence:
  - action: homeassistant.reload_config_entry          # the stale-stream workaround
    target: {entity_id: sensor.dishwasher_operation_state}
    continue_on_error: true
  - wait_template: "{{ states('sensor.dishwasher_operation_state') not in ['unavailable', 'unknown'] }}"
    timeout: "00:01:00"
  - if: [{condition: state, entity_id: sensor.dishwasher_operation_state, state: run}]
    then: [{stop: Dishwasher is already running}]
  - repeat:
      sequence:
        - {action: switch.turn_on, target: {entity_id: switch.dishwasher_power}, continue_on_error: true}
        - {wait_template: "{{ is_state('switch.dishwasher_power', 'on') }}", timeout: "00:00:30"}
        # four disabled steps: press Stop program, a 10 min delay, Hygiene+ on, Zeolite dry on
        - if: [{condition: state, entity_id: sensor.dishwasher_operation_state, state: pause}]
          then: [{action: button.press, target: {entity_id: button.dishwasher_resume_program}, continue_on_error: true}]
          else: [{action: select.select_option, target: {entity_id: select.dishwasher_active_program},
                  data: {option: dishcare_dishwasher_program_auto_2}, continue_on_error: true}]
        - {wait_template: "{{ is_state('sensor.dishwasher_operation_state', 'run') }}", timeout: "00:00:30"}
      until: ["{{ is_state('sensor.dishwasher_operation_state', 'run') or repeat.index >= 3 }}"]

# script.start_dryer
sequence:
  - if: [{condition: state, entity_id: binary_sensor.dryer_remote_start, state: "on"}]
    then: [{action: select.select_option, target: {entity_id: select.dryer_operation}, data: {option: start}}]
```

**What past failures taught (from the same sessions):**
- **Oct 2–3, false alarms.** A fixed 5 s check fired before the dishwasher reported `run`. Fixed with the 2-minute `wait_template`.
- **Oct 5–7, a misleading timeout.** Power-on returned "HomeAppliance did not respond in time" even though the dishwasher did turn on. The retry loop now ignores errors and checks the dishwasher's state instead.
- **Nov 5–7, a silent stream.** The Home Connect stream stopped mid-cycle while HA still showed the appliance as connected. The stale `run` state made the script skip two nights, with no alert. That's why the reload step exists, and why Lar has D4.
- **September to October, no dryer.** The alert step itself errored (one phone had no local push), which aborted the automation, so the dryer never started. Lar puts `continue_on_error` on every alert step.
- **Dryer failures are silent today.** Lar adds an alert (main plan §4.1).

### 2.2 Cloud API facts (checked 2026-11-08)

**Home Connect** ([docs](https://api-docs.home-connect.com/)):
- **Base URL:** `https://api.home-connect.com`; the simulator is at `simulator.home-connect.com`. JSON uses `application/vnd.bsh.sdk.v1+json` for both `Accept` and `Content-Type`.
- **Responses:** success has a `data` object; failure has `error: {key, description}`.
- **Sign-in:**
  - Device Flow: `POST /security/oauth/device_authorization` (form fields `client_id`, `scope`). The reply has `device_code`, `user_code`, `verification_uri` (`https://verify.home-connect.com`), `expires_in` (300) and `interval` (5).
  - Then poll `POST /security/oauth/token` with `grant_type=device_code`, `device_code`, `client_id` and `client_secret`, until it stops answering `authorization_pending`.
  - Refresh: `grant_type=refresh_token`, `refresh_token`, `client_secret`.
  - Access tokens last 86,400 s. `IdentifyAppliance` is required for every request.
- **Rate limits:**
  - 1,000 requests a day and 50 a minute (per client and user).
  - 10 token refreshes a minute and 100 a day.
  - 5 program starts a minute.
  - 10 failing requests in a row within 10 minutes blocks the client for 10 minutes.
  - At most 10 event streams.
  - Over a limit: `429`, honoring `Retry-After`.
- **Events:** `GET /api/homeappliances/events` (every appliance) as server-sent events. Each event has `event: KEEP-ALIVE | STATUS | EVENT | NOTIFY | CONNECTED | DISCONNECTED | PAIRED | DEPAIRED`, then `data: {"items":[{"key","value","timestamp","level","handling","unit"?}]}`, then `id: <haId>`. KEEP-ALIVE arrives about every 55 s with empty data.
- **Developer app:** it is limited to the Home Connect account named in the app's "Home Connect User Account for Testing" field. HA's docs say it must be the email used in the Home Connect app. Card HB confirms this against the docs.

**LG ThinQ Connect** (official SDK [`thinq-connect/pythinqconnect`](https://github.com/thinq-connect/pythinqconnect), Apache-2.0; [dryer profile](https://thinq.developer.lge.com/en/cloud/docs/thinq-connect/device-profile/Dryer)):
- **Base URL:** `https://api-{region}.lgthinq.com/`, with region `aic` for the US.
- **Headers on every request:**
  - `Authorization: Bearer <personal access token>`
  - `x-country: US`
  - `x-message-id`: 16 random bytes, base64url, padding removed, so 22 characters
  - `x-client-id`: a stable UUID per client
  - `x-api-key: v6GFvkweNo7DK7yD3ylIZ9w52aKBU0eJ7wLXkSR3`, a public constant from the SDK
  - `x-service-phase: OP`
  - `x-conditional-control: true` on control requests only
- **Endpoints:** `GET devices`, `GET devices/{id}/state`, `GET devices/{id}/profile`, `POST devices/{id}/control`.
- **Responses:** success is `{"response": …}`; failure is `{"error": {"code", "message"}}`.
- **Dryer:**
  - Start it with `{"operation": {"dryerOperationMode": "START"}}`. The documented modes are START, STOP and POWER_OFF; WAKE_UP appears in one table but not in the JSON profile.
  - It's read-only: `runState.currentState` (INITIAL, RUNNING, PAUSE, END, ERROR, SLEEP, POWER_OFF, …) and `remoteControlEnable.remoteControlEnabled`.

**Pushover** ([API](https://pushover.net/api)):
- **Endpoint:** `POST https://api.pushover.net/1/messages.json` with `token`, `user`, `message` (at most 1,024 characters) and optional `title` (at most 250), `priority`, `sound`, `device`, `url`, `url_title`, `ttl`, and `retry`/`expire` for priority 2.
- **Priorities:** −2 to 2. Priority 2 needs `retry` ≥ 30 and `expire` ≤ 10,800.
- **Responses:** `200 {"status":1,"request":…}`. A 4xx means don't retry. A 5xx or no reply means retry, no sooner than 5 s later.
- **Limits:** 10,000 messages a month on a free account; use at most 2 concurrent connections.
- **Critical Alerts** are switched on inside the iOS app. Newer versions have separate switches for high (1) and emergency (2) priority.

### 2.3 Phase 0 facts that shape this plan

- `ActionRegistry::register` rejects a second plugin claiming the same `domain.name`, which is why D1 exists. Entities can only be declared in `setup`, which must not touch the network, and plugins have no storage; hence D2.
- `lar_api::serve` refuses non-loopback addresses. `crates/lar-api/src/ui.rs` is an empty placeholder, because Phase 0's optional card U was skipped.
- The runner only knows daily time triggers and a flat list of action calls. Its template environment has only `now()` and `trigger`. Phase 1 replaces both.
- `StoreHandle::close(self)` consumes the handle, so it can't be shared as a key-value store. F0a changes it to `&self`.
- `reqwest` 0.13 puts form encoding behind a `form` feature. `ring` 0.17 and `futures-util` 0.3 are already in `Cargo.lock`, so using them directly adds no size.
- Three items carried over from Phase 0 land here: keeping every soak sample plus `lar`'s stderr (card Q), the odd macOS wakeup counts (card Q, optional), and power-cut and Linux runs (still waiting for hardware).

---

## 3. How the work is split

### 3.1 Waves

```
Wave 0   F0a  contracts: plugin API, core, config model, workspace    (one agent)
         F0b  skeletons: engine modules, API, new crates, CLI layout  (one agent, after F0a)
         │
Wave 1   critical path first: A core · C1 config parsing · T templates · X0 executor core
(17)     then: K conditions · S2 time triggers · HA Home Connect client+mock · P pushover
         then: S1 state triggers · L lg_thinq · U1 auth · U2 API routes
         then: U3 web UI · M monitor · V service+logs · C2 config writing · Q xtask (optional)
         │
Wave 2   XA simple steps · XB waits+loops · R runner+scripts · HB Home Connect plugin
(6)      CLI commands · S3 sun trigger (optional)
         │
Wave 3   G midnight golden test · W1 wire up `lar serve` · W2 the Hub (UI ↔ core)
         │
Wave 4   E end-to-end through the real binary + mock cloud, CI, footprint
         │
Wave 5   going live with Jim: accounts, service install, HA automation off, first run, a week of watching
```

Critical path: F0a → F0b → T, K, C1, X0, S2 → XA, XB, R → G, W1, W2 → E → live.

### 3.2 Why this split works

As in Phase 0 (its §3.2):
- **Contracts are frozen first.**
- **Every file has exactly one owner.**
- **Every boundary has a fake:** `FakeBackend`, `MemoryKv`, `FakeClock`, a fake dispatcher, `FakeHub`, `FakeScriptHost`, and the mock cloud.
- **Every judgment call is decided in the card**, with exact test cases.

New this time: the executor's core loop (X0) is written before the step kinds (XA, XB), so those two can be built in parallel against a working loop.

### 3.3 Orchestrator checklist

Same as Phase 0 §3.3, plus:
- Each chunk is an `Agent` call with `model: sonnet` and `isolation: worktree`. Its prompt is **§4 + §5 + its card**. Agents may read the main plan, this plan's §1–§2, and the Phase 0 plan for background.
- **At most 3–4 agents at once.** Shared `CARGO_TARGET_DIR`, `CARGO_BUILD_JOBS=4`. Run wave 1 in the batches shown in §3.1, critical path first.
- Review every diff against its card before merging. Send fixes back to the **same** agent with `SendMessage`.
- After each merge batch, run the three commands in §4 rule 8 for the whole workspace (`--workspace` in place of `-p`).
- **Between F0b and W1, `lar serve` doesn't work:** the runner is a stub. Tests that need it are `#[ignore = "until card W1"]`, and W1 turns them back on. Don't measure footprint in waves 1–3.
- A chunk that needs a contract change stops and reports. The orchestrator decides, edits the contract on `main`, and tells affected agents to rebase.

### 3.4 Cargo.lock

F0a declares every dependency (§5.1), so chunks don't add crates. If a merge conflicts on `Cargo.lock`, take `main`'s and run `cargo check --workspace`.

---

## 4. Rules for every chunk (paste into every brief)

1. **Read first:** main plan §1, §3 and §5; this plan's §1, §2, §5 and your card. Before using a crate, read its docs.rs page for the pinned version (reqwest 0.13, axum 0.8, minijinja 3, schemars 1, serde-saphyr 2 and jiff 0.2 are all newer than you may remember). For a cloud API, read the references in §2.2 and write the URLs you relied on in your module's doc comment.
2. **Stay in your files.** Edit only the files your card says you own. If you need a change anywhere else, especially to a §5 contract, don't make it. Finish what you can, and put a "contract change request" with the exact diff in your report.
3. **No new dependencies** beyond `[workspace.dependencies]`.
4. **Lar runs on tokio's single-threaded (`current_thread`) runtime. Never block it:**
   - no file or database I/O on it
   - no `std::thread::sleep`
   - no CPU-heavy work (PBKDF2 goes through `spawn_blocking`)
   - never hold a `std::sync` lock across `.await`

   Every long-running loop also waits on cancellation and exits within 1 s of it.
5. **Errors:** no `unwrap()`/`expect()` outside tests, unless a comment says why it can't fail. No `unsafe`. Library crates return `thiserror` types; `anyhow` only in the binary, xtask and plugin internals.
6. **Secrets never leak.** No token, password, client secret, PAT or user key appears in logs, errors, traces, `Debug` output or test snapshots. Wrap them in a type with a redacting `Debug`, and write a test that proves it.
7. **Tests are deterministic.**
   - No real network. A test that needs it is `#[ignore]` and named `*_live`.
   - Timing logic uses `#[tokio::test(start_paused = true)]` with `FakeClock`.
   - Socket tests use real time with short timeouts, under 3 s of real waiting each unless your card says otherwise.
   - Never depend on the machine's time zone.
8. **Done** means all three pass in your worktree, and then you commit to your branch:
   ```
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo fmt --all --check
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo clippy -p <your crate> --all-targets --all-features -- -D warnings
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo test -p <your crate> --all-features
   ```
   Your shell rejects `source`, heredocs and `$HOME`; write files with the Write tool.
9. **Docs:** a one-line doc comment on every public item. Comments explain *why*, not what.
10. **Report back** in at most 40 lines:
    - what you built and the files you touched
    - the number of tests and their result, and the exact commands you ran
    - anything that differs from your card, and why
    - contract change requests and open questions
    - any API facts you had to look up, with their source

---

## 5. Contracts (written by F0a and F0b, frozen once they merge)

Signatures are binding. F0a and F0b make them compile, using `todo!()` where another card owns the body. Pseudocode in `/* … */` shows intent, not exact fields.

### 5.1 Workspace changes

| Change | Notes |
|---|---|
| `reqwest`: add feature `form` | OAuth token requests, Pushover |
| `axum`: add features `form`, `query` | UI forms, `?return_response`, `?next=` |
| `ring = "0.17"` (default features) | already in the tree via rustls; PBKDF2 and `SystemRandom` |
| `futures-util = { version = "0.3", default-features = false, features = ["alloc"] }` | already in the tree; `join_all` for `parallel` |
| `lar-api` feature `ui` = `["dep:minijinja"]` | `rust-embed` is no longer used (D6) |
| New crates | `crates/lar-platform` (`lar-platform`), `plugins/home_connect` (`lar-plugin-home-connect`), `plugins/lg_thinq` (`lar-plugin-lg-thinq`), `plugins/pushover` (`lar-plugin-pushover`), `tools/mock-cloud` (`mock-cloud`, lib + bin) |
| `lar` features | default `["store-sqlite", "home_connect", "lg_thinq", "pushover", "ntfy", "ui"]`; others unchanged |
| `.gitignore` | add `api-token` |

### 5.2 File ownership

```
Cargo.toml  .gitignore                                                       [F0a]
crates/lar-plugin-api/src/  everything                                       [F0a]
crates/lar-core/src/        lib.rs kv.rs                                     [F0a]
                            actions.rs backend.rs supervisor.rs  tests/supervisor.rs tests/support/   [F0a signatures, then A]
crates/lar-store/src/       writer.rs (only `close(&self)`)                  [F0a]
crates/lar-config/src/      lib.rs model.rs                                  [F0a]
                            parse.rs duration.rs load.rs  tests/load.rs tests/fixtures/            [C1]
                            write.rs  tests/write.rs                         [C2]
crates/lar-automation/src/  lib.rs vars.rs trigger/mod.rs exec/mod.rs (types only)                 [F0b]
                            template.rs  tests/template.rs                   [F0b adapts, then T]
                            condition.rs  tests/condition.rs                 [K]
                            exec/mod.rs (bodies) exec/call.rs  tests/exec_core.rs                  [X0]
                            exec/delay.rs exec/stop.rs exec/condition.rs exec/if_.rs  tests/exec_simple.rs [XA]
                            exec/wait.rs exec/repeat.rs exec/parallel.rs  tests/exec_flow.rs       [XB]
                            trigger/timer.rs trigger/time.rs  tests/trigger_time.rs  (+ schedule.rs, tests/schedule.rs) [S2]
                            trigger/state.rs  tests/trigger_state.rs         [S1]
                            trigger/sun.rs  tests/trigger_sun.rs             [S3]
                            runner.rs scripts.rs  tests/runner.rs            [R]
                            monitor.rs  tests/monitor.rs                     [M]
                            tests/midnight.rs                                [G]
crates/lar-api/src/         lib.rs hub.rs                                    [F0b]
                            auth.rs  templates/login.html templates/setup.html  tests/auth.rs     [U1]
                            services.rs lar_routes.rs states.rs testing.rs  tests/api.rs          [U2]
                            ui/**  templates/ (everything else)  tests/ui.rs [U3]
crates/lar-platform/src/    lib.rs                                           [F0b]
                            service.rs logfile.rs  tests/                    [V]
crates/lar/src/             main.rs plugins.rs                               [F0b]
                            serve.rs  tests/e2e.rs                           [F0b moves Phase 0 code, then W1]
                            hub.rs  tests/hub.rs                             [W2]
                            cli.rs  tests/cli.rs                             [CLI]
                            tests/midnight_e2e.rs                            [E]
plugins/home_connect/src/   lib.rs config.rs (skeleton)                      [F0b]
                            sse.rs api.rs keys.rs  tests/api.rs              [HA]
                            lib.rs (body) auth.rs entities.rs  tests/plugin.rs                    [HB]
plugins/lg_thinq/**         (skeleton by F0b)                                [L]
plugins/pushover/**         (skeleton by F0b)                                [P]
tools/mock-cloud/src/       lib.rs main.rs                                   [F0b]
                            home_connect.rs [HA]   thinq.rs [L]   pushover.rs [P]
xtask/src/idle.rs sample.rs  xtask/tests/                                    [Q]
dev/config/automations/midnight_tasks.yaml  dev/config/scripts/*.yaml        [G]
dev/config/lar.yaml  dev/ci-config/**  .github/workflows/ci.yml  budgets.toml  bench/BASELINE.md  [E]
```

Phase 0 tests that a stub breaks are marked `#[ignore = "until card <X>"]` by the F chunk that broke them, and card X turns them back on.

### 5.3 `lar-plugin-api` (F0a)

```rust
// ---- types.rs: changed ----
/// Whether an action is aimed at entities (routed by who owns each target, D1) or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind { Service, Entity }
pub struct ActionDesc { pub domain: String, pub name: String, pub kind: ActionKind }
impl ActionDesc {
    pub fn service(domain: &str, name: &str) -> Self;   // notify.pushover, home_connect.refresh
    pub fn entity(domain: &str, name: &str) -> Self;    // switch.turn_on, select.select_option
}
pub enum PublishError {
    NotOwned(EntityId),
    TooLong,
    /// Another plugin already owns this entity.
    OwnedByOther { entity: EntityId, owner: String },
}
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Lowercase ASCII letters, digits and '_'. Other characters become '_', runs collapse, the ends
/// are trimmed, and an empty result becomes "unnamed". "Dishwasher" → "dishwasher", "LG Dryer 2" → "lg_dryer_2".
pub fn slugify(name: &str) -> String;                   // F0a implements and tests

/// Replaces each secret value with `<secret>`. Longest values first, empty values ignored.
#[derive(Clone, Debug, Default)]
pub struct Redactor(Vec<String>);
impl Redactor { pub fn new(values: Vec<String>) -> Self; pub fn apply(&self, s: &str) -> String; }

// ---- runs.rs: new; shared by the engine, the API and the monitor ----
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,                       // "<automation>@<started, unix ms>"
    pub automation: String,               // automation id; standalone script runs use "script.<id>"
    pub alias: Option<String>,
    pub trigger: String,                  // "time 00:00:00", "manual", "state sensor.x → on"
    pub scheduled: Option<jiff::Timestamp>,
    pub started: jiff::Timestamp,
    pub finished: jiff::Timestamp,
    pub outcome: RunOutcome,
    pub steps: Vec<StepTrace>,            // in execution order; at most 500, then one "trace truncated" entry
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "reason", rename_all = "snake_case")]
pub enum RunOutcome { Ok, Stopped(String), Failed(String), Missed(String), Cancelled(String), ConditionsFalse }
impl RunOutcome { pub fn is_failure(&self) -> bool; }   // Failed | Missed
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepTrace {
    pub path: String,        // "actions/2/then/0", "actions/0/script.run_dishwasher/sequence/2/repeat[1]/sequence/0"
    pub kind: String,        // "call", "delay", "wait_template", "if", "repeat", "parallel", "stop", "condition"
    pub summary: String,     // redacted, at most 300 characters
    pub started: jiff::Timestamp,
    pub duration_ms: u64,
    pub result: StepResult,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "error", rename_all = "snake_case")]
pub enum StepResult { Ok, Skipped, ErrorContinued(String), Failed(String) }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutomationInfo {
    pub id: String, pub alias: Option<String>, pub mode: String,
    pub next_fire: Option<jiff::Timestamp>, pub running: u32,
    pub last_run: Option<RunSummary>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunSummary { pub started: jiff::Timestamp, pub finished: jiff::Timestamp, pub outcome: RunOutcome }

// ---- Event: changed ----
pub enum Event {
    StateChanged { /* unchanged */ },
    PluginHealth { /* unchanged */ },
    AutomationRan { record: Arc<RunRecord> },
}

// ---- ctx.rs: additions ----
impl Ctx {
    /// Declares entities at runtime, for appliances discovered over the network (D2).
    pub fn add_entities(&self, entities: &[EntityDesc]) -> Result<(), PublishError>;
    /// This plugin's own namespace; keys don't collide with other plugins'.
    pub async fn kv_get(&self, key: &str) -> Result<Option<Vec<u8>>, PluginError>;
    /// Queued; durable within a moment.
    pub fn kv_put(&self, key: &str, value: Vec<u8>);
    pub async fn kv_get_json<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, PluginError>;
    pub fn kv_put_json<T: Serialize>(&self, key: &str, value: &T);
}
pub trait CtxBackend: Send + Sync + 'static {
    /* publish, set_health, now: unchanged */
    fn add_entities(&self, domain: &'static str, entities: &[EntityDesc]) -> Result<(), PublishError>;
    fn kv_get(&self, domain: &'static str, key: &str) -> BoxFuture<'static, Result<Option<Vec<u8>>, PluginError>>;
    fn kv_put(&self, domain: &'static str, key: &str, value: Vec<u8>);
}

// ---- testing.rs: FakeBackend gains ----
pub added: Mutex<Vec<EntityDesc>>,        // every add_entities, in order
pub kv: Mutex<BTreeMap<String, Vec<u8>>>, // keys as the plugin wrote them, without a namespace
```

`Integration` doesn't change. Two conventions are added on top of it:
- **Secret config fields** carry `#[schemars(extend("writeOnly" = true))]`. JSON Schema's `writeOnly` tells the UI to show a password box and never echo the value.
- **Advanced fields** carry `#[schemars(extend("x-lar-advanced" = true))]`.
- **A plugin with a sign-in flow** declares a service action `<domain>.login`. It returns `{"url": "...", "code": "...", "expires_in": 300}` and keeps the plugin's health updated while sign-in is pending.

F0a updates the ntfy plugin (`ActionDesc::service`) and every other call site.

### 5.4 `lar-core` (F0a)

```rust
// ---- kv.rs (F0a writes it in full) ----
#[derive(Debug, Clone, thiserror::Error)] #[error("{0}")] pub struct KvError(pub String);
/// Durable key-value storage. In the binary it's backed by lar-store's `kv` table.
pub trait Kv: Send + Sync + 'static {
    fn get(&self, key: &str) -> BoxFuture<'static, Result<Option<Vec<u8>>, KvError>>;
    fn put(&self, key: &str, value: Vec<u8>);
}
/// For tests.
#[derive(Default)] pub struct MemoryKv { /* Mutex<BTreeMap<String, Vec<u8>>> */ }
impl MemoryKv { pub fn snapshot(&self) -> BTreeMap<String, Vec<u8>>; }
```

Key namespaces:

| Prefix | Used by |
|---|---|
| `plugin/<domain>/<key>` | plugins, through `Ctx` |
| `lar/runs/<automation>` | the runner: a JSON array of `RunRecord`, newest first, at most 20 |
| `lar/last_fire/<automation>` | the runner: an RFC 3339 deadline |
| `lar/ui_password` | the auth module |

```rust
// ---- lib.rs: DispatchError gains ----
#[error("{0} needs a target entity")] NoTarget(String),
#[error("unknown entity {0}")] UnknownEntity(String),
#[error("{entity} does not support {action}")] NotSupported { entity: String, action: String },

// ---- actions.rs, backend.rs, supervisor.rs: signatures (A implements) ----
impl ActionRegistry {
    pub fn new(owners: Arc<CoreBackend>) -> Self;      // entity routing needs to know who owns what
    pub fn register(&self, owner: &'static str, plugin: Arc<dyn Integration>, ctx: Ctx, actions: &[ActionDesc]) -> Result<(), String>;
    pub fn unregister(&self, owner: &'static str);
    pub fn names(&self) -> Vec<String>;
}
impl CoreBackend {
    pub fn new(states: Arc<StateMachine>, bus: Bus, clock: Arc<dyn Clock>, kv: Arc<dyn Kv>) -> Self;
    pub fn owner_of(&self, entity: &EntityId) -> Option<&'static str>;
    /* declare, entities, mark_unavailable, health: as in Phase 0 */
}
pub struct SupervisorDeps { /* Phase 0 fields */ pub kv: Arc<dyn Kv> }
impl Supervisor {
    pub async fn start(plugins: Vec<(Box<dyn Integration>, PluginConfig)>, deps: SupervisorDeps)
        -> (Arc<Supervisor>, Arc<ActionRegistry>);
    /// Starts a plugin, or replaces a running one with a fresh instance and config (D8).
    /// Err carries the setup error; on a retryable error the plugin keeps retrying in the background.
    pub async fn apply(&self, plugin: Box<dyn Integration>, config: PluginConfig) -> Result<(), String>;
    /// Runs `setup` against a throwaway context (no states, no registry, kv always empty).
    pub async fn validate(plugin: Box<dyn Integration>, config: &PluginConfig) -> Result<Setup, String>;
    pub fn health(&self) -> Vec<(&'static str, Health)>;   // sorted by domain
    pub async fn shutdown(&self);
}
```

### 5.5 `lar-config` model (F0a writes `model.rs` in full)

Config directory: Phase 0's layout plus `scripts/<id>.yaml` (one script per file; the file stem is the script's id, and the file has no `id:` key) and a generated `api-token`.

```rust
pub struct Config {
    pub dir: PathBuf, pub lar: LarConfig,
    pub plugins: BTreeMap<String, PluginConfig>,
    pub automations: Vec<Automation>, pub scripts: Vec<Script>,
    pub redact: Redactor,                     // every secret value, for traces and logs
}

#[derive(Deserialize)] #[serde(deny_unknown_fields)]
pub struct LarConfig {
    pub time_zone: Option<String>,
    pub latitude: Option<f64>, pub longitude: Option<f64>, pub elevation: Option<f64>,   // the sun trigger needs the first two
    #[serde(default)] pub api: ApiConfig,      // listen; default 127.0.0.1:8124; any address is now allowed (D7)
    #[serde(default)] pub store: StoreConfig,
    #[serde(default = "thirty_minutes", deserialize_with = "duration::fixed")] pub catch_up: std::time::Duration,
    pub monitor: Option<MonitorConfig>,
}
#[derive(Deserialize)] #[serde(deny_unknown_fields)]
pub struct MonitorConfig {
    pub notify: OneOrMany<String>,            // tried in order until one works: [notify.pushover, notify.ntfy]
    #[serde(default)] pub data: serde_json::Map<String, Value>,         // merged into failure alerts
    #[serde(default)] pub report_data: serde_json::Map<String, Value>,  // merged into success reports
    pub report_every_run_until: Option<jiff::civil::Date>,              // local date, inclusive
    #[serde(default = "ten_minutes", deserialize_with = "duration::fixed")] pub plugin_down_after: std::time::Duration,
}

pub struct Automation {
    pub id: String, pub alias: Option<String>, pub description: Option<String>,
    pub triggers: Vec<Trigger>, pub conditions: Vec<Condition>, pub actions: Vec<Step>,
    pub mode: Mode, pub max: Option<u32>,
}
pub struct Script {
    pub id: String, pub alias: Option<String>, pub description: Option<String>,
    pub fields: BTreeMap<String, Field>, pub sequence: Vec<Step>, pub mode: Mode, pub max: Option<u32>,
}
pub struct Field { pub description: Option<String>, pub required: bool, pub default: Option<Value> }  // `selector`, `name` and `example` are accepted and ignored
#[derive(Default)] pub enum Mode { #[default] Single, Restart, Queued, Parallel }

pub enum DurationSpec { Fixed(std::time::Duration), Template(String) }
pub struct Common { pub id: Option<String>, pub enabled: bool }   // shared by every trigger

pub enum Trigger {
    Time { at: Vec<String>, weekday: Vec<String>, common: Common },
    State { entity_id: Vec<String>, attribute: Option<String>,
            from: Option<Vec<Option<String>>>, to: Option<Vec<Option<String>>>,   // `to: ~` is Some(vec![None])
            not_from: Vec<String>, not_to: Vec<String>, for_: Option<DurationSpec>, common: Common },
    NumericState { entity_id: Vec<String>, attribute: Option<String>, value_template: Option<String>,
                   above: Option<f64>, below: Option<f64>, for_: Option<DurationSpec>, common: Common },
    Sun { event: SunEvent, offset: jiff::SignedDuration, common: Common },
}
pub enum SunEvent { Sunrise, Sunset }

pub enum Condition {
    State { entity_id: Vec<String>, state: Vec<String>, attribute: Option<String>, for_: Option<DurationSpec>, enabled: bool },
    NumericState { entity_id: Vec<String>, attribute: Option<String>, value_template: Option<String>,
                   above: Option<f64>, below: Option<f64>, enabled: bool },
    Template { value_template: String, enabled: bool },      // a bare string such as "{{ … }}" is shorthand for this
    Time { after: Option<String>, before: Option<String>, weekday: Vec<String>, enabled: bool },
    And { conditions: Vec<Condition>, enabled: bool },
    Or  { conditions: Vec<Condition>, enabled: bool },
    Not { conditions: Vec<Condition>, enabled: bool },
}

pub struct Step { pub alias: Option<String>, pub enabled: bool, pub continue_on_error: bool, pub kind: StepKind }
pub enum StepKind {
    Call { action: String, target: Vec<String>, data: serde_json::Map<String, Value>, response_variable: Option<String> },
    Delay(DurationSpec),
    WaitTemplate { template: String, timeout: Option<DurationSpec>, continue_on_timeout: bool },   // default true, as in HA
    Repeat { count: Option<String>, while_: Vec<Condition>, until: Vec<Condition>, sequence: Vec<Step> },  // count: a number or a template, as a string
    If { conditions: Vec<Condition>, then: Vec<Step>, else_: Vec<Step> },
    Parallel(Vec<Vec<Step>>),        // each branch is one step, or a `sequence:` of steps
    Stop { reason: String, error: bool },
    Condition(Condition),
}

pub fn load(dir: &Path) -> Result<Config, ConfigErrors>;                      // C1
pub fn load_plugin(dir: &Path, domain: &str) -> Result<PluginConfig, ConfigErrors>;   // C1: secrets.yaml + plugins/<domain>.yaml
pub fn load_plugin_text(dir: &Path, domain: &str, text: &str) -> Result<PluginConfig, ConfigErrors>;  // C1: validate unsaved text
pub fn load_automation_file(path: &Path) -> Result<Automation, ConfigErrors>; // C1 (no secrets)
pub fn load_script_file(path: &Path) -> Result<Script, ConfigErrors>;         // C1 (no secrets)

// write.rs (C2)
pub enum PluginFile { Missing, UiOwned, HandWritten }
pub const UI_HEADER: &str = "# Managed by Lar's web UI. Edit here if you like, but the UI rewrites this file and drops comments.\n";
pub fn plugin_file(dir: &Path, domain: &str) -> Result<PluginFile, std::io::Error>;
/// The text of a UI-owned plugin file. Each top-level key is written as `key: <compact JSON>`,
/// which is valid YAML. Secret fields are written as `key: !secret <domain>_<key>`.
pub fn render_ui_plugin_file(domain: &str, values: &serde_json::Map<String, Value>, secret_fields: &[String]) -> String;
/// Sets or replaces `name: <json string>` in secrets.yaml, keeping every other line, comment and blank line.
/// Creates the file with mode 0600 if missing. Atomic (temporary file, then rename).
pub fn set_secrets(dir: &Path, values: &[(String, String)]) -> Result<(), WriteError>;
pub fn write_plugin_file(dir: &Path, domain: &str, text: &str) -> Result<(), WriteError>;   // atomic
```

The model derives `Clone, Debug, PartialEq`. Deserialization rules are card C1's. HA keys that Lar ignores without complaint: `metadata` on steps; `selector`, `name` and `example` on fields; `icon` on scripts.

### 5.6 `lar-automation` internal contracts (F0b)

```rust
// ---- vars.rs (F0b writes it in full) ----
#[derive(Clone, Debug, Default)]
pub struct Vars(BTreeMap<String, Value>);
impl Vars { pub fn new() -> Self; pub fn set(&mut self, k: &str, v: Value); pub fn get(&self, k: &str) -> Option<&Value>;
            pub fn to_template_value(&self) -> minijinja::Value; }

// ---- template.rs (F0b adapts Phase 0's code to these signatures; T owns it afterwards) ----
pub struct Templates { /* env, clock, tz, states */ }
impl Templates {
    pub fn new(clock: Arc<dyn Clock>, tz: TimeZone, states: Arc<dyn StateReader>) -> Self;
    pub fn is_template(s: &str) -> bool;                                          // contains "{{" or "{%"
    pub fn check(&self, source: &str) -> Result<(), String>;                      // compiles only
    pub fn render_str(&self, source: &str, vars: &Vars) -> Result<String, String>;
    pub fn render_value(&self, value: &Value, vars: &Vars) -> Result<Value, String>;  // with native types (card T)
    pub fn eval_bool(&self, source: &str, vars: &Vars) -> Result<bool, String>;       // HA's result_as_boolean
}

// ---- condition.rs (K) ----
pub struct EvalCtx<'a> { pub states: &'a dyn StateReader, pub templates: &'a Templates, pub vars: &'a Vars,
                         pub now: Timestamp, pub tz: &'a TimeZone }
pub fn evaluate(cond: &Condition, ctx: &EvalCtx) -> Result<bool, String>;
pub fn evaluate_all(conds: &[Condition], ctx: &EvalCtx) -> Result<bool, String>;  // AND; disabled ones count as true
pub fn validate(cond: &Condition, templates: &Templates) -> Vec<String>;

// ---- trigger/mod.rs (F0b writes it in full, including the dispatch) ----
pub struct TriggerEvent {
    pub idx: usize, pub id: String,              // the trigger's `id`, or its index as a string, as in HA
    pub platform: &'static str,                  // "time" | "state" | "numeric_state" | "sun" | "manual"
    pub scheduled: Option<Timestamp>,            // timed triggers only: the deadline this fire belongs to
    pub fired_at: Timestamp,
    pub vars: Value,                             // becomes the `trigger` variable
    pub summary: String,                         // for RunRecord.trigger
}
pub struct ArmCtx {
    pub automation: String, pub clock: Arc<dyn Clock>, pub tz: TimeZone, pub states: Arc<dyn StateReader>,
    pub bus: Bus, pub templates: Arc<Templates>, pub kv: Arc<dyn Kv>, pub location: Option<Location>,
    pub cancel: CancellationToken,
}
pub struct Location { pub latitude: f64, pub longitude: f64, pub elevation: f64 }
/// The next deadline of one timed trigger, for the UI. None when unknown or not timed.
#[derive(Clone, Default)] pub struct NextSlot(Arc<Mutex<Option<Timestamp>>>);
impl NextSlot { pub fn set(&self, t: Option<Timestamp>); pub fn get(&self) -> Option<Timestamp>; }
/// Spawns the watcher for one trigger and returns once it's armed. Dispatches to time/state/sun.
pub async fn arm(t: &Trigger, idx: usize, ctx: &ArmCtx, tx: mpsc::Sender<TriggerEvent>, next: NextSlot) -> Result<(), String>;
pub fn validate(t: &Trigger, location: Option<&Location>) -> Vec<String>;
// time::arm, time::validate (S2) · state::arm, state::validate (S1) · sun::arm, sun::validate (S3)

// ---- exec/mod.rs (F0b: types; X0: bodies) ----
pub struct ExecDeps { pub clock: Arc<dyn Clock>, pub tz: TimeZone, pub states: Arc<dyn StateReader>, pub bus: Bus,
                      pub dispatcher: Arc<dyn ActionDispatcher>, pub templates: Arc<Templates>, pub redact: Redactor }
pub struct Executor { pub deps: ExecDeps, /* scripts: OnceLock<Weak<dyn ScriptHost>> */ }
impl Executor {
    pub fn new(deps: ExecDeps) -> Arc<Self>;
    pub fn set_script_host(&self, host: Weak<dyn ScriptHost>);
    pub fn run_sequence<'a>(self: &'a Arc<Self>, steps: &'a [Step], scope: &'a mut Scope, path: &'a str)
        -> BoxFuture<'a, Result<Flow, StepError>>;
}
pub struct Scope { pub vars: Vars, pub trace: Trace, pub cancel: CancellationToken, pub depth: u32 }
impl Scope { pub fn child(&self) -> Scope; }   // cloned vars; same trace and cancel; same depth
#[derive(Clone, Default)] pub struct Trace(/* Arc<Mutex<Vec<StepTrace>>> */);
impl Trace { pub fn push(&self, t: StepTrace); pub fn snapshot(&self) -> Vec<StepTrace>; }
#[derive(Debug, PartialEq)] pub enum Flow { Next, Stop { reason: String, error: bool } }
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum StepError { #[error("{0}")] Failed(String), #[error("cancelled")] Cancelled }
#[async_trait]
pub trait ScriptHost: Send + Sync + 'static {
    /// Runs script `id` to completion inside the caller's trace and cancellation.
    async fn call_script(&self, id: &str, fields: serde_json::Map<String, Value>, parent: &Scope, path: &str)
        -> Result<Value, StepError>;
}
/// Every step module exposes this shape. `summary` goes into the trace.
pub(crate) type StepOut = Result<(Flow, String), StepError>;
// exec::call::run(ex, step, scope, path) -> StepOut    (X0)
// exec::{delay, stop, condition, if_}::run(...)        (XA)
// exec::{wait, repeat, parallel}::run(...)             (XB)

// ---- runner.rs, scripts.rs (R) ----
pub struct RunnerDeps { pub clock: Arc<dyn Clock>, pub tz: TimeZone, pub states: Arc<dyn StateReader>, pub bus: Bus,
                        pub dispatcher: Arc<dyn ActionDispatcher>, pub kv: Arc<dyn Kv>, pub location: Option<Location>,
                        pub catch_up: Duration, pub redact: Redactor, pub cancel: CancellationToken }
pub enum RunError { UnknownAutomation(String), UnknownScript(String), AlreadyRunning(String) }
impl Runner {
    pub fn validate(automations: &[Automation], scripts: &[Script], location: Option<&Location>) -> Result<(), Vec<String>>;
    pub async fn start(automations: Vec<Automation>, scripts: Vec<Script>, deps: RunnerDeps) -> Result<Arc<Runner>, Vec<String>>;
    pub async fn run_now(&self, id: &str) -> Result<Arc<RunRecord>, RunError>;
    pub async fn run_script(&self, id: &str, fields: serde_json::Map<String, Value>) -> Result<Arc<RunRecord>, RunError>;
    pub fn automations(&self) -> Vec<AutomationInfo>;            // sorted by id
    pub async fn recent_runs(&self, id: &str) -> Vec<RunRecord>; // newest first
    pub async fn shutdown(&self);                                 // cancels and waits up to 5 s
}

// ---- monitor.rs (M) ----
pub struct MonitorDeps { pub bus: Bus, pub dispatcher: Arc<dyn ActionDispatcher>, pub clock: Arc<dyn Clock>,
                         pub tz: TimeZone, pub cancel: CancellationToken }
pub fn spawn(config: MonitorConfig, deps: MonitorDeps) -> JoinHandle<()>;
```

### 5.7 `lar-api` (F0b)

```rust
// ---- hub.rs (F0b writes it in full: just the trait and types) ----
#[async_trait]
pub trait Hub: Send + Sync + 'static {
    fn states(&self) -> Arc<dyn StateReader>;
    fn plugins(&self) -> Vec<PluginInfo>;                         // every compiled-in plugin, configured or not
    fn automations(&self) -> Vec<AutomationInfo>;
    async fn runs(&self, automation: &str) -> Vec<RunRecord>;
    async fn run_automation(&self, id: &str) -> Result<RunRecord, HubError>;
    async fn call(&self, call: ActionCall) -> Result<Value, HubError>;          // script.<id> goes to the runner
    fn plugin_form(&self, domain: &str) -> Option<PluginForm>;
    async fn save_plugin_form(&self, domain: &str, values: serde_json::Map<String, Value>) -> Result<SaveOutcome, Vec<String>>;
    async fn save_plugin_text(&self, domain: &str, text: &str) -> Result<SaveOutcome, Vec<String>>;
}
pub struct PluginInfo { pub domain: String, pub configured: bool, pub health: Option<Health>,
                        pub entities: Vec<String>, pub actions: Vec<String> }
pub struct PluginForm {
    pub domain: String, pub schema: serde_json::Value,   // the plugin's config_schema, as JSON
    pub file: PluginFileView,
}
pub enum PluginFileView {
    Missing,
    UiOwned { values: serde_json::Map<String, Value>, secrets_set: Vec<String> },  // secret values never included
    HandWritten { text: String },                                                 // raw text, still with `!secret` references
}
pub enum SaveOutcome { Applied, AppliedButSetupFailed(String) }
#[derive(Debug, thiserror::Error)]
pub enum HubError { #[error("{0}")] NotFound(String), #[error("{0}")] Conflict(String), #[error("{0}")] BadRequest(String), #[error("{0}")] Failed(String) }

// ---- lib.rs (F0b writes it in full) ----
pub struct ApiState { pub hub: Arc<dyn Hub>, pub auth: Arc<auth::Auth> }
/// /api/ (open), the other /api routes and /ui (both behind auth), /login, /logout, /setup; "/" redirects to /ui/.
pub fn router(state: ApiState) -> axum::Router;
/// Serves with ConnectInfo<SocketAddr>; logs a warning when not bound to loopback.
pub async fn serve(listen: SocketAddr, router: axum::Router, cancel: CancellationToken) -> Result<BoundServer, ApiError>;

// ---- auth.rs (U1) ----
pub struct Auth { /* kv, api token, sessions, failure counter */ }
impl Auth {
    pub fn new(kv: Arc<dyn Kv>, api_token: String) -> Arc<Self>;
    pub fn generate_token() -> String;                     // 32 random bytes as hex
}
/// Inserted into request extensions by the auth middleware.
#[derive(Clone)] pub struct Session { pub csrf: String, pub via_token: bool }
pub async fn require_auth(/* axum::middleware::from_fn_with_state */) -> Response;
pub fn check_csrf(session: &Session, form_value: &str) -> Result<(), StatusCode>;   // token requests always pass
pub fn routes() -> Router<ApiState>;                     // /login /logout /setup and POST /api/lar/password
```

API routes (U2 builds them, except the password route, which is U1's). Everything except `GET /api/` needs auth:

| Method and path | Request | Response |
|---|---|---|
| `GET /api/` | | `{"message": "API running."}` |
| `GET /api/states` | | as in Phase 0 |
| `GET /api/states/{entity_id}` | | as in Phase 0 |
| `POST /api/services/{domain}/{service}` | a JSON object. `entity_id` (a string or a list) becomes the target; the other keys are data. | `[]`, or with `?return_response`, `{"changed_states": [], "service_response": <value>}`. An unknown action is `400 {"message"}`; a plugin error is `500 {"message"}`. |
| `GET /api/lar/plugins` | | `[PluginInfo]` as JSON |
| `GET /api/lar/automations` | | `[AutomationInfo]` |
| `GET /api/lar/automations/{id}/runs` | | `[RunRecord]`, newest first |
| `POST /api/lar/automations/{id}/run` | | the finished `RunRecord` (it waits for the run); `404` for an unknown id; `409` if it's already running |
| `POST /api/lar/password` | `{"password": "…"}`, API token only, at least 8 characters | `204` |

### 5.8 Plugin crates and the mock cloud (F0b: skeletons and config structs in full)

| Crate | Domain | Config (YAML) | Actions |
|---|---|---|---|
| `lar-plugin-home-connect` | `home_connect` | `client_id`, `client_secret` (writeOnly), `scope` (advanced, default `"IdentifyAppliance Monitor Control Settings"`), `api_base` (advanced, default `https://api.home-connect.com`), `stream_timeout_secs` (advanced, default 120) | service `home_connect.refresh`, `home_connect.login`; entity `switch.turn_on`, `switch.turn_off`, `select.select_option`, `button.press` |
| `lar-plugin-lg-thinq` | `lg_thinq` | `access_token` (writeOnly), `country` (default `"US"`), `region` (advanced, `aic`/`eic`/`kic`, default `aic`), `poll_interval_secs` (default 600; 0 = only on demand), `api_base` (advanced, optional, overrides `region`) | service `lg_thinq.refresh`; entity `select.select_option` |
| `lar-plugin-pushover` | `pushover` | `token` (writeOnly), `user` (writeOnly), `device` (optional), `sound` (optional), `api_base` (advanced, default `https://api.pushover.net`) | service `notify.pushover` |

Every config struct uses `deny_unknown_fields` and derives `JsonSchema`.

```rust
// tools/mock-cloud/src/lib.rs (F0b writes it in full)
pub struct MockCloud { pub addr: SocketAddr, pub home_connect: home_connect::Handle,
                       pub thinq: thinq::Handle, pub pushover: pushover::Handle, /* task */ }
/// Serves the three mocks under /home_connect, /thinq and /pushover on one port.
pub async fn start(listen: SocketAddr) -> std::io::Result<MockCloud>;
impl MockCloud { pub fn base(&self, service: &str) -> String; pub async fn stop(self); }  // base("thinq") = "http://<addr>/thinq"
// each module: #[derive(Clone, Default)] pub struct Handle(Arc<Mutex<…>>); pub fn router(h: Handle) -> axum::Router;
// main.rs: `mock-cloud --listen 127.0.0.1:18081`, prints `LISTENING <addr>`
```

### 5.9 `lar-platform` (F0b: signatures; V: bodies)

```rust
pub const SERVICE_LABEL: &str = "dev.lar.hub";   // one place to change when the name is decided (main plan §12)
pub struct ServiceSpec { pub exe: PathBuf, pub config_dir: PathBuf, pub log_file: PathBuf }
pub trait Runner { fn run(&self, program: &str, args: &[&str]) -> std::io::Result<(i32, String)>; }  // faked in tests
pub fn launchd_plist(spec: &ServiceSpec) -> String;
pub fn systemd_unit(spec: &ServiceSpec) -> String;
pub fn install(spec: &ServiceSpec, home: &Path, runner: &dyn Runner) -> Result<PathBuf, PlatformError>;
pub fn uninstall(home: &Path, runner: &dyn Runner) -> Result<(), PlatformError>;
pub fn status(runner: &dyn Runner) -> Result<String, PlatformError>;
/// A tracing writer that appends to `path` and rotates to `path.1` once the file passes `max_bytes`.
pub struct LogFile { /* … */ }
impl LogFile { pub fn open(path: &Path, max_bytes: u64) -> std::io::Result<Self>; }
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogFile { /* … */ }
```

### 5.10 The `lar` command line (F0b: the clap definitions in full)

```
lar serve   --config <dir> [--exit-when-ready] [--log-file <path>]     as in Phase 0, plus a log file (W1)
lar check   --config <dir>                                             also runs each plugin's setup offline (W1)
lar run     <automation_id>                                            waits; prints the outcome and trace (CLI)
lar call    <domain.name> [--target <entity_id>]... [--data <json>]    prints the response JSON (CLI)
lar status                                                             plugins, automations, entity count (CLI)
lar password                                                           reads one line from stdin (CLI)
lar service install|uninstall|status --config <dir>                    (CLI calls lar-platform)
```

Every command except `serve` and `check` finds the config directory from `--config` or the `LAR_CONFIG` environment variable. It reads `api.listen` from `lar.yaml` (if that's `0.0.0.0` or `::`, it uses loopback on the same port) and authenticates with `<config>/api-token`.

The exit codes for `run` and `call` are: 0 on success (`Ok`, `Stopped` or `ConditionsFalse`), 1 when the run or call failed, 2 when Lar can't be reached or rejects the token.

### 5.11 The Lar version of the midnight tasks (G writes these files; C1, G and E test them)

Ported from §2.1. The changes from HA's version are:
- `home_connect.refresh` replaces the reload hack (D4).
- Alerts go to `notify.pushover`.
- The disabled steps are removed.
- A dryer check and alert are added.

The entity ids match HA's, because both slugify the same appliance names ("Dishwasher", "Dryer").

`dev/config/automations/midnight_tasks.yaml`:
```yaml
id: midnight_tasks
alias: Midnight tasks
description: Start the dishwasher, then the dryer. Ported from HA's "Midnight tasks" on 2026-11-08.
triggers:
  - trigger: time
    at: "00:00:00"
conditions:
  - condition: state
    entity_id: binary_sensor.adult_is_home
    state: "on"
    enabled: false
actions:
  - action: script.run_dishwasher
    continue_on_error: true
  - wait_template: "{{ is_state('sensor.dishwasher_operation_state', 'run') }}"
    timeout: "00:02:00"
    continue_on_timeout: true
  - if:
      - condition: template
        value_template: "{{ not wait.completed }}"
    then:
      - action: notify.pushover
        continue_on_error: true
        data:
          title: "🧼 Dishwasher Error 🫧"
          message: "Midnight dishwasher start failed. ⚠️ Please check for an open door or authentication issues."
          priority: 1
  - action: script.start_dryer
mode: single
```

`dev/config/scripts/run_dishwasher.yaml`:
```yaml
alias: Run dishwasher
sequence:
  # Fresh state from the cloud (replaces HA's reload hack). On failure the entities go unavailable.
  - action: home_connect.refresh
  - if:
      - condition: state
        entity_id: sensor.dishwasher_operation_state
        state: run
    then:
      - stop: Dishwasher is already running
  - repeat:
      sequence:
        - action: switch.turn_on
          target:
            entity_id: switch.dishwasher_power
          continue_on_error: true
        - wait_template: "{{ is_state('switch.dishwasher_power', 'on') }}"
          timeout: "00:00:30"
        - if:
            - condition: state
              entity_id: sensor.dishwasher_operation_state
              state: pause
          then:
            - action: button.press
              target:
                entity_id: button.dishwasher_resume_program
              continue_on_error: true
          else:
            - action: select.select_option
              target:
                entity_id: select.dishwasher_active_program
              data:
                option: dishcare_dishwasher_program_auto_2
              continue_on_error: true
        - wait_template: "{{ is_state('sensor.dishwasher_operation_state', 'run') }}"
          timeout: "00:00:30"
      until: "{{ is_state('sensor.dishwasher_operation_state', 'run') or repeat.index >= 3 }}"
```

`dev/config/scripts/start_dryer.yaml`:
```yaml
alias: Start dryer
sequence:
  - action: lg_thinq.refresh
  - if:
      - condition: state
        entity_id: binary_sensor.dryer_remote_start
        state: "on"
    then:
      - action: select.select_option
        target:
          entity_id: select.dryer_operation
        data:
          option: start
      # New in Lar: HA never checked that the dryer actually started.
      - wait_template: "{{ is_state('sensor.dryer_current_status', 'running') }}"
        timeout: "00:02:00"
        continue_on_timeout: true
      - if:
          - condition: template
            value_template: "{{ not wait.completed }}"
        then:
          - action: notify.pushover
            continue_on_error: true
            data:
              title: Dryer
              message: "The dryer didn't start. Check that it's loaded and Remote Start is on."
              priority: 1
```

The `monitor` section (§5.5) catches anything these files don't. For example, an error from `lg_thinq.refresh` fails the run, and the monitor pushes "Midnight tasks failed".

---

## 6. Wave 0

### F0a: Contracts

- **Owns:** the [F0a] files in §5.2, the manifests of existing crates, and the call-site fixes that the contract changes force (the ntfy plugin, Phase 0 tests).
- **Steps:**
  1. Make the workspace changes in §5.1, except the new crates (F0b adds those).
  2. Write the §5.3 changes in full: `ActionKind`, `slugify`, `Redactor`, `runs.rs`, the `Event` change, the `Ctx` and `CtxBackend` additions, and `FakeBackend`.
  3. In `lar-core`, write `kv.rs` in full and the new `DispatchError` variants.
  4. Change the §5.4 signatures in `actions.rs`, `backend.rs` and `supervisor.rs`. Keep Phase 0 behavior where the new signature allows it (`start` returning an `Arc`, `shutdown(&self)`). Use `todo!()` only for `unregister`, `owner_of`, `apply`, `validate`, the entity-routing branch, and `CoreBackend`'s three new `CtxBackend` methods.
  5. `StoreHandle::close(&self)`.
  6. Write `lar-config/src/model.rs` in full as in §5.5, and add the `parse.rs`, `duration.rs` and `write.rs` modules with `todo!()` bodies. The custom `Deserialize` impls are `todo!()` too, so Phase 0's config tests get `#[ignore = "until card C1"]`.
- **Tests:**
  - `slugify`: "Dishwasher" → `dishwasher`; "LG Dryer 2" → `lg_dryer_2`; " Ève's  room " → `ve_s_room`; "!!!" → `unnamed`.
  - `Redactor`: longest value first; an empty value is ignored.
  - `RunRecord` and `RunOutcome` JSON round trips; `RunOutcome::Failed("x")` serializes as `{"kind":"failed","reason":"x"}`.
  - `FakeBackend` records `add_entities` and keeps kv per key.
  - `MemoryKv` round trip.
  - The Phase 0 tests that still compile still pass.
- **Done when:** `cargo check --workspace --all-targets --all-features` passes; the tests pass; the orchestrator has reviewed the diff closely.
- **Size:** about 700 lines, mostly transcribing §5.

### F0b: Skeletons

- **Needs:** F0a merged.
- **Owns:** the [F0b] files in §5.2, the new crates' manifests and stubs, and `#[ignore]` marks on Phase 0 tests that these stubs break.
- **Steps:**
  1. Create the five new crates with their manifests (each depends only on what its contracts need) and add them to the workspace.
  2. Write the plugin config structs in full, with doc comments (they become the form's help text), the `writeOnly` and `x-lar-advanced` extensions, and `#[serde(deny_unknown_fields)]`. Each plugin's `domain()` and `config_schema()` are real; everything else is `todo!()`.
  3. Write `mock-cloud`'s `lib.rs` and `main.rs` in full, with empty routers in the three modules.
  4. `lar-automation`:
     - Write `vars.rs` and `trigger/mod.rs` in full, plus the `exec/mod.rs` types. Every other module is a stub with its §5.6 signature.
     - Adapt Phase 0's `template.rs` to the new signatures, keeping its behavior (strict undefined, `now()`, variables passed in as context).
     - Move Phase 0's timer loop out of `runner.rs` into `trigger/timer.rs` as plain code for S2 to finish, and stub `runner.rs`.
  5. `lar-api`: write `hub.rs` and `lib.rs` in full; `auth.rs`, `services.rs`, `lar_routes.rs` and `ui/` are stubs, while `states.rs` keeps Phase 0's routes.
  6. `lar-platform`: signatures only.
  7. `crates/lar`:
     - Split `main.rs` into `main.rs` (the full §5.10 clap definitions, dispatching to modules), `serve.rs` (Phase 0's serve code, compiling against the new signatures, with the runner call stubbed), `hub.rs` (an empty `LarHub` struct and constructor), `cli.rs` (stubs) and `plugins.rs`.
     - `plugins.rs` is written in full: `new_plugin(domain)` and `compiled_in() -> &'static [&'static str]`, both gated on cargo features.
- **Tests:**
  - Each plugin's `config_schema()` marks its secret fields `writeOnly` (a snapshot of the field list).
  - `NextSlot` and `Trace` basics.
  - `mock-cloud` starts on port 0 and `base()` names the right prefixes.
  - `lar --help` lists every §5.10 command.
- **Done when:** `cargo check --workspace --all-targets --all-features` passes, and `cargo test --workspace --all-features` passes with the ignored tests listed in the report.
- **Size:** about 800 lines, mostly declarations.

---

## 7. Wave 1 (17 chunks; run 3–4 at a time, in the order of §3.1)

### A: Core: entity routing, runtime entities, plugin storage, reloadable plugins

- **Owns:** `crates/lar-core/src/actions.rs`, `backend.rs`, `supervisor.rs`, `tests/supervisor.rs`, `tests/support/`.
- **Build:**
  - **Routing.** Each `domain.name` maps to either one service handler or a map from owner to entity handler.
    - Registering an action as a service when another plugin already has it as a service is an error, as in Phase 0. So is registering the same name once as a service and once as an entity action.
    - For an entity action:
      1. No targets: `NoTarget`.
      2. Look up each target's owner with `owner_of`. A target with no owner is `UnknownEntity`; an owner that didn't register this action is `NotSupported`.
      3. Group the targets by owner, in order of first appearance, and call each owner once with just its targets. Each call gets Phase 0's 30 s timeout and panic isolation.
      4. Stop at the first error.
      5. The response is the owner's response if there was one owner, otherwise `{"<owner>": response, …}`.
  - **Runtime entities.** `add_entities` declares entities as `declare` does. It returns `OwnedByOther` if another plugin owns one of them (and adds none of the batch), and remembers each entity's `name`. `publish` adds `friendly_name` from that name when the plugin's attributes lack one.
  - **Storage.** `kv_get` and `kv_put` go to `Kv` under `plugin/<domain>/<key>`.
  - **Supervisor.**
    - Keep one slot per plugin: a cancellation token (a child of the root) plus the task running its retry or run loop. `start` returns `Arc<Supervisor>`.
    - `apply`:
      1. If the domain is running, cancel its slot and wait up to 5 s (abort after that).
      2. `registry.unregister(domain)`, and mark its entities `unavailable`.
      3. Run setup as in Phase 0. Ready → spawn the run loop and return `Ok`. Retry → spawn the retry loop and return `Err(msg)`. Fatal → `Err(msg)`.
      4. A domain that wasn't running before is simply started.
    - `validate` runs `setup` (5 s timeout) against a context whose backend accepts publishes without storing them, rejects nothing, and returns `None` from kv.
    - `shutdown(&self)` cancels the root, waits up to 5 s for every slot, then aborts what's left.
- **Tests:**
  1. Two plugins both register `switch.turn_on`. A call targeting `[switch.b1, switch.a1, switch.b2]` calls b with `[b1, b2]` and then a with `[a1]`, and the response is `{"b": …, "a": …}`.
  2. The three new `DispatchError`s, one test each.
  3. A service collision and a service-versus-entity clash are both rejected, and nothing from the rejected plugin is registered.
  4. `add_entities`: publishing works afterwards; a conflict gives `OwnedByOther` and leaves the batch out; `friendly_name` is filled in from the name, and a plugin-provided `friendly_name` wins.
  5. Plugins a and b both write the key "tokens", and `MemoryKv` holds `plugin/a/tokens` and `plugin/b/tokens`.
  6. `apply` on a running plugin: the old `run` sees cancellation; calls go to the new instance (test plugins carry a generation number); old actions the new setup no longer declares answer `UnknownAction`.
  7. `apply` with a failing setup returns `Err` and keeps retrying; a second `apply` with a good config replaces the retry loop.
  8. `apply` for a domain that wasn't running starts it.
  9. `validate` leaves the registry and states untouched.
  10. Every Phase 0 supervisor test passes, including the shutdown timings.
- **Size:** about 450 lines.

### C1: Config parsing

- **Owns:** `crates/lar-config/src/parse.rs`, `duration.rs`, `load.rs`, `tests/load.rs`, `tests/fixtures/`.
- **Build:**
  - Custom `Deserialize` impls for `Trigger`, `Condition`, `Step` and the repeat, if and parallel bodies:
    - Read the map's keys first, then decide the kind. Use `trigger:` (accept `platform:` as an older alias) for triggers, `condition:` for conditions, and for steps the first key present out of `action`, `delay`, `wait_template`, `repeat`, `if`, `parallel`, `stop`, `condition`.
    - Errors must name the file and line. Read serde-saphyr's docs for how it attaches locations to custom errors, and report what you found.
  - **Shorthand forms:**
    - Conditions: a bare template string in any condition list, and in `if:`, `until:` and `while:`, which also accept a single condition rather than a list.
    - `entity_id`, `state`, `weekday`, `at`, `from` and `to` accept one item or a list.
    - `target.entity_id` only; `device_id` and `area_id` are rejected with "device and area targets aren't supported; use entity_id".
  - **Durations** (`duration.rs`). `fixed` rejects templates; sun offsets allow a sign. Accepted inputs:

    | Input | Result |
    |---|---|
    | `"00:02:00"` | 120 s |
    | `"01:30"` | 1 h 30 min (HA reads `HH:MM`) |
    | `"1:02:03.5"` | 3,723.5 s |
    | `90` / `1.5` / `"90"` | 90 s / 1.5 s / 90 s |
    | `{minutes: 2}` | 120 s |
    | `{days: 1, hours: 1, minutes: 1, seconds: 1, milliseconds: 500}` | 90,061.5 s |
    | `"{{ 5 }}"` | `Template` (only where templates are allowed) |
    | `"-3600"`, `"-01:00:00"` | −1 h (only for `offset`) |
    | `"abc"`, `"1:2:3:4"`, `{weeks: 1}`, `{minutes: "x"}`, a negative value outside `offset` | errors that quote the value |

  - **The loader:**
    - Reads `scripts/*.yaml`; each stem must match `[a-z0-9_]+`.
    - Keeps every Phase 0 check, and adds checks that script ids are unique and that a step's `action` is `domain.name`.
    - Applies `!secret` to scripts as well.
    - Ignores the HA keys listed in §5.5.
    - Implements `load_plugin`, `load_plugin_text`, `load_automation_file` and `load_script_file`.
    - Fills `Config::redact` from the secrets.
  - Leave template syntax, trigger time formats and entity ids to `lar check` (the runner validates them).
- **Tests:**
  - Each §5.11 file parses to the expected model. Write them into fixtures; G owns the copies in `dev/config`.
  - The §2.1 HA forms parse too, after swapping device steps for entity steps. That covers list-shaped `until:` and `state: ["on"]`.
  - Every step kind with every option.
  - The duration table.
  - Errors with lines: an unknown step key (line of that step), an unknown trigger platform, `device_id` in a target, a bad duration, two errors in one file (both reported).
  - Unquoted `state: on`: find out what serde-saphyr does (YAML 1.2 reads `on` as a string; YAML 1.1 as a boolean). If it comes back as a boolean, reject it with "quote it: \"on\"". A test pins the behavior either way.
- **Size:** about 650 lines, much of it tests and fixtures.

### C2: Writing config from the UI

- **Owns:** `crates/lar-config/src/write.rs`, `tests/write.rs`.
- **Build:** §5.5's write functions.
  - `plugin_file`: `UiOwned` when the file starts with `UI_HEADER`'s first line, `HandWritten` when it doesn't, `Missing` when there's no file.
  - `render_ui_plugin_file`: the header, then each key in the map's order, as `key: <serde_json compact>` (JSON is valid YAML), or `key: !secret <domain>_<key>` for secret fields.
  - `set_secrets`: replace a line matching `^name:` and keep everything else. Refuse when the existing value continues onto the next line (a block scalar or an indented continuation). Append new names at the end.
  - Writes go to a temporary file in the same directory followed by a rename. `secrets.yaml` is mode 0600 on Unix.
- **Tests:**
  - **Round trip.** For each tricky string, `render_ui_plugin_file` followed by `load_plugin_text` and parsing as YAML gives the same values: `a: b`, `#x`, `"q"`, `'s'`, `  lead`, `yes`, `on`, `null`, `~`, `0123`, `1e3`, `é🦀`, a newline, a backslash, and the empty string. The same goes for numbers, booleans and string lists.
  - **Secrets.** A secret field becomes a `!secret` line, and `set_secrets` writes the value.
  - **Preserving the file.** Comments, blank lines and other keys in `secrets.yaml` survive. Replacing an existing key changes only that line. A multi-line value is refused. A missing `secrets.yaml` is created with 0600.
  - Detecting ownership.
- **Size:** about 300 lines.

### T: Templates with HA's helpers

- **Owns:** `crates/lar-automation/src/template.rs`, `tests/template.rs`.
- **Build** on minijinja 3 with `UndefinedBehavior::Strict`. In a template, a state object is `{entity_id, state, attributes, last_changed, last_updated, domain, object_id, name}`, where `name` is the `friendly_name` attribute or else the object id.
  - **Functions:**
    - `states(id)`: the state string, or `"unknown"` if the entity doesn't exist.
    - `states.<domain>.<object_id>`: the state object, or undefined. `states` is a callable minijinja `Object`.
    - `is_state(id, value_or_list)`: a missing entity is false.
    - `state_attr(id, name)`: the value, or `none`.
    - `is_state_attr(id, name, value)`.
    - `has_value(id)`: false for missing, `unknown` and `unavailable`.
    - `now()`: an object with `year`, `month`, `day`, `hour`, `minute`, `second`, `weekday` (Monday is 0), `isoweekday`, `isoformat()`, `strftime(fmt)` and `timestamp()`. It displays as RFC 3339 in the home zone (D13).
    - `today_at("HH:MM[:SS]")`: the same kind of object, for today.
    - `as_timestamp(x)`: seconds as a float, from a date object or an RFC 3339 string.
  - **Filters:** `state_attr` and `is_state` as filters (so `map('state_attr', 'friendly_name')` works). Also `float(default)` and `int(default)`, which return the default when parsing fails, and `iif(if_true, if_false)`. The builtins `map`, `join` and `default` must work, including `default` on an undefined value in strict mode.
  - **`render_value` (native types).** Only for strings where `is_template` is true. Trim the result, then:
    - `true`/`True` → true and `false`/`False` → false
    - a whole i64 → integer
    - a finite float → float
    - `none`/`None` → null
    - text that starts with `[` or `{` and parses as JSON → that JSON
    - anything else stays a string

    Strings without template syntax are never converted.
  - **`eval_bool`** is HA's `result_as_boolean`: trim and lowercase; `true`, `yes`, `on`, `enable` and `1` are true; any non-zero number is true; everything else is false.
- **Tests:** a table of template, states, variables and expected result. It includes:
  - every case above
  - the two §5.11 wait templates
  - `repeat.index >= 3` with `repeat = {index: 3}`
  - the alarm automation's `map('state_attr', 'friendly_name') | join(', ') | default('Unknown')`
  - `{{ 0.7 }}` → 0.7, `{{ 1 }}` → 1, `"1"` (no template) → `"1"`
  - an undefined variable → error
  - `now().hour` at a fake time in America/Los_Angeles
- **Size:** about 450 lines.

### K: Conditions

- **Owns:** `crates/lar-automation/src/condition.rs`, `tests/condition.rs`.
- **Rules (HA's):**

  | Condition | True when |
  |---|---|
  | `state` | **every** listed entity's state (or `attribute` value, compared as a string) is one of `state`. With `for`, it has also been in that state for at least `for` (`now − last_changed`). A missing entity is false. |
  | `numeric_state` | for every entity, the value (the state, `attribute`, or `value_template` rendered with `state` as a variable) parses as f64, is above `above` and below `below` (both strict), and at least one bound is set. A value that doesn't parse is false, logged at debug. |
  | `template` | `eval_bool(value_template)` |
  | `time` | the local time in `tz` is ≥ `after` and < `before`. When `after > before`, the window wraps midnight. `weekday` limits the days. A missing bound is open. |
  | `and` / `or` / `not` | `not` is true when none of its conditions is true |
  | `enabled: false` | true, and skipped, at any depth |

  `validate` reports template compile errors and bad time strings, and `numeric_state` with neither `above` nor `below`.
- **Tests:** every row, `time` across midnight (`after: "22:00"`, `before: "06:00"` at 23:00, 05:59, 06:00 and 12:00), a missing entity, `for` both met and not met, the template shorthand.
- **Size:** about 300 lines.

### X0: The executor's core loop and the call step

- **Owns:** the bodies in `crates/lar-automation/src/exec/mod.rs`, `exec/call.rs`, `tests/exec_core.rs`.
- **Build:**
  - **`run_sequence`.** For each step in order:
    1. If the scope is cancelled, return `Err(Cancelled)`.
    2. If `enabled: false`, push a `Skipped` trace and move on.
    3. Otherwise dispatch on `StepKind` to the step's module, timing it.
    4. `Ok((Flow::Next, summary))`: push `Ok` and continue.
    5. `Ok((Flow::Stop{..}, summary))`: push `Ok` and return that `Stop`.
    6. `Err(Failed(e))` with `continue_on_error`: push `ErrorContinued(e)` and continue (it covers every failure except cancellation).
    7. `Err(Failed(e))` without it: push `Failed(e)` and return the error.
    8. `Err(Cancelled)`: push `Failed("cancelled")` and return it.

    Paths are `<path>/<index>`. Summaries and errors go through `Redactor`. Recursion goes through `Box::pin`.
  - **Call step.**
    - `script.<id>` goes to the script host (`Failed("scripts are not available")` if there's none).
    - Otherwise:
      1. Render each target entity id (templates are allowed) and check it with `EntityId::new`.
      2. Render `data` with `render_value`.
      3. Split the action at the first `.` and dispatch.
      4. With `response_variable`, store the response in `scope.vars`.
    - The summary is `"<action> → <targets>"`, or just the action.
    - `DispatchError` becomes `Failed(e.to_string())`.
- **Tests** (fake dispatcher, `FakeScriptHost`, paused time):
  1. Steps run in order and the trace has paths `actions/0…`.
  2. `enabled: false` → `Skipped`, and nothing is dispatched.
  3. `continue_on_error` keeps going after a dispatch error, recorded as `ErrorContinued`.
  4. An error without it stops the sequence.
  5. Cancelling stops before the next step.
  6. Templates in data and target, with native types.
  7. `response_variable`.
  8. `script.x` goes to the host with the rendered `data` as its fields.
  9. A secret value in an error message comes out as `<secret>`.
  10. Trace summaries are capped at 300 characters, and traces at 500 entries.

  Until XA and XB merge, the tests use only call steps.
- **Size:** about 350 lines.

### S2: Time triggers and catch-up after a restart

- **Owns:** `crates/lar-automation/src/trigger/timer.rs`, `trigger/time.rs`, `schedule.rs`, `tests/trigger_time.rs`, `tests/schedule.rs`.
- **Build:**
  - Finish Phase 0's timer loop in `timer.rs`. It re-reads the wall clock at least every 5 min and never fires twice for one deadline. When the wall clock reaches the deadline, it sends a `TriggerEvent` with `scheduled = deadline` and `fired_at = now`, then computes the next deadline strictly after `max(now, deadline)`.
  - **Lateness is no longer decided here.** The runner reads `fired_at − scheduled` and decides between running and `Missed`.
  - Time triggers take a list of `at` values and `weekday`. Each `at` uses Phase 0's `DailyAt` and `next_fire` unchanged. `NextSlot` holds the earliest upcoming deadline.
  - **Catch-up after a restart.** At arm time, read `lar/last_fire/<automation>` from `kv` (an RFC 3339 string).
    - If it exists, find the latest deadline `d` with `last_fire < d ≤ now` by walking `next_fire` forward from `max(last_fire, now − 8 days)`. If there is one, send its event at once.
    - With no record (a fresh install), send nothing.
    - The runner, not this card, writes `last_fire`.
  - `trigger.vars`: `{"platform": "time", "now": <RFC 3339 local>, "id": …, "idx": "<n>", "description": "time"}`. `summary`: `"time 00:00:00"`.
- **Tests** (paused time, `FakeClock`, `MemoryKv`):
  - Phase 0's B2 timer cases, ported: it fires at the deadline and again 24 h later; a jump of 10 min or 3 h past the deadline gives one event whose `fired_at` shows the lateness; a backward jump gives no early fire and never two fires; cancellation stops it.
  - Two `at` values in one trigger.
  - Weekdays.
  - Catch-up with `last_fire` = yesterday 00:00 when Lar starts at today 00:20 → one event with `scheduled` = today 00:00.
  - The same with last_fire = today 00:00 → nothing.
  - No record → nothing.
  - Down for 3 days → one event, for the latest deadline only.
  - `NextSlot` updates.
  - Phase 0's `schedule.rs` tests still pass.
- **Size:** about 350 lines.

### S1: State and numeric_state triggers

- **Owns:** `crates/lar-automation/src/trigger/state.rs`, `tests/trigger_state.rs`.
- **Build:** subscribe to the bus, before reading anything, and look at `StateChanged` for the listed entities. On `Lagged`, log a warning and carry on: events missed while lagging are lost, as in HA under overload.
  - **State triggers (HA's rules):**
    - If any of `from`, `to`, `not_from` or `not_to` is given, only changes of the state value count; with none given, attribute changes count too.
    - With `attribute`, compare that attribute's value (as a JSON string) instead of the state.
    - `to: ~` means any change of state.
    - `from` and `to` lists match any item.
    - A new entity (`old: None`) has a `from` value of null, which matches no `from`.
  - **Numeric triggers** fire when the value crosses from not matching to matching. `above` and `below` are strict, as in K.
  - **`for`:** on a match, start a timer (template durations are rendered when the trigger fires). Any later change for that entity that no longer matches cancels it; attribute-only changes don't. When it ends, fire with the state at the time of the match.
  - **Trigger variable:**
    - `{"platform", "entity_id", "from_state", "to_state", "for", "attribute", "id", "idx", "description"}`, with state objects shaped as in T.
    - `numeric_state` adds `above` and `below`.
    - `summary`: `"state sensor.x: ready → run"`.
  - Events go out with `try_send`; if the channel is full, drop the event with a warning.
- **Tests:** every rule above as one case each, `for` met and then cancelled, numeric crossing (not firing again while it stays above), the trigger variable's shape, and cancellation.
- **Size:** about 400 lines.

### HA: Home Connect client, event-stream parser, key names, and mock

- **Owns:** `plugins/home_connect/src/sse.rs`, `api.rs`, `keys.rs`, `plugins/home_connect/tests/api.rs`, `tools/mock-cloud/src/home_connect.rs`.
- **Build:**
  - **`sse.rs`.** An incremental parser: `feed(&[u8]) -> Vec<SseEvent { event, data, id }>`.
    - It handles `\n` and `\r\n` line ends, multi-line `data` (joined with `\n`), comment lines starting with `:`, a field with no colon, and an optional space after the colon.
    - An event is dispatched at each blank line.
    - An event larger than 1 MiB is an error.
  - **`keys.rs`.**
    - `program_option(key)`: replace each `.` with `_`; put `_` between a lowercase letter or digit and a following uppercase letter, and between a letter and a following digit; then lowercase. `Dishcare.Dishwasher.Program.Auto2` → `dishcare_dishwasher_program_auto_2`; `Eco50` → `eco_50`; `PreRinse` → `pre_rinse`; `Quick45` → `quick_45`; `NightWash` → `night_wash`.
    - `enum_value(value)`: the last `.` segment in snake case. `BSH.Common.EnumType.OperationState.DelayedStart` → `delayed_start`.
  - **`api.rs`.** `HcApi { http, base }`, with typed calls that each take an access token:
    - `appliances()`
    - `status(ha_id)`
    - `setting(ha_id, key)`
    - `active_program(ha_id)`, where HTTP 404 means none is active
    - `available_programs(ha_id)`
    - `set_power(ha_id, on)`: `PUT settings/BSH.Common.Setting.PowerState` with `{"data":{"key","value":"BSH.Common.EnumType.PowerState.On"|"…Off"}}`
    - `start_program(ha_id, key)`: `PUT programs/active` with `{"data":{"key","options":[]}}`
    - `resume(ha_id)`: `PUT commands/BSH.Common.Command.ResumeProgram` with `{"data":{"key","value":true}}`
    - `events(token) -> reqwest::Response`
    - The OAuth calls: `device_start(client_id, scope)`, `device_poll(…)` and `refresh(…)`.

    Errors are `HcError { status, key, description, retry_after }`; a 429's `Retry-After` is parsed. Each request has a 20 s timeout, except the event stream. Headers follow §2.2, plus `Accept-Language: en-US`.
  - **Check two facts in Home Connect's docs and report them:** whether `Monitor`, `Control` and `Settings` are valid scope names (if not, propose `IdentifyAppliance Dishwasher` as the default, as a contract change request against F0b's config struct), and the exact `grant_type` value for the device flow.
  - **Mock.**
    - It keeps a list of appliances (default: one dishwasher, "Dishwasher", haId `BOSCH-SHX78CC5UC-68A40E000001`, connected, power off, door closed, remote start allowed, `Ready`) and checks bearer tokens it issued.
    - Device flow: auto-approve after one `authorization_pending` by default. It accepts `grant_type=device_code` and RFC 8628's URN.
    - The event stream sends KEEP-ALIVE every `keepalive` (default 55 s; tests set milliseconds) and STATUS, NOTIFY or EVENT whenever simulated state changes.
    - Simulation (delays default to 0.5 s, so E's end-to-end test stays fast):
      - Power-on turns the power on after `power_delay`.
      - A program start with the door closed and the appliance on goes to `Run` after `run_delay`.
      - With the door open, a program start is `409 {"error":{"key":"SDK.Error.WrongDoorState"}}`.
      - Resume from `Pause` goes to `Run`.
    - **Hooks:**
      - `power_on_times_out` (answer 504 after the delay but turn on anyway, as in Oct 5–7)
      - `drop_streams()` and `go_silent()`
      - `expire_tokens()`, which makes the next request 401
      - `fail_next(n, status)`
      - `set_operation_state(…)`, `set_door(…)`, `disconnect()` and `connect()`
      - a request log
- **Tests** (against the mock, real time, short delays):
  - SSE parser cases, including frames split across `feed` calls at every byte.
  - The key tables.
  - Every API call.
  - A 409's error key comes through.
  - A 429 with `Retry-After`.
  - A 401 is a distinct error.
  - Device flow: start, one pending answer, then tokens.
  - Refresh.
  - The event stream delivers KEEP-ALIVE, then a STATUS after the simulated door opens.
- **Size:** about 700 lines.

### P: Pushover plugin and mock

- **Owns:** `plugins/pushover/**` (except the F0b config struct), `tools/mock-cloud/src/pushover.rs`.
- **Build:** the action `notify.pushover`.
  - **Data:** `message` (required), `title`, `priority` (−2 to 2), `sound`, `url`, `url_title`, `ttl`, `retry`, `expire`, `device`, and `html` (a boolean, sent as `1`).
  - **Before sending:**
    - Truncate `message` to 1,024 characters and `title` to 250, never splitting a character.
    - Priority 2 without `retry` or `expire` defaults to 60 and 3,600, and both are clamped to the allowed range.
    - The config's `device` and `sound` apply unless the data overrides them.
  - **Sending:** form-encoded `POST {api_base}/1/messages.json` with a 6 s timeout per request. A 5xx or network error is retried after 5 s, at most twice; 6 + 5 + 6 + 5 + 6 = 28 s stays inside the 30 s call timeout. A 4xx is not retried and becomes an error listing Pushover's `errors`.
  - **Returns** `{"request": …}`, plus `receipt` when present.
  - **The plugin owns no entities.** Its health is `Ok` after a successful send and `Degraded` after a failed one.
  - **Mock:** records messages, checks `token` and `user` against configured values (400 otherwise), and has hooks for `fail_next(n, status)` and a `429` quota error.
- **Tests:** the right form fields; truncation of multibyte text; the priority-2 defaults; a 500 retried and then succeeding; a 400 not retried, with the error text; the secrets don't appear in errors; `pushover_live` (`#[ignore]`).
- **Size:** about 350 lines.

### L: LG ThinQ plugin and mock

- **Owns:** `plugins/lg_thinq/**` (except the F0b config struct), `tools/mock-cloud/src/thinq.rs`.
- **Build:**
  - **Requests.**
    - Headers as in §2.2. `x-message-id` is base64url (written by hand, about 15 lines) of 16 bytes from `ring::rand::SystemRandom`, without padding.
    - `x-client-id` is a UUID v4 made the same way. It's created once and kept in kv as `client_id`.
    - `api_base` defaults to `https://api-{region}.lgthinq.com`.
  - **Startup (`run`):**
    1. `GET devices`. Keep `DEVICE_DRYER` and `DEVICE_WASHER` and log the others as skipped.
    2. For each kept device, the prefix is `slugify(alias)`, with `_2` and so on for duplicates. Add its entities with `add_entities`.
    3. Fetch each state, then poll every `poll_interval_secs` (0 = never).
  - **Entities per device:**
    - `sensor.<p>_current_status`: `runState.currentState`, lowercased
    - `binary_sensor.<p>_remote_start`: `remoteControlEnable.remoteControlEnabled`
    - `select.<p>_operation`: state `unknown`; attribute `options` = `[start, stop, power_off]`

    The `state` response can be a dict or a list of per-location dicts; use the first entry of a list.
  - **`select.select_option`** with `option` in `options`:
    1. `POST devices/{id}/control` with `{"operation": {"<dryer|washer>OperationMode": "<OPTION in upper case>"}}`.
    2. Then poll every 5 s for up to 2 min, until `currentState` changes or the run is cancelled. This happens in the background; the action returns as soon as the POST succeeds.
  - **`lg_thinq.refresh`** fetches every device's state. On failure, those entities become `unavailable` and the action returns the error.
  - **Errors** become `"<code>: <message>"`. Health is `Ok` after a successful request and `Down` after 3 failures in a row.
  - **Mock:** checks every required header (400 with a clear message if one is missing or malformed). It has one dryer, alias "Dryer", with `remoteControlEnabled` true and `INITIAL`. START moves to `RUNNING` after `run_delay` (default 1 s) when remote control is on, and is an error otherwise. Hooks: `set_remote(…)`, `set_state(…)`, `fail_next(n, status)`, and a request log.
- **Tests:**
  - The header formats: `x-message-id` is 22 characters of URL-safe base64; `client_id` stays the same across restarts (FakeBackend kv).
  - Discovery adds the three dryer entities.
  - `refresh` publishes the states.
  - Starting the dryer polls until `running`.
  - Remote control off gives an error.
  - Failures make the entities `unavailable`.
  - Both state shapes, dict and list.
  - The PAT never appears in `Debug` or in errors.
  - `lg_live` (`#[ignore]`) lists Jim's devices.
- **Size:** about 550 lines.

### U1: Authentication

- **Owns:** `crates/lar-api/src/auth.rs`, `crates/lar-api/templates/login.html`, `setup.html`, `crates/lar-api/tests/auth.rs`.
- **Build (D7):**
  - **Who's let in:**
    - `Authorization: Bearer <api token>`, compared in constant time with `ring::constant_time`.
    - A `lar_session` cookie for a live session. Cookies are `HttpOnly; SameSite=Strict; Path=/; Max-Age=2592000`. Sessions live in memory for 30 days, so they're lost on restart.
  - **When nobody is let in:**
    - `/ui/**` redirects with 303 to `/login?next=<path>`.
    - `/api/**` returns `401 {"message": "Unauthorized"}`.
  - **The password:**
    - It's stored in kv `lar/ui_password` as `pbkdf2-sha256$600000$<hex salt>$<hex hash>` (16-byte salt, 32-byte hash), hashed and verified in `spawn_blocking`.
    - `/setup` sets the first one. It's only served when no password exists and the peer is loopback (`ConnectInfo`); otherwise it's 404.
    - `POST /api/lar/password` (token only, at least 8 characters) changes it.
  - **Logging in:**
    - After 5 failures in a row, `/login` answers 429 for 30 s; a success resets the count.
    - `POST /logout` ends the session.
  - **CSRF:**
    - Each session has a random token, exposed as `Session.csrf`.
    - `check_csrf` passes token-authenticated requests.
    - A POST whose `Origin` header's host differs from `Host` gets 403 in the middleware.
  - **Pages:** login and setup are standalone HTML (minijinja, auto-escaped, no JavaScript).
- **Tests:**
  - A missing, wrong or right token.
  - The full session flow: setup from loopback, login, a page, logout.
  - Setup from a non-loopback peer → 404.
  - Setup when a password already exists → 404.
  - Lockout after 5 failures.
  - A foreign `Origin` → 403.
  - A CSRF mismatch.
  - The stored hash format, and that the password itself never appears in logs or the kv value.
  - The hashing runs off the runtime thread (a `current_thread` test that keeps ticking a timer during login).
- **Size:** about 450 lines.

### U2: API routes

- **Owns:** `crates/lar-api/src/services.rs`, `lar_routes.rs`, `states.rs`, `testing.rs`, `crates/lar-api/tests/api.rs`.
- **Build:**
  - The routes in §5.7, except `POST /api/lar/password`.
  - `testing.rs` (feature `testing`): a `FakeHub` with settable states, plugins, automations and runs. It records every call and save, and has scripted answers for `run_automation` and `call`.
  - Map `HubError` to statuses: NotFound → 404, Conflict → 409, BadRequest → 400, Failed → 500. Bodies are always `{"message"}`.
  - Make sure `entity_id` handling matches HA's: a string or a list, removed from the data.
- **Tests:** every route via `tower::ServiceExt::oneshot` with `FakeHub` and a test `Auth`; the exact JSON shapes; `?return_response`; the error mapping; and that a request without auth gets 401 on each route except `/api/`.
- **Size:** about 400 lines.

### U3: The web UI

- **Owns:** `crates/lar-api/src/ui/**`, `crates/lar-api/templates/` (except U1's two files), `crates/lar-api/tests/ui.rs`.
- **Build** (feature `ui`, D6). Use minijinja with auto-escaping for every template, compiled in with `include_str!`. One small stylesheet, no JavaScript, and every POST carries `csrf` and ends with a 303 redirect. Pages:
  - **`/ui/` (status).**
    - Plugins: health, with a "Set up" link for compiled-in plugins that aren't configured yet.
    - Automations: alias, next fire (local time), and the last run's outcome and time, each with a "Run now" link.
    - Entities: id, state, `last_changed`.
  - **`/ui/automations/{id}`.**
    - The last 20 runs. Each is a `<details>` with its trace: path, kind, summary, duration and result, with failures highlighted.
    - "Run now" opens a confirmation page ("This starts real appliances. Run *Midnight tasks* now?"). Posting it waits for the run and shows its record.
  - **`/ui/plugins/{domain}`.**
    - Health, entities and actions.
    - The config form, or a raw text editor for a hand-written file.
    - "Connect" when the plugin declares `<domain>.login`. Posting it calls the action and shows the link (opening in a new tab), the code, and the remaining time. That page refreshes every 5 s with `<meta http-equiv="refresh">` and shows the plugin's health, until health is `Ok`.
    - "Send test message" when the plugin declares any `notify.*` action. It sends `{"title": "Lar", "message": "Test message from Lar"}`.
  - **The form, generated from the JSON Schema:**

    | Schema | Field |
    |---|---|
    | `string` | text input |
    | `writeOnly` string | password input. It's left empty; the placeholder says "set; leave empty to keep" if a value exists. Empty on save means keep the old value. |
    | `integer`, `number` | number input (`step=1` for integers) |
    | `boolean` | checkbox, with a hidden field so an unchecked box submits false |
    | `enum` of strings | `<select>` |
    | `array` of strings | comma-separated text |
    | a type list including `null` (`Option`) | optional; an empty value is left out |
    | `x-lar-advanced` | inside `<details>Advanced</details>` |
    | anything else (objects, other arrays) | the page offers the raw text editor only |

    `description` is the help text, `default` the placeholder, and `required` is enforced on both sides. On save, convert the strings to JSON by type and call `save_plugin_form`. Show its errors next to the form, keeping what was typed (never the secrets). `AppliedButSetupFailed` shows as a warning.
- **Tests** (`FakeHub`, a test session):
  - Each page renders, and the HTML has the expected parts (`contains` checks).
  - A secret value is never present in any page.
  - Form conversion for each schema row.
  - An empty secret field means keep.
  - The confirmation step for "Run now".
  - Connect shows the code.
  - A missing CSRF → 403.
  - Escaping: an entity state of `<script>` is escaped.
  - Hand-written files get the text editor.
- **Size:** about 700 lines (templates included). If it runs long, split the plugin pages into U3b.

### M: The monitor

- **Owns:** `crates/lar-automation/src/monitor.rs`, `tests/monitor.rs`.
- **Build:** subscribe to the bus and react to these events:
  - **`AutomationRan`, failure** (`is_failure()`, and only for automations, not `script.*`). Send:
    - title `Lar: <alias or id> failed`
    - message `<reason>`, plus `(at <path of the last Failed or ErrorContinued step>)` if there is one
    - `config.data` merged in

    At most one alert per automation per 15 min. The next one adds "(N more failures since the last alert)".
  - **`AutomationRan`, success** (`Ok`, `Stopped` or `ConditionsFalse`), when the local date ≤ `report_every_run_until`. Send:
    - title `Lar: <alias> ✓`
    - message `Finished in <duration>.`, or for `Stopped`, `Stopped: <reason>.`
    - `report_data` merged in
  - **`PluginHealth`.** When a plugin has been `Down` for longer than `plugin_down_after`, send `Lar: <domain> is down` with the reason, once per outage. When it's back to `Ok`, send `Lar: <domain> recovered`. Check every 60 s.

  Send through the `notify` actions in order, until one succeeds. If they all fail, log an error and don't retry; this must never loop. Never alert through a plugin that's down: skip any `notify.<name>` action while the plugin with domain `<name>` is `Down` (by convention, `notify.pushover` belongs to `pushover` and `notify.ntfy` to `ntfy`).
- **Tests** (paused time, fake dispatcher):
  - Failure → an alert with the step path.
  - The 15-min throttle and its count.
  - Success reporting on and after `report_every_run_until`, at the date boundary in America/Los_Angeles.
  - `Missed` counts as a failure.
  - Plugin down for 9 min then up → nothing; for 11 min → down, then recovered.
  - The first notify action fails → the second is used.
  - A down Pushover is skipped.
  - Script runs are ignored.
- **Size:** about 350 lines.

### V: Background service and log file

- **Owns:** `crates/lar-platform/src/service.rs`, `logfile.rs`, `crates/lar-platform/tests/`.
- **Build:**
  - **`launchd_plist`.**
    - `Label` = `SERVICE_LABEL`.
    - `ProgramArguments` = `[exe, serve, --config, <dir>, --log-file, <log>]`.
    - `RunAtLoad` true; `KeepAlive` = `{SuccessfulExit: false}`, so a crash restarts it and a clean stop doesn't; `ThrottleInterval` 10; `ProcessType` `Standard`.
    - `StandardOutPath` and `StandardErrorPath` = `<log dir>/lar.stdio.log`, for panics before logging starts.
    - `EnvironmentVariables` `{LAR_LOG: info}`.
    - Escape XML in paths.
  - **`systemd_unit`.** A user unit with `ExecStart=<exe> serve --config <dir> --log-file <log>`, `Restart=on-failure` and `RestartSec=10`.
  - **`install`.**
    - macOS: write `~/Library/LaunchAgents/<label>.plist`, with logs in `~/Library/Logs/Lar/`. Run `launchctl bootout gui/<uid>/<label>` (ignoring failure), then `launchctl bootstrap gui/<uid> <plist>`. Get the uid from `id -u`.
    - Linux: write `~/.config/systemd/user/lar.service` and run `systemctl --user daemon-reload` and `systemctl --user enable --now lar`. Print a hint about `loginctl enable-linger` (needed to start at boot without logging in).
  - **`uninstall`** reverses it; **`status`** runs `launchctl print gui/<uid>/<label>` (or `systemctl --user status lar`) and returns `running (pid N)`, `stopped` or `not installed`.
  - **`LogFile`** appends to the file. At 10 MB (`max_bytes`) it renames the file to `.1` (replacing any old one) and starts a new one, checking the size on each write. Writes are line-buffered.
- **Tests:** golden plist and unit text (paths with spaces and `&`); `install` and `uninstall` against a temporary home with a fake `Runner` that records commands (no real launchctl); `status` parsing from captured `launchctl print` output; rotation at the limit; no partial lines across a rotation.
- **Live check** (wave 5, by the orchestrator): install, `status` says running, kill the process and launchd restarts it, uninstall.
- **Size:** about 350 lines.

### Q (optional): Footprint harness carry-overs from Phase 0

- **Owns:** `xtask/src/idle.rs`, `sample.rs`, `xtask/tests/`.
- **Build:** `cargo xtask idle` also writes `<result>.samples.csv` (`t_s`, `rss_bytes`, `cpu_pct`, `threads`, `wakeups`) and `<result>.stderr.log` (lar's stderr) next to the JSON. Optionally, find out why macOS wakeup counts read 0 in one run and 624 a minute in another, and write the answer up in `bench/findings/Q-wakeups.md`.
- **Tests:** the CSV columns and row count for a short run against a stub; the stderr file is captured.
- **Size:** about 150 lines.

---

## 8. Wave 2 (6 chunks)

### XA: Simple steps

- **Needs:** X0, T and K merged.
- **Owns:** `crates/lar-automation/src/exec/delay.rs`, `stop.rs`, `condition.rs`, `if_.rs`, `tests/exec_simple.rs`.
- **Rules:**

  | Step | Behavior | Summary |
  |---|---|---|
  | `delay` | Render a template duration. Sleep with `clock.sleep`, racing cancellation (→ `Cancelled`). | `delay 5s` |
  | `stop` | Render `reason`. `Flow::Stop { reason, error }`. | `stop: <reason>` |
  | `condition` | Evaluate with K. False → `Flow::Stop { reason: "condition failed", error: false }`. | `condition true/false` |
  | `if` | Evaluate the conditions (a list means AND). Run `then` or `else` in `scope.child()` at path `<path>/then` or `<path>/else`. Return the branch's `Flow`, so a `Stop` inside it ends the whole run. A missing `else` with a false condition → `Next`. | `if true → then` |

  A condition's error (a template error) is `Failed`.
- **Tests:** each row; a nested `if` with `stop` inside `else` stops the run; `continue_on_error` on a failing `if` condition; a delay cancelled midway returns within 1 s; variables set inside a branch aren't visible after it (D12).
- **Size:** about 250 lines.

### XB: Waits, loops and parallel

- **Needs:** X0, T and K merged.
- **Owns:** `crates/lar-automation/src/exec/wait.rs`, `repeat.rs`, `parallel.rs`, `tests/exec_flow.rs`.
- **Rules:**
  - **`wait_template`:**
    1. Subscribe to the bus **first**, then evaluate once.
    2. If it's still false, re-evaluate on every `StateChanged`, on `Lagged`, and every 60 s (for templates that use `now()`), until it's true, the timeout passes (monotonic `clock.sleep`) or the run is cancelled.
    3. Afterwards, set `wait = {"completed": bool, "remaining": <seconds left, or null without a timeout>, "trigger": null}` in the scope.
    4. On a timeout with `continue_on_timeout: false`: `Flow::Stop { reason: "wait_template timed out", error: false }`, as HA does.

    Summaries are `wait: completed after 3.2 s` and `wait: timed out after 30 s`.
  - **`repeat`:**
    - `count` (a rendered integer, at least 0), `while` (checked before each pass) or `until` (checked after each pass). Exactly one must be set (C1 rejects the others).
    - Each pass runs in a child scope with `repeat = {"index": n, "first": n == 1, "last": n == count}`; `last` is only present with `count`. The path is `<path>/repeat[n]/sequence`.
    - `until` is evaluated in that pass's scope, so it sees `repeat.index` and `wait`.
    - Call `tokio::task::yield_now()` after each pass. Stop with `Failed("repeat ran 10000 times")` at 10,000 passes.
    - A `Stop` inside ends the whole run.
  - **`parallel`:**
    - Run every branch in its own `scope.child()` at the same time, with `futures_util::future::join_all` and no spawning, at paths `<path>/parallel[i]`.
    - Wait for all of them. If any failed, return the first failure (in branch order).
    - A `Stop` in a branch ends only that branch.
    - Cancellation reaches every branch.
- **Tests** (paused time, a real `StateMachine` and `Bus`):
  - **wait:**
    - Already true → completes at once.
    - Becomes true after a `set` 10 s later → `completed`, with `remaining` ≈ 20 s.
    - A timeout with continue → `completed: false`.
    - A timeout without continue → `Stop`.
    - A state change between the first evaluation and subscribing is not missed (the subscription comes first).
    - Cancellation.
  - **repeat:**
    - `until` with `repeat.index >= 3` runs 3 times.
    - `while` false at the start runs 0 times.
    - `count: "{{ 2 }}"` runs 2 times.
    - The 10,000-pass guard.
  - **parallel:** two delays of 5 s and 10 s finish at 10 s; the first failure is reported after both finish; a `Stop` in one branch lets the other finish.
  - **D12:** a `wait` inside a repeat isn't visible after the repeat.
- **Size:** about 450 lines.

### R: Runner and scripts

- **Needs:** X0, S2, S1 and K merged. Tests use call steps only (XA and XB merge in the same wave).
- **Owns:** `crates/lar-automation/src/runner.rs`, `scripts.rs`, `tests/runner.rs`.
- **Build:**
  - **`validate`** collects every problem, each prefixed with the automation or script id:
    - trigger validation
    - condition validation
    - template compile checks for every template string in steps
    - `script.<id>` calls to scripts that don't exist
    - duplicate ids
  - **`start`:**
    1. Build `Templates` and the `Executor`.
    2. Register `scripts.rs` as the `ScriptHost`, through a `Weak`.
    3. For each automation, make a bounded channel (64), `arm` every enabled trigger, and spawn one task.
  - **Each automation's task** receives `TriggerEvent`s:
    1. **Lateness.** For a timed event (`scheduled` is set) with `fired_at − scheduled > catch_up`, record `Missed("due at <local time>, <lateness> late")` and don't run.
    2. **Conditions.** Evaluate them; if false, record `ConditionsFalse`.
    3. **Mode.** Apply it, then run:

       | Mode | When a run is already going |
       |---|---|
       | `single` | skip with a warning; no record |
       | `restart` | cancel the current run (it ends as `Cancelled("restarted")`) and start the new one |
       | `queued` | queue it, up to `max` (default 10) waiting; beyond that, skip with a warning |
       | `parallel` | run it alongside, up to `max` (default 10) at once; beyond that, skip |

    4. **Running.** Use `Scope { vars: {trigger: event.vars}, trace, cancel: a child of deps.cancel, depth: 0 }` and `run_sequence(actions, "actions")`. Map the result to an outcome:
       - `Next` → `Ok`
       - `Stop` with `error: false` → `Stopped(reason)`
       - `Stop` with `error: true` → `Failed(reason)`
       - `Failed(e)` → `Failed(e)`
       - `Cancelled` → `Cancelled`
    5. **Recording.** Build the `RunRecord`, emit `Event::AutomationRan`, keep the newest 20 in memory, and write them to kv `lar/runs/<id>`.
    6. **`last_fire`.** For every timed event (run, missed or skipped), write `lar/last_fire/<id>` = `max(old, scheduled)`.
  - **`run_now`:** platform `manual`, trigger vars `{"platform": "manual"}`, summary `manual`. It skips the conditions, as HA's "Run" does. It respects `single` with `AlreadyRunning`, and returns the record.
  - **Scripts (`ScriptHost`):**
    - Look up the script, then check fields: a required field that's missing is an error; defaults apply; unknown fields pass through as variables, as in HA.
    - A depth above 10 → `Failed("scripts nested too deeply")`.
    - Modes as for automations. In `single`, a call while the script is running logs a warning and returns `Ok(null)`, as HA does.
    - Run `sequence` in a fresh scope: `{fields…}` plus the parent's trace and cancellation, with depth + 1, at path `<path>/script.<id>/sequence`.
    - A `Stop` with `error: false` → `Ok`, and the caller continues. A failure → `Err`.
  - **`run_script`** runs a script on its own with a `RunRecord` whose `automation` is `script.<id>`.
  - **`automations()`** gives the next fire (the minimum over its `NextSlot`s), the number of runs going, and the last run. **`recent_runs`** reads memory, falling back to kv after a restart.
- **Tests** (paused time, fake dispatcher, `MemoryKv`):
  - A timer fires a run and the record has the right trigger summary.
  - Missed beyond `catch_up` (no dispatch, a `Missed` record); late within it runs.
  - Catch-up across a restart: stop the runner, move the clock to 00:20, start again with the same kv → one late run; at 00:40 → `Missed`.
  - Conditions false → `ConditionsFalse`.
  - Each mode, with overlapping triggers driven by a test trigger source sending events.
  - `run_now` while running → `AlreadyRunning`.
  - Script fields: required, defaults.
  - A script's `stop` lets the caller continue.
  - A script failure plus the caller's `continue_on_error`.
  - Nesting depth.
  - A script in `single` mode called twice at once.
  - Records persist and come back after a restart.
  - `shutdown` within 5 s.
  - `validate` reports a missing script.
- **Size:** about 600 lines.

### HB: Home Connect plugin

- **Needs:** HA merged.
- **Owns:** `plugins/home_connect/src/lib.rs` (body), `auth.rs`, `entities.rs`, `plugins/home_connect/tests/plugin.rs`.
- **Build:**
  - **Setup** parses the config and declares the actions from §5.8, with no entities and no network.
  - **Sign-in (`auth.rs`):**
    - Tokens are kept in kv as `tokens` = `{access_token, refresh_token, expires_at}`, with a redacting `Debug`.
    - **`home_connect.login`:**
      1. `device_start`.
      2. Spawn a poll task (cancelled with the plugin) that polls every `interval` s; `slow_down` adds 5 s. It ends on success, `expired_token` or `access_denied`.
      3. Set health `Degraded("waiting for sign-in at <verification_uri>")`.
      4. Return `{url: verification_uri_complete or verification_uri, code: user_code, expires_in}`.
      5. On success, store the tokens and wake the run loop (`tokio::sync::Notify`).
    - **Token refresh** happens when less than 1 h is left, and once after any 401 (then the request is retried once). Refreshes are serialized with a `tokio::sync::Mutex`.
  - **`run`:**
    1. With no tokens, health is `Down("not signed in: press Connect on Lar's Home Connect page")`; wait for a sign-in or cancellation.
    2. Otherwise, `appliances()`. Keep the dishwashers; log the other types as unsupported.
    3. Each dishwasher's prefix is `slugify(name)`, deduplicated. Add its entities (table below).
    4. Load `available_programs` once per appliance, for the select's `options` and the option-to-key map.
    5. `refresh` all appliances.
    6. Open the event stream and set health `Ok`.
    7. Handle each event:

       | Event | Handling |
       |---|---|
       | `KEEP-ALIVE` | only resets the watchdog |
       | `STATUS`, `NOTIFY`, `EVENT` | each item updates the matching entity |
       | `CONNECTED` | `connected` on, then refresh that appliance |
       | `DISCONNECTED` | `connected` off; the appliance's other entities become `unavailable` |
       | `PAIRED`, `DEPAIRED` | log it and restart the loop, which lists appliances again |

    8. If nothing (not even a keep-alive) arrives for `stream_timeout_secs`, reconnect (D4).
    9. When the stream ends or errors, back off 2 s doubling up to 5 min, with ±20 % jitter, and refresh after reconnecting. Health is `Degraded("reconnecting")` while waiting.
    10. On a 429, wait at least `Retry-After`.
  - **Entities (`entities.rs`):**

    | Entity | From | State |
    |---|---|---|
    | `sensor.<p>_operation_state` | `BSH.Common.Status.OperationState` | `enum_value`: `ready`, `run`, `pause`, `finished`, `delayed_start`, … |
    | `switch.<p>_power` | `BSH.Common.Setting.PowerState` | `on` for On; `off` for Off and Standby; attribute `power_state` |
    | `binary_sensor.<p>_door` | `BSH.Common.Status.DoorState` | `on` for Open; `off` for Closed and Locked |
    | `binary_sensor.<p>_remote_start` | `BSH.Common.Status.RemoteControlStartAllowed` | `on`/`off` |
    | `select.<p>_active_program` | `BSH.Common.Root.ActiveProgram` | `program_option(key)`, or `unknown`; attribute `options` |
    | `sensor.<p>_program_progress` | `BSH.Common.Option.ProgramProgress` | integer; `unit_of_measurement: "%"` |
    | `binary_sensor.<p>_connected` | `connected` flag and stream events | `on`/`off` |
    | `button.<p>_resume_program` | presses | RFC 3339 time of the last press, or `unknown` |

  - **Actions:**
    - `switch.turn_on` and `switch.turn_off` → `set_power`.
    - `select.select_option` → `start_program`; `option` is a known option or a raw key that contains `.`, and anything else is an error listing the options.
    - `button.press` → `resume`.
    - `home_connect.refresh` → for each appliance, `status`, the power setting and `active_program`, then publish. If an appliance fails, its entities become `unavailable` and the action fails with the error (D4).
    - Errors are `"<key>: <description>"`; keep the 20 s request timeout, below the 30 s call timeout.
- **Tests** (against the mock):
  - Not signed in → health `Down`, and `login` returns the code; after auto-approval, entities appear and health becomes `Ok`.
  - Tokens survive a plugin restart through kv.
  - A 401 → one refresh and a retry.
  - Power on, then a program start, then `run` arrives as an event.
  - The door open → the error carries `SDK.Error.WrongDoorState`.
  - The power-on timeout → the action errors, yet `switch.dishwasher_power` turns on through an event.
  - `go_silent` → a reconnect after the watchdog (short timeout in the test), then a refresh.
  - `drop_streams` → a reconnect.
  - `disconnect` → entities `unavailable`.
  - `refresh` fails → entities `unavailable`, and the action errors.
  - Resume from pause.
  - No secret in any error or log line (capture the log).
  - `home_connect_live` (`#[ignore]`): read-only status of Jim's dishwasher.
- **Size:** about 650 lines.

### CLI: The `lar` client commands

- **Needs:** U2 merged.
- **Owns:** `crates/lar/src/cli.rs`, `crates/lar/tests/cli.rs`.
- **Build:** `run`, `call`, `status`, `password` and `service` from §5.10.
  - **Finding Lar.** Read `--config` or `LAR_CONFIG`, then `lar.yaml` with `lar_config::load` (just the `api.listen` field is needed), then the `api-token`.
  - **The HTTP client** is `lar_core::http::client` with no timeout on `run`, because a midnight run can take minutes.
  - **`run`** prints a header, then one line per trace step (`path  kind  duration  result  summary`), then the outcome.
  - **`status`** prints plugin health, then automations with their next and last run, then the entity count.
  - **`password`** reads one line from stdin; it's visible, so say so in `--help`.
  - **`service`** calls `lar-platform` with the real command runner. The exe is `std::env::current_exe()`.
  - **Exit codes** as in §5.10.
- **Tests:** each command against `lar_api::router` with `FakeHub` served on a real loopback port from a temporary config directory; the trace printout; exit codes 0, 1 and 2 (no server, bad token).
- **Size:** about 350 lines.

### S3 (optional): Sun trigger

- **Needs:** S2 merged.
- **Owns:** `crates/lar-automation/src/trigger/sun.rs`, `tests/trigger_sun.rs`.
- **Build:**
  - NOAA's sunrise equation in f64. Use the zenith 90.833°, then subtract the elevation correction (2.076 × √elevation in metres / 60, in degrees).
  - Compute the event for a local date in `tz`, then add `offset`, and arm it through `timer.rs` as time triggers do.
  - On a polar day with no event, skip to the next day that has one (search at most 366 days).
  - `validate` requires `latitude` and `longitude`.
  - Trigger vars: `{"platform": "sun", "event", "offset", "id", "idx"}`.
- **Tests:** within ±2 min of the US Naval Observatory's published times (fetch them once from `https://aa.usno.navy.mil/api/rstt/oneday`, record them in the test with the source and date, and keep no live call in the test) for San Francisco on the solstices and equinoxes of 2026, Tromsø on 2026-06-21 (no sunset) and 2026-12-21 (no sunrise), and Sydney on 2026-12-21. Also an offset of −1 h, and DST days in America/Los_Angeles.
- **Size:** about 300 lines.

---

## 9. Wave 3 (3 chunks)

### G: Golden test of the midnight tasks

- **Needs:** XA, XB and R merged.
- **Owns:** `dev/config/automations/midnight_tasks.yaml`, `dev/config/scripts/run_dishwasher.yaml`, `start_dryer.yaml` (exactly §5.11), and `crates/lar-automation/tests/midnight.rs`.
- **Build:**
  - Load the three files with `load_automation_file` and `load_script_file`.
  - Build a **simulated house**: a real `StateMachine` and `Bus`, plus a fake dispatcher that behaves like the two appliances. All waits use paused time, and every scenario sets its own behavior.
    - **`home_connect.refresh`** publishes the dishwasher's current simulated states, or fails and marks them unavailable.
    - **`switch.turn_on`** turns the power on after 3 s, or, in the power-timeout scenario, returns an error and turns the power on after 3 s anyway.
    - **`select.select_option` on the dishwasher** goes to `run` after 2 s, or fails with `SDK.Error.WrongDoorState: …` when the door is open.
    - **`button.press`** goes from `pause` to `run` after 1 s.
    - **`lg_thinq.refresh`** publishes the dryer's states.
    - **`select.select_option` on the dryer** goes to `running` after 10 s, or never.
    - **`notify.pushover`** records the message, or fails.
  - Run each scenario with `Runner::run_now("midnight_tasks")`.
- **Scenarios.** The exact call sequence and outcome are asserted; "alert" means `notify.pushover` with §5.11's exact title and message.

  | # | Setup | Expected calls (in order) | Alerts | Outcome |
  |---|---|---|---|---|
  | 1 | ready, power off, dryer remote on | refresh, turn_on, select Auto 2, lg refresh, dryer start | none | Ok |
  | 2 | already `run` | refresh, lg refresh, dryer start | none | Ok |
  | 3 | `pause` | refresh, turn_on, button.press, lg refresh, dryer start | none | Ok |
  | 4 | door open | refresh, (turn_on, select) × 3, notify, lg refresh, dryer start | dishwasher alert, sent after the wait has lasted ≥ 120 s | Ok |
  | 5 | power-on times out but works | refresh, turn_on (error, continued), select, lg refresh, dryer start | none | Ok |
  | 6 | refresh fails | refresh (fails), notify, lg refresh, dryer start | dishwasher alert | Ok (the script failure is continued) |
  | 7 | dryer remote start off | …, lg refresh | none | Ok |
  | 8 | the dryer never starts | …, dryer start, notify | dryer alert after 120 s | Ok |
  | 9 | door open and Pushover down | as in 4, with the notify error continued | (the notify fails) | Ok |
  | 10 | a second `run_now` while run 1 is going | none from the second (`single`) | | the second returns `AlreadyRunning`; run 1 is unaffected |
  | 11 | the time trigger at 00:00 in America/Los_Angeles, run through `Runner::start` with `FakeClock` | the run starts at 08:00Z (PST); its `RunRecord.scheduled` is that instant | | Ok |

  Also check scenario 4's trace: `actions/0/script.run_dishwasher/sequence/2/repeat[3]/sequence/…` exists, and `actions/2/then/0` (the alert) is `Ok`.
- **Size:** about 450 lines, mostly the simulated house and tables.

### W1: Wire up `lar serve` and `lar check`

- **Needs:** every wave 1 and 2 card merged, except S3 (which is used if merged), Q and G.
- **Owns:** `crates/lar/src/serve.rs`, `crates/lar/tests/e2e.rs`, plus turning the W1 ignores back on everywhere.
- **Build:** Phase 0's startup order (Phase 0 plan, card W), with these changes:
  1. **Logging.** `--log-file` goes through `LogFile` (10 MB).
  2. **Config.** Load and validate it: `Runner::validate`, plus `Supervisor::validate` for each configured plugin (setup runs offline, and its errors are printed with the plugin file's path), plus unknown actions. An unknown action is any call step whose action isn't declared by any plugin's setup and isn't a `script.<id>`; it's printed as `path: unknown action notify.pushver`. `lar check` prints the same problems.
  3. **Store.** Open it as before. Keep the `StoreHandle` in an `Arc`, and implement `Kv` over it (`StoreKv`, in `serve.rs`).
  4. **API token.** Generate it, write `<config>/api-token` with mode 0600 (atomically), and delete the file on a clean shutdown.
  5. **Plugins.** `Supervisor::start` with `kv`.
  6. **Engine.** `Runner::start` with `catch_up`, `location` and `config.redact`. Start the monitor if `monitor` is set.
  7. **API.** Build `LarHub` (W2) and serve the API with `Auth` and the hub; then `READY`.
  8. **Shutdown order:** monitor, runner, supervisor, API, store.
- **Tests:**
  - Update Phase 0's `e2e.rs` to the new config (ntfy against mock-ntfy, as before) and turn it back on.
  - Add:
    - `lar check` with a typo'd action → exit 1, and the output names the file.
    - A plugin config with an unknown field → exit 1, with `path:line`.
    - `api-token` exists with mode 0600 while running, and is gone after SIGTERM.
    - Without the token, `GET /api/states` is 401.
  - Turn the xtask end-to-end tests back on.
- **Size:** about 400 lines.

### W2: The Hub: where the UI meets the core

- **Needs:** the same as W1.
- **Owns:** `crates/lar/src/hub.rs`, `crates/lar/tests/hub.rs`.
- **Build:** `LarHub { config_dir, states, supervisor, registry, runner, redact }` implements `Hub`.
  - **`plugins()`** lists every `plugins::compiled_in()` domain, with the supervisor's health and the registry's actions. Entities are found by domain ownership (add a small read method if `CoreBackend` lacks one, as a contract change request to A).
  - **`call`:** `script.<id>` → `runner.run_script`; anything else goes to the registry.
  - **`plugin_form`:**
    - The schema comes from `plugins::new_plugin(domain)?.config_schema()`.
    - The file view comes from `lar_config::write::plugin_file`. For a UI-owned file, the values come from parsing the file with `!secret` references left unresolved: a secret field's value is never read, and its name goes into `secrets_set` when the secret exists.
  - **`save_plugin_form`:**
    1. Refuse a hand-written file ("this file was written by hand; edit it as text").
    2. Split the values into ordinary and secret (`writeOnly`) fields. A secret left empty keeps the old secret, and a required secret that was never set is an error.
    3. Build the file text with `render_ui_plugin_file`.
    4. **Validate before writing anything:** run `lar_config::load_plugin_text` with the new secret values overlaid in memory, then `Supervisor::validate` with a fresh plugin.
    5. Write: `set_secrets`, then `write_plugin_file`.
    6. `lar_config::load_plugin`, then `supervisor.apply(new_plugin(domain), config)`. `Err` becomes `AppliedButSetupFailed`.
  - **`save_plugin_text`:** validate the text the same way (`load_plugin_text`, then `validate`), write it, and apply.
  - **No secret value is ever returned.**
- **Tests** (a real `StateMachine`, `Supervisor` and `Runner` with a small test plugin compiled in through a `#[cfg(test)]` factory hook, and a temporary config directory):
  - A first-time form save creates `plugins/<d>.yaml` with the UI header, and secrets in `secrets.yaml` with mode 0600.
  - A second save with the secret left empty keeps it.
  - An invalid value → errors, and both files are unchanged.
  - A hand-written file is refused by the form and accepted as text.
  - After a save, the new config is live: the plugin's generation number goes up.
  - `script.x` calls the runner.
  - `plugin_form` never contains a secret value.
- **Size:** about 450 lines.

---

## 10. Wave 4

### E: End to end through the real binary, CI, and footprint

- **Needs:** G, W1 and W2 merged.
- **Owns:** `crates/lar/tests/midnight_e2e.rs`, `dev/ci-config/**`, `dev/config/lar.yaml`, `.github/workflows/ci.yml`, `budgets.toml`, and the Phase 1 section of `bench/BASELINE.md`.
- **End-to-end test** (real time, under 60 s):
  1. Start `mock-cloud` in-process.
  2. Write a temporary config:
     - `lar.yaml` with a fixed time zone and `monitor.notify: notify.pushover`, with `report_every_run_until` set far in the future
     - the three plugins pointed at the mock's `base()` URLs
     - §5.11's files copied from `dev/config`, with `"00:02:00"` changed to `"00:00:04"` and `"00:00:30"` to `"00:00:02"` (the real timings are G's job)
  3. Start the real binary and wait for `READY`.
  4. Run `lar call home_connect.login` with the real CLI binary; wait until `/api/lar/plugins` shows `home_connect` as `Ok` and `switch.dishwasher_power` exists.
  5. `lar run midnight_tasks` → exit 0. The mock logged the power PUT, the program PUT with `Dishcare.Dishwasher.Program.Auto2`, and a dryer control with `START`. The Pushover mock got exactly one message, the "✓" report.
  6. Set the mock's door to open, then `lar run midnight_tasks` → exit 0. Pushover now also has the dishwasher alert.
  7. Send SIGTERM; the process exits 0 within 5 s.
- **CI:**
  - `dev/ci-config` gets the three plugins pointed at `mock-cloud` on `127.0.0.1:18081`, plus the §5.11 files. Remove `spike_tick` and keep ntfy against mock-ntfy. Write fake credentials inline, with no `!secret`, because `secrets.yaml` is gitignored and wouldn't exist in CI.
  - Add a test that checks `dev/ci-config`'s copies of the §5.11 files match `dev/config`'s byte for byte.
  - The `footprint` job starts `mock-cloud` next to `mock-ntfy`. Home Connect stays signed out in CI, which is fine for footprint.
  - Check the workflow with `actionlint` if it's installed.
- **Footprint** (Mac, quiet machine, nothing else building):
  - `cargo xtask size`, `cargo xtask startup --config dev/ci-config`, and `cargo xtask idle --duration 10m --config dev/ci-config`.
  - Update `budgets.toml`'s `aarch64-apple-darwin` baseline, and add a "Phase 1" section to `BASELINE.md` covering size, startup and idle, plus the 15 biggest crates against Phase 0's.
  - The number with Jim's real plugins connected comes in wave 5.
- **Also:** `dev/config/lar.yaml` gets the production-shaped `monitor` block, commented out, for wave 5 to copy.
- **Size:** about 400 lines.

---

## 11. Wave 5: Going live (main session with Jim)

Each step is small; stop and fix anything that surprises.

1. **Accounts** (Jim; §13). Home Connect developer app, LG token, Pushover app.
2. **Production config.** Create `~/Library/Application Support/Lar/` containing:
   - `lar.yaml`: the time zone; `api.listen: 127.0.0.1:8124` for now; and `monitor`:
     ```yaml
     monitor:
       notify: notify.pushover
       data: {priority: 1}
       report_data: {priority: -1}
       report_every_run_until: <cutover date + 7 days>
     ```
   - `automations/midnight_tasks.yaml` and `scripts/*.yaml`, copied from `dev/config`.
3. **Run `lar check`**, then **`lar service install --config "…/Lar"`**. V's live check: running, kill → restarted, `status`.
4. **UI setup** at `http://127.0.0.1:8124/` (the browser pane is fine):
   1. Set the password.
   2. Pushover: enter the token and user key, then "Send test message", which should reach Jim's phone.
   3. LG: enter the PAT; `sensor.dryer_current_status` appears.
   4. Home Connect: enter the client id and secret, press Connect, and Jim approves on `verify.home-connect.com`; `sensor.dishwasher_operation_state` appears.
5. **Read-only smoke test.** `lar call home_connect.refresh` and `lar call lg_thinq.refresh`; compare the states with the HA UI and the appliances.
6. **Measure** with the real plugins connected: `cargo xtask idle --duration 10m --config "…/Lar"`, added to `BASELINE.md` against main plan §3's ≤ 20 MB.
7. **Cutover** (only with Jim's go-ahead). Turn off HA's "Midnight tasks" automation; Jim does it in HA, or the orchestrator does it in the browser pane with his OK. Then either:
   - with the dishwasher loaded and the dryer's Remote Start on, `lar run midnight_tasks` in the evening; or
   - let 00:00 do it.

   Either way it's the exit run. Check the trace in the UI and the ✓ push.
8. **The first week.** A push after every run (`report_every_run_until`); look at any failure's trace. After the date passes, only failures arrive. Then, optionally, switch `api.listen` to `0.0.0.0:8124` so the UI is reachable from the phone (the password is already set).
9. **Write back to the main plan:**
   - §3: Phase 1's numbers.
   - §4.1: done.
   - §5.2: shadow mode still Phase 4; D12 and D13.
   - §5.3: the plugin API additions (D1, D2).
   - §5.4: D6 and D7.
   - §5.5: `lar-platform` and the mock cloud.
   - §5.6: D9 and D10; `ring` and `futures-util` as direct dependencies; `sunrise` dropped.
   - §6: Phase 1 done; Phase 2 adds LG's MQTT push (D5).

**Rolling back** at any point: turn HA's automation back on and run `lar service uninstall`. (After the descope in §11.1, rolling back also means putting the dishwasher steps back into HA's automation.)

### 11.1 Descope: Home Connect only (2026-11-08)

**Decision (Jim, 2026-11-08):** Phase 1 goes live with Home Connect only. `lg_thinq` and `pushover` stay in the code and stay tested against mocks, but their go-live moves to Phase 2, next to LG's MQTT push (D5). The dishwasher is what Jim cares about most; LG and Pushover are lower priority.

**Later decision (Jim, 2026-11-08):** Phase 1 is accepted as built (Home Connect + ntfy). The main plan now puts Dyson next (Phase 2) and TP-Link Deco presence after it (Phase 3); the LG and Pushover go-live, with D5, moves to Phase 4. Mentions of "Phase 2" for LG and Pushover below are historical.

**Built and merged:** waves 0–4, every chunk except the optional sun trigger S3 (D10), which slips to Phase 3. G's golden test and E's end-to-end test pass against mocks.

**Live and verified on 2026-11-08 (wave 5, Home Connect part):**
- A Home Connect developer app with Device Flow.
- Sign-in through Lar's UI.
- The read-only smoke test: discovery, refresh, and all 8 entity states match HA.
- The live event stream: door changes show up in about 1 s.
- The power-on command: `switch.turn_on` on `switch.dishwasher_power`.
- Gotcha found live: a pasted client secret of 63 characters gave `invalid_client`. Home Connect secrets are 64 hex characters. Commit d825099 makes the sign-in poll stop on `invalid_client` and say why.

**Moves to Phase 2:** the LG go-live (its UI setup and the dryer alert), the Pushover go-live, and the Pushover parts of §11 steps 1, 2, 4.2, 4.3 and 5.

**Alert channel: ntfy instead of Pushover.** The `ntfy` plugin from Phase 0 publishes to ntfy.sh over HTTPS. It runs with `subscribe: false` (publish only, no stream kept open). The topic is a random 28-character name kept in `secrets.yaml` as `ntfy_topic`, because anyone who knows an ntfy.sh topic name can read and post to it. Jim subscribes to the topic in the ntfy iPhone app.

**Production files** in `~/Library/Application Support/Lar/`. A copy without secrets lives in the repo at `dev/live-config/`.
- `lar.yaml` has this monitor block, which replaces step 2's Pushover block. ntfy priority 4 is high (failures); 2 is low (the first week's after-run reports).
  ```yaml
  monitor:
    notify: notify.ntfy
    data: {priority: 4, tags: [warning]}
    report_data: {priority: 2, tags: [white_check_mark]}
    report_every_run_until: 2026-11-15
  ```
- `automations/midnight_tasks.yaml` is §5.11's file minus the last step (`script.start_dryer`). The dishwasher alert goes through `notify.ntfy` (`priority: 4`, `tags: [warning]`) instead of `notify.pushover` (`priority: 1`).
- `scripts/run_dishwasher.yaml` is §5.11's file unchanged. There is no `start_dryer.yaml` in production.
- Plugins: `home_connect.yaml` and `ntfy.yaml`. There is no `lg_thinq.yaml` and no `pushover.yaml`.

**HA keeps the dryer.** Jim removes the dishwasher steps from HA's "Midnight tasks" and keeps `script.start_dryer` there. Otherwise HA and Lar would both start the dishwasher at midnight. HA's version used to start the dryer after waiting (up to 2 min) for the dishwasher to reach `run`. Without the dishwasher steps that becomes a fixed delay, which keeps the old spacing:

```yaml
# HA's "Midnight tasks" after the split: the dryer only
triggers: [{trigger: time, at: "00:00:00"}]
actions:
  - delay: "00:02:00"    # was: wait for the dishwasher to reach run, up to 2 min
  - action: script.start_dryer
mode: single
```

**Running it (2026-11-08):**
- The binary is a copy of the release build at `~/.local/bin/lar`, so later `cargo build`s can't change it under the service. To upgrade, copy a new build there and run `lar service install --config "…/Lar"` again.
- Service: launchd agent `dev.lar.hub` (`~/Library/LaunchAgents/dev.lar.hub.plist`). Logs go to `~/Library/Logs/Lar/lar.log`, and panics before logging starts go to `lar.stdio.log` next to it.
- Checked live: `lar check` ok; the service came up with `home_connect` and `ntfy` ok; it was back within a few seconds after `kill -9`; `midnight_tasks` is next due at 00:00 on 2026-11-09; a test message published through `lar call notify.ntfy` reached ntfy.sh (id `2YhT0aEJjU6Z`).
- Idle memory with the real Home Connect stream: 8.47 MB RSS p50, 11.26 MB max (`bench/BASELINE.md`).
- What a bad night looks like (`crates/lar/tests/live_config_e2e.rs`): until 2026-11-15 a failed start sends two pushes, the high-priority "Dishwasher Error" alert and then the monitor's low-priority ✓ report. The run itself counts as a success, because the automation caught the failure and alerted (`continue_on_error`). After 2026-11-15 only the alert arrives.

**Rolling back** still works as the end of §11 says, but now it means putting the dishwasher steps back into HA's automation (not just turning it on) and running `lar service uninstall`.

---

## 12. Exit checklist

- [x] Every wave merged; `cargo test --workspace --all-features`, clippy and `cargo deny check` are clean on macOS (2026-11-08, with `dev/live-config`'s end-to-end test added).
- [x] G's eleven scenarios and E's end-to-end test pass.
- [x] Lar runs as a launchd service and restarts after a crash (2026-11-08: after `kill -9` it was back within a few seconds).
- [x] Home Connect is set up through the UI (done 2026-11-08, §11.1).
- [ ] An ntfy test message reached Jim's phone.
- [ ] **The dishwasher part of the midnight tasks ran once on Lar, end to end, with HA's dishwasher steps removed.** The trace is in the UI, and the ✓ push arrived.
- [ ] A week of nightly pushes, each run checked; failures (if any) explained.
- [x] Footprint with the real Home Connect stream is recorded in `BASELINE.md` and is inside main plan §3's budgets (8.47 MB RSS p50, 11.26 MB max, against ≤ 20 MB). `budgets.toml` keeps E's CI-workload baseline, since the live number can't be rerun in CI.
- [x] The main plan is updated (§11 step 9).
- LG ThinQ and Pushover go live: **moved to Phase 2** (§11.1), not ticked.
- **Still owed from Phase 0:** a Linux or Pi run, a power-cut durability test, and the CI gate proven on GitHub.

---

## 13. What Jim needs to provide

**After the descope (§11.1), Phase 1 needed only the Home Connect items, the ntfy app and the HA go-ahead. The LG token and the Pushover items wait for Phase 2.**

**Before wave 5 (none of it is needed for waves 0–4, which run against mocks):**
- **Home Connect developer account and app** at [developer.home-connect.com](https://developer.home-connect.com):
  - Create an application with **OAuth Flow: Device Flow**.
  - Set **"Home Connect User Account for Testing"** to the email address you use in the Home Connect app.
  - Lar needs the **client id** and **client secret**. You'll type them into Lar's UI yourself.
- **LG ThinQ personal access token** from LG's PAT page (linked from HA's [LG ThinQ docs](https://www.home-assistant.io/integrations/lg_thinq/)), with permission to view devices, read their status and control them. Make a new one for Lar rather than reusing HA's.
- **Pushover:**
  - Create the account and an application named "Lar".
  - Lar needs the **app token** and your **user key**.
  - In the iPhone app, turn on Critical Alerts (the emergency-priority setting; high priority too if you like).
  - After the 30-day trial, the iOS app is a one-time purchase.
  - **Who should get alerts:** just you, or Stacy as well? Pushover delivery groups cover more than one person.
- **ntfy:** install the ntfy iPhone app and subscribe to the topic in `secrets.yaml` (`ntfy_topic`), with server ntfy.sh. Optionally allow its notifications as Time Sensitive.
- **The go-ahead to take the dishwasher steps out of HA's "Midnight tasks"** on cutover day (§11 step 7, §11.1).

**Optional:** whether Lar's UI should eventually be reachable from your phone on the home network (§11 step 8).

---

## 14. Risks

| Risk | Mitigation |
|---|---|
| F0a or F0b gets a contract wrong, and 17 agents build on it | The contracts are written out here; the orchestrator reviews F0a and F0b closely; changes go through the orchestrator |
| serde-saphyr can't give useful line numbers inside custom deserializers | C1 reports early; fall back to Phase 0's `find_line` heuristic for the step's first key |
| Home Connect's real API differs from the mock: grant type, scopes, event shapes | HB's `home_connect_live` test and wave 5's read-only smoke test happen before any actuation; mismatches are fixed in HA's and HB's files |
| Home Connect rate limits, especially "10 errors in a row, then blocked for 10 min" | The retry loop sends at most 6 commands; reconnects back off; refreshes happen only at startup, on reconnect and when the automation asks |
| The dishwasher's stream goes silent again | D4: the watchdog, the refresh before acting, and `unavailable` on failure, so the wait times out and alerts instead of being fooled |
| LG's polling misses the dryer start | Burst polling every 5 s for 2 min after the command; the alert after 2 min covers the rest |
| ntfy.sh is down when an alert matters (it is the only channel until Phase 2) | The run trace keeps every failure; Pushover comes back as a second channel in Phase 2 (`monitor.notify` takes a list) |
| Someone learns the ntfy topic name | Anyone could read or post alerts. The topic is 28 random characters, kept in `secrets.yaml` and never committed. ntfy access tokens or self-hosting if that ever matters |
| A launchd agent only runs while Jim is logged in | It's the same as today: VMware's HA VM needs the login too. A system daemon can come later if the Mac ever runs logged out |
| Agents run the Mac out of memory | At most 3–4 at once, a shared target directory, `CARGO_BUILD_JOBS=4`, release builds only in E and wave 5 |
| UI password sent over plain HTTP on the LAN | Loopback by default; LAN access is Jim's choice after setting a password (§11 step 8); TLS for the UI is listed for Phase 4 |
