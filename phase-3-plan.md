# Lar Phase 3: implementation plan (history and statistics)

*Companion to [rust-home-hub-plan.md](rust-home-hub-plan.md) (revision 8, "the main plan"), [phase-1-plan.md](phase-1-plan.md) and [phase-2-plan.md](phase-2-plan.md), whose code this builds on. Covers Phase 3 only (main plan §4.3 and §6). Drafted 2026-11-08. The work is cut into small, parallel chunks, each one a Sonnet subagent can finish on its own. Status: **done 2026-11-10** (live since 2026-11-09). Jim dropped the long-term checks (the week of growth and L0); the main plan is updated (revision 9). See §15.*

---

## 1. What Phase 3 delivers

Main plan §6: *"`lar-history` (§4.3): a recorder on the event bus writing to its own `history.db`; compressed raw readings with per-sensor retention and recording rules; 5-minute and hourly min/mean/max, hourly kept forever; SVG charts on the entity page; an HA-shaped history API and `lar history`; optional import of HA's statistics."* Exit: *"Both Dysons' entity pages show history recorded by Lar, from individual readings to the hourly band, and the footprint stays inside §3; then keep an eye on growth for a week."*

In one line: Lar records every entity's state changes into a second SQLite file, keeps 5-minute and hourly statistics for its measurement sensors, and shows both on each entity's page as a chart (server-rendered SVG, no JavaScript) with a table of the individual readings underneath.

### 1.1 What "done" means

- The Dysons' entity pages (`sensor.evelyn_temperature`, `climate.evelyn`, …) show history recorded by Lar: a chart and every individual reading for the last day, a timeline for text states, and the hourly mean with its min–max band beyond the raw window (checked with a short `keep_raw` on a scratch copy, §11 step 4).
- `GET /api/history/period/…`, `GET /api/lar/statistics` and `lar history <entity>` return the same data.
- The history crash test (100 `kill -9`s during writes) loses no acknowledged batch, and the file always opens.
- Footprint with history on is inside main plan §3 and the per-PR ratchet; history adds under 1 MB of idle RSS.
- `history.db`'s size and growth per day are on the status page, and a week of growth is recorded.
- **No new third-party crate** (D41).

### 1.2 Decisions this plan makes

Numbering continues from the Phase 2 plan's D15–D27. Wave 5 writes them back into the main plan.

| # | Decision | Why |
|---|---|---|
| D28 | **`lar-history` is one core crate with two layers.** Its types, the `HistoryReader` trait, the recorder logic and the chart logic compile without SQLite. The `sqlite` feature adds the store and the HA importer. `lar-api` depends on it with `default-features = false`; `lar`'s `history` feature (in `default`) turns `sqlite` on. | Main plan §4.3: the recorder, API and UI see only traits, so the storage can change later. The API crate never links SQLite code it doesn't call. |
| D29 | **Per-series data is written at most once an hour.** Between packs, numeric readings and 5-minute statistics go to append-only staging tables (rowid order, no index), written in one transaction every 30 s. At HH:01 the packer turns each series' hour into one row: a compressed block of readings, twelve 5-minute rows and one hourly row. | Rows keyed by series rewrite one 4 KB page per series per write. Staging appends land on the same last pages whatever the number of sensors, so writes stay close to the size of the data (§2.3). |
| D30 | **The block format is fixed (§5.4).** Timestamps in milliseconds as varint gaps; values as zigzag varint steps of a decimal mantissa at the block's scale (the most decimals any reading in the block has, at most 9); a float escape for readings that don't fit; a gap marker. **Lossless:** every decoded value is bit-for-bit the `f64` that parsing the original state gives. | Main plan §4.3. Parsing the decimal string directly avoids float rounding, and IEEE division makes `mantissa / 10^scale` equal the parsed value. |
| D31 | **Numeric entities:** domain `sensor`, `number` or `input_number`, with a `state_class` or `unit_of_measurement` attribute. Their states are readings; a state that isn't a number (`unavailable`, `unknown`, `OFF`) is a gap. **Everything else is text.** | HA's own test for "this sensor has a graph". It covers the Dysons' four sensors (AQI and VOC have a `state_class` but no unit) and Home Connect's progress %. |
| D32 | **Text rows are written when the state string changes**, not on attribute-only changes. Each distinct attribute set is stored once. | HA writes a row for every attribute change, one big reason its database grows to gigabytes. `climate.evelyn`'s `current_temperature` changes every 30 s and is already recorded as `sensor.evelyn_temperature`. Attribute history is out of scope (§1.3). |
| D33 | **A series is (entity, kind, unit).** A unit change, or a switch between numeric and text, starts a new series. Charts and statistics use the entity's newest series; the readings table lists every series' rows with their unit. | Main plan §4.3: a °C/°F switch never mixes the two. |
| D34 | **Statistics for `state_class: measurement` only:** per UTC-aligned 5-minute window, the time-weighted mean over the time the value was a number, and the min and max of every value seen (including the one carried in at the window's start). Computed in memory from every reading, before the recording rules. Hourly rows are computed from the hour's 5-minute rows at pack time (weighted by covered seconds). On a clean shutdown the partial window is saved, and merged with the rest of that window after the restart. | A crash loses at most the window in progress (main plan §4.3); a clean restart loses nothing. Computing hours from stored 5-minute rows means a restart mid-hour loses nothing either. |
| D35 | **Recording rules:** `exclude` (globs), and per glob `exclude`, `keep_raw`, `min_interval` and `min_change`. `min_interval` holds readings back and saves the newest held one once the interval has passed (so the last value of a burst is never lost); `min_change` drops a reading closer than that to the last saved one. Both apply to numeric entities only, and never to a gap or the first reading after one. **The most specific glob wins** (an exact id first, then the most literal characters, then alphabetical); only one rule applies per entity. The config key is **`entities:`**, not the main plan's `sensors:`, because rules apply to any entity. | Deterministic and independent of YAML order, so the config can stay a `BTreeMap`. The rename is written back in wave 5. |
| D36 | **All timing lives in one async task** (`task.rs`), driven by the `Clock`: it feeds the recorder, flushes every `flush_interval` (default 30 s), packs at HH:01, purges once a day. The history thread (`writer.rs`) only executes what it's sent, one transaction per batch, on its own SQLite connection. Queries go to the same thread. | Every timing rule runs under `FakeClock` and paused time; the thread has no clock to fake. One connection, one thread: no locking between Lar's own reads and writes. |
| D37 | **Charts:** a raw chart when the range is at most 7 days and starts inside the raw window, otherwise hourly mean with a min–max band (raw buckets for a numeric series without statistics). Raw readings are drawn as a step line (a state holds until it changes), one point each when there are at most as many readings as the chart is wide (800 units), otherwise one min–max column per unit. Text states are a timeline; `unavailable` and `unknown` are gaps. Range links 1 h, 6 h, 24 h (default), 7 d, 30 d, 1 y, all. | Main plan §4.3. A 30-second sensor has 720 readings in 6 h, under 800, so at 1 h and 6 h every reading is its own point, as the main plan asks. Decoding a year of raw blocks per page view would be slow on a Pi. |
| D38 | **The API:** `GET /api/history/period[/{start}]` in HA's shape (`filter_entity_id` required, at most 50,000 rows); `GET /api/lar/statistics` returning what HA's WebSocket `recorder/statistics_during_period` returns (5-minute and hourly only); `GET /api/lar/history/status`. Numeric states come back as the shortest decimal that reads back as the same number (`20.0` comes back as `20`), with `unit_of_measurement` as their only attribute. | Main plan §5.4. HA serves statistics only over WebSocket, which waits for Phase 6. Readings don't store attributes (D32). |
| D39 | **Startup and lag.** At startup the recorder offers every restored state with its own `last_changed`; the packer drops exact duplicates (same time and value), so a clean restart adds nothing, and a crash's lost batch is partly recovered from `lar.db`. If the bus lags, the recorder writes a gap row (from the last event it saw to now) and offers every current state the same way. | Main plan §4.3: "if it lags, it records a snapshot of all states and marks a gap". |
| D40 | **HA import (`lar import history`)** reads HA's hourly `statistics` for recorder-sourced statistics with a mean, into `stats_hour`, only for hours that end before the first reading Lar recorded for that series. It is safe while Lar runs (get-or-create series, short transactions, `busy_timeout`). | Graphs reach back before Lar without ever overwriting Lar's own numbers. Jim doesn't have to stop the service. |
| D41 | **No new third-party crate.** Varints, glob matching, the SVG and HA's database reader are written by hand; SQLite is already linked. | Main plan §3's footprint rules. `cargo deny check` stays clean without touching `deny.toml`. |
| D42 | **`history.db` pragmas:** WAL, `synchronous=NORMAL`, `cache_size=-512` (512 KiB), `journal_size_limit` 4 MiB, `busy_timeout` 5000, default `wal_autocheckpoint`, no `fullfsync`, no `auto_vacuum` and no `VACUUM`. | Main plan §4.3: losing the last seconds in a power cut is acceptable; deleting `history.db` loses history and nothing else. Freed pages are reused, so the file stops growing once retention is reached. |
| D43 | **Retention:** raw blocks are deleted by whole hours older than `keep_raw`; text rows older than `keep_raw` are deleted except the newest one before the cutoff (the state in effect there); 5-minute statistics after 10 days; hourly statistics never; gap rows after 365 days. An excluded entity's old data stays until its `keep_raw` passes. Purge runs 60 s after startup and then every 24 h, and logs the file size once a day for the growth figure. | Main plan §4.3. Purging at startup lets a scratch config with a short `keep_raw` show the hourly band right away (§11 step 4). |

### 1.3 Out of scope

Dashboards and a dashboard builder, the energy dashboard, sums for `total`/`total_increasing` sensors, history in templates, attribute history (D32), statistics periods longer than an hour (day, week, month), the WebSocket API, export to InfluxDB or Prometheus, a "purge now" command, mixing units in one chart, and charts of attributes (such as a climate's `current_temperature`).

---

## 2. Findings (2026-11-08)

### 2.1 What the code gives Phase 3

- **The state machine only emits real changes** (`lar-core/src/state.rs`): an identical `set` returns `None` and sends nothing. An attribute-only change does emit `StateChanged`, with `last_changed` kept, so the recorder must compare state strings itself (D32).
- **The bus** (`lar-core/src/bus.rs`) is a broadcast channel of 1024 events. A slow subscriber sees `Lagged(n)` and must resync from `StateReader::all()`. `serve.rs`'s `store_subscriber` is the pattern to copy: subscribe before the supervisor starts, its own cancellation token, drain with `try_recv` on the way out.
- **The store's writer thread** (`lar-store/src/writer.rs`) is the pattern for `HistoryHandle`: a named OS thread fed by `std::sync::mpsc`, oneshot replies, an error counter, `close()` that drains.
- **The X2 crash test** exists as `lar-store/examples/crash_loop.rs` (a child writes and prints `ACK n`, the parent kills it and checks). WI copies its shape.
- **`State.last_changed` / `last_updated`** are `jiff::Timestamp`s stamped by the `Clock`, so the recorder never reads the clock for a reading's time.
- **The entity page exists** (Phase 2, D23): `lar-api/src/ui/mod.rs` `entity_page`, `templates/entity.html`, tested with `FakeHub` in `tests/ui_entities.rs`. There is no Content-Security-Policy header, but pages use no inline styles; the SVG uses classes from `style.css`.
- **`serde_json` is built without `preserve_order`**, so `Attributes` serializes with sorted keys: a stable string to hash for deduplication.
- **The Dyson sensors** (`plugins/dyson/src/entities.rs`): `sensor.<p>_temperature` (°F in Jim's config, one decimal, `state_class: measurement`), `sensor.<p>_humidity` (`%`, integer), `sensor.<p>_air_quality_index` and `sensor.<p>_volatile_organic_compounds_index` (integers, `state_class: measurement`, no unit). Office's temperature and humidity read `OFF` (continuous monitoring is off), which renders as `unknown`: a gap. Text entities: `climate.<p>`, `fan.<p>`, `switch.<p>_night_mode`, `binary_sensor.<p>_tilt`, `binary_sensor.<p>_connected`.
- **Home Connect's progress sensor** has `unit_of_measurement: %` and no `state_class`: numeric, charted, no statistics.
- **The bundled SQLite is trimmed** (`.cargo/config.toml`, X4): no FTS, R-tree or STAT4. Nothing here needs them.
- **`lar-config`'s duration parser** (`duration.rs`) reads HA's spellings (`"00:02:00"`, `{minutes: 2}`) but not `365d`. History settings get their own small span grammar (§5.7).
- **Lesson from Phases 1 and 2:** parallel worktree agents need separate `CARGO_TARGET_DIR`s, deleted after merging (§3.3).

### 2.2 How HA does it (for shape, not for code)

- **History API:** `GET /api/history/period/<start>?filter_entity_id=a,b&end_time=…&minimal_response&no_attributes&significant_changes_only`. The default period is one day. The answer is a list with one list per entity that has data; each item is a state object. With `minimal_response`, only each list's first item is complete and the rest carry just `state` and `last_changed`. The first item is the state in effect at `start`.
- **Statistics:** 5-minute rows (`statistics_short_term`, kept 10 days) and hourly rows (`statistics`, kept forever), each with `mean`, `min`, `max` for `state_class: measurement`. Served over WebSocket only (`recorder/statistics_during_period`), with `start` and `end` in milliseconds since the epoch.
- **HA's database:** `statistics` (`metadata_id`, `start_ts` in epoch seconds, `mean`, `min`, `max`, …) and `statistics_meta` (`statistic_id`, `source`, `unit_of_measurement`, `has_mean`, …). Newer schemas also have a `mean_type` column (0 none, 1 arithmetic, 2 circular). HI handles both; wave 5 records which one Jim's file has.
- HA writes a state row for every state or attribute change, and stores each distinct attribute set once (`state_attributes`). It has no per-entity sampling rules.

### 2.3 Size and write estimates (to be checked by L0 and E)

| Case | Raw readings per year | Notes |
|---|---|---|
| Today: 2 Dysons, 8 numeric sensors | at most ~35 MB if every 30 s poll were a change | Readings are changes only, so far less; L0 measures real change rates |
| 200 sensors, a change every 30 s | ~600 MB raw, plus ~70 MB of hourly statistics | 210 M readings at ~3 bytes; 5-minute statistics stay at ~25 MB (10 days) |
| 50 energy circuits, once a second | ~5 GB a year if kept forever | They'd get `keep_raw: 30d` and `min_interval` |

**Writes (200 sensors, D29):** about 2–3 pages per 30 s batch for staging, plus about 600 pages at each hourly pack: roughly 80 MB a day of page writes before checkpoints (which write each page a second time). One row per reading would rewrite about 200 pages per batch, roughly 2.3 GB a day. E's soak run measures both.

### 2.4 To check live in wave 0 (L0)

1. **How often do the Dyson sensors really change?** HA has recorded them for months. Count state changes per day for the 8 numeric sensors and `climate.evelyn` over the last 7 days.
2. **Real data for the codec.** Save those 7 days as a fixture, so CO measures bytes per reading on real Dyson values.
3. WAL growth and checkpoints on macOS with `synchronous=NORMAL`: measured by E's soak run (§10), not by hand.
4. HA's schema version and `statistics_meta` columns: only if Jim provides a copy of `home-assistant_v2.db` (wave 5, optional).

---

## 3. How the work is split

### 3.1 Waves

```
Wave 0   F0   contracts + skeletons: lar-history, config types, API/UI/CLI stubs   (one agent)
         L0   live findings: Dyson change rates and a 7-day fixture from HA          (orchestrator, in parallel)
         │
Wave 1   batch A: CO codec · RE recorder · RU config + rules
(6)      batch B: CH chart data · SV SVG renderer · AP HTTP API
         │
Wave 2   SW SQLite writes (needs CO, RU) · SR SQLite reads (needs CO, CH) · WR history thread + recorder task (needs RE)
         │
Wave 3   WI wiring, pipeline test, crash test (needs SW, SR, WR) · UI entity page + status (needs SV) · CL `lar history` (needs AP)
         │
Wave 4   E  end to end, CI, footprint, soak (needs everything) · HI HA statistics import (needs SW)
         │
Wave 5   going live with Jim: upgrade, Dyson pages, hourly band, crash test, a week of growth
```

Critical path: F0 → CO → SW → WI → E → live. The other two chains (RE → WR → WI and CH → SR → WI) are each one card shorter. A card may start as soon as everything it needs has merged; the batches are only the recommended order, with at most 3 agents at once.

### 3.2 Why this split works

As in Phases 1 and 2: contracts are frozen first, every file has exactly one owner, every boundary has a fake, and every judgment call is decided in the card.

- **The pure parts are split from the I/O.** CO (bytes), RE (what to record), RU (which rules apply), CH (what to draw) and SV (how to draw it) touch no file, socket or clock, so they run in wave 1 against the frozen types with exact expected values.
- **The SQLite store is split in two.** SW writes and SR reads share only the schema (F0, frozen). SR's tests build their data with plain SQL and `codec::encode`, so it doesn't wait for SW.
- **The fakes:** `FakeHistory` (a `HistoryReader` with scripted answers, for the API, UI and CLI), `FakeHub` (already there), a recording `Sink` (for the task, no thread), a recording `HistoryStore` (for the thread), and real SQLite files in temporary directories.
- **The thread has no clock** (D36), so every timing rule is tested in WR with paused time and a fake sink, and WI only checks that the parts fit.

### 3.3 Orchestrator checklist

Same as Phase 2 §3.3:
- Each chunk is an `Agent` call with `model: sonnet` and `isolation: worktree`. Its prompt is **§4 + §5 + its card**. Agents may read the main plan, this plan's §1–§2, and the Phase 1 and 2 plans for background.
- Worktree agents start from the session's starting commit, so each brief begins with `git merge --ff-only main`.
- **At most 3 agents at once** (the HAOS VM still holds about 6 GB of the Mac's 8 GB).
- **Each agent gets its own target directory:** `CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card>`. After merging a card, delete it. Run `df -h ~` before each batch and keep 15 GB free.
- Review every diff against its card before merging. Send fixes back to the **same** agent with `SendMessage`.
- After each merge batch, run §4 rule 8 for the whole workspace (`--workspace` in place of `-p`) with the orchestrator's own target directory, plus `cargo deny check`.
- A chunk that needs a contract change stops and reports. The orchestrator decides, edits the contract on `main`, and tells affected agents to rebase.
- **L0 runs alongside F0.** If L0.2's fixture is ready before CO starts, CO's real-data test uses it; otherwise CO's test skips when the file is missing, and the orchestrator runs it once the fixture lands.
- **Phase 2 is still in its first week of mornings.** No card touches the Dyson plugin or the automation engine, and nothing restarts the service before wave 5.

### 3.4 Cargo.lock

F0 adds only the new workspace crate. No chunk adds an external crate. If a merge conflicts on `Cargo.lock`, take `main`'s and run `cargo check --workspace`.

---

## 4. Rules for every chunk (paste into every brief)

1. **Read first:** main plan §1, §3, §4.3 and §5; this plan's §1, §2, §5 and your card. Before using a crate, read its docs.rs page for the pinned version (axum 0.8, minijinja 3, rusqlite 0.41, serde-saphyr 2, jiff 0.2, tokio 1.54 may be newer than you remember).
2. **Stay in your files.** Edit only the files your card says you own. If you need a change anywhere else, especially to a §5 contract, don't make it. Finish what you can, and put a "contract change request" with the exact diff in your report.
3. **No new dependencies** beyond `[workspace.dependencies]`.
4. **Lar runs on tokio's single-threaded (`current_thread`) runtime. Never block it:**
   - no file or database I/O on it (the history thread does all of it)
   - no `std::thread::sleep`
   - no CPU-heavy work (decoding a day of blocks belongs on the history thread)
   - never hold a `std::sync` lock across `.await`

   Every long-running loop also waits on cancellation and exits within 1 s of it.
5. **Errors:** no `unwrap()`/`expect()` outside tests, unless a comment says why it can't fail. No `unsafe`. Library crates return `thiserror` types (`HistoryError`); `anyhow` only in the binary and xtask.
6. **No secret in history.** Lar records entity states, never plugin config. Don't log state values above `debug`. Device-provided strings (states, attribute values) are escaped wherever they reach HTML or SVG.
7. **Tests are deterministic.**
   - No real network and no real device. A test that needs one is `#[ignore]` and named `*_live`.
   - Timing logic uses `#[tokio::test(start_paused = true)]` with `FakeClock`. With paused time, tokio jumps the clock whenever the runtime is idle, **including while it waits on the history thread**. Tests that use a real thread must not depend on how much simulated time passes during a query.
   - Never depend on the machine's time zone: pass `America/Los_Angeles` or UTC explicitly.
   - Pseudo-random test data comes from a hand-written xorshift with a fixed seed.
8. **Done** means all three pass in your worktree, and then you commit to your branch (replace `<card>` with your card's name in lowercase):
   ```
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo fmt --all --check
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo clippy -p <your crate> --all-targets --all-features -- -D warnings
   CARGO_TARGET_DIR=/Users/jimhe/.cache/lar-target-<card> CARGO_BUILD_JOBS=4 PATH=/Users/jimhe/.cargo/bin:/usr/bin:/bin cargo test -p <your crate> --all-features
   ```
   Your shell rejects `source`, heredocs and `$HOME`; write files with the Write tool. Don't build `--release` unless your card says so.
9. **Docs:** a one-line doc comment on every public item. Comments explain *why*, not what.
10. **Report back** in at most 40 lines:
    - what you built and the files you touched
    - the number of tests and their result, and the exact commands you ran
    - anything that differs from your card, and why
    - contract change requests and open questions
    - any measured numbers your card asks for

---

## 5. Contracts (written by F0, frozen once it merges)

Signatures are binding. F0 makes them compile, using `todo!()` where another card owns the body. Pseudocode in `/* … */` shows intent, not exact fields. Every public data type derives `Clone, Debug, PartialEq`, plus `Eq` where it holds no `f64`.

### 5.1 Workspace changes

| Change | Notes |
|---|---|
| New crate | `crates/lar-history` (`lar-history`; the `crates/*` glob already includes it). In `[workspace.dependencies]`: `lar-history = { path = "crates/lar-history", default-features = false }`, like `lar-store`. |
| `lar-history` features | `default = ["sqlite"]`, `sqlite = ["dep:rusqlite"]`, `testing = []` (`FakeHistory`). |
| `lar-history` dependencies | `lar-core`, `lar-config`, `lar-plugin-api`, `async-trait`, `jiff`, `serde_json`, `thiserror`, `tokio`, `tokio-util`, `tracing`, `rusqlite` (optional). Dev: `tempfile`, `tokio` (`test-util`, `rt-multi-thread`), `lar-plugin-api` (`testing`). |
| `lar-api` | `lar-history` (no default features) as a dependency; `lar-history` with `testing` as a dev-dependency. |
| `lar` | feature `history = ["lar-history/sqlite"]`, added to `default`; `lar-history` as a dependency; `lar-history` with `testing` as a dev-dependency. |
| No external crates | `cargo deny check` must stay clean without changes to `deny.toml`. |

### 5.2 File ownership

```
Cargo.toml                                                                       [F0]
crates/lar-history/   Cargo.toml  src/lib.rs (in full)  src/testing.rs (in full)     [F0]
                      src/sqlite/mod.rs src/sqlite/schema.rs (in full)  tests/schema.rs  [F0]
                      src/codec.rs src/rules.rs src/recorder.rs src/chart.rs (signatures)  [F0]
                      src/sqlite/write.rs src/sqlite/read.rs src/writer.rs src/task.rs (signatures)  [F0]
                      src/ha_import.rs (signatures)                                  [F0]
                      src/codec.rs (bodies)  tests/codec.rs                          [CO]
                      src/rules.rs (bodies)  tests/rules.rs                          [RU]
                      src/recorder.rs (bodies)  tests/recorder.rs                    [RE]
                      src/chart.rs (bodies)  tests/chart.rs                          [CH]
                      src/sqlite/write.rs (bodies)  tests/sqlite_write.rs            [SW]
                      src/sqlite/read.rs (bodies)  tests/sqlite_read.rs              [SR]
                      src/writer.rs src/task.rs (bodies)  tests/writer.rs tests/task.rs  [WR]
                      tests/pipeline.rs  examples/crash_loop.rs                      [WI]
                      src/ha_import.rs (bodies)  tests/ha_import.rs                  [HI]
                      examples/soak.rs                                               [E]
                      tests/fixtures/dyson-7d.csv                                    [L0, committed by the orchestrator]
crates/lar-config/    src/history.rs (types, Default)  src/model.rs  src/lib.rs      [F0]
                      src/history.rs (deserializer bodies)  tests/history.rs         [RU]
crates/lar-api/       Cargo.toml  src/hub.rs  src/testing.rs  src/lib.rs             [F0]
                      src/history.rs (route table and stubs)                         [F0]
                      src/history.rs (bodies)  tests/history_api.rs                  [AP]
                      src/ui/mod.rs (the two `mod` lines only)                       [F0]
                      src/ui/svg.rs src/ui/history.rs (signatures, test-module lines)  [F0]
                      src/ui/svg_tests.rs src/ui/history_tests.rs (empty)            [F0]
                      src/ui/svg.rs (bodies)  src/ui/svg_tests.rs                    [SV]
                      src/ui/history.rs (bodies)  src/ui/history_tests.rs            [UI]
                      src/ui/mod.rs (entity_page, the entity handler, status only)   [UI]
                      templates/entity.html templates/status.html templates/style.css  tests/ui_history.rs  [UI]
crates/lar/           Cargo.toml  src/main.rs                                        [F0]
                      src/cli.rs (only the `history` stub)  src/import.rs (only the `history` stub)  [F0]
                      src/cli.rs (`history` body)  tests/history_cli.rs              [CL]
                      src/import.rs (`history` body)  tests/import_history.rs        [HI]
                      src/serve.rs  src/hub.rs  tests/history_check.rs               [WI]
                      tests/history_e2e.rs                                           [E]
dev/ci-config/**  .github/workflows/ci.yml  budgets.toml  bench/BASELINE.md  bench/results/phase3/**  [E]
phase-3-plan.md §2.4 and §15 (findings, progress)                                [L0, the orchestrator]
```

### 5.3 `lar-history`'s `lib.rs` (F0 writes it in full)

```rust
pub mod chart;     // CH
pub mod codec;     // CO
pub mod recorder;  // RE
pub mod rules;     // RU
#[cfg(feature = "sqlite")] pub mod sqlite;      // F0 + SW + SR
#[cfg(feature = "sqlite")] pub mod ha_import;   // HI
#[cfg(feature = "testing")] pub mod testing;    // F0
mod task;          // WR
mod writer;        // WR
pub use task::{spawn, RecorderDeps, Timings};
pub use writer::HistoryHandle;

/// How long 5-minute statistics are kept (D43).
pub const KEEP_5M: SignedDuration = SignedDuration::from_hours(240);
/// The API's cap on rows in one history answer (D38).
pub const MAX_PERIOD_ROWS: usize = 50_000;
/// `at_ms.div_euclid(3_600_000)`: the hour a reading belongs to.
pub fn hour_of(at_ms: i64) -> i64;
/// `at_ms.div_euclid(300_000) * 300`: the start, in epoch seconds, of the 5-minute window holding `at_ms`.
pub fn window_of(at_ms: i64) -> i64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SeriesKind { Numeric, Text }

/// One series: an entity's values of one kind in one unit (D33). `unit` is "" for text or no unit.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SeriesKey { pub entity_id: String, pub kind: SeriesKind, pub unit: String }

pub struct SeriesInfo {
    pub key: SeriesKey,
    pub first: Option<Timestamp>,     // earliest data of any kind, imported statistics included
    pub last: Option<Timestamp>,      // newest reading or text row
    pub raw_since: Option<Timestamp>, // oldest raw reading or text row still kept
    pub has_stats: bool,              // any 5-minute or hourly row exists
}

/// A recorded value.
pub enum Recorded { Num(f64), Text(String), Gap }

/// Statistics of one 5-minute window or one hour. `secs` is how many seconds of numeric data it covers.
pub struct Stat { pub start: Timestamp, pub mean: f64, pub min: f64, pub max: f64, pub secs: f64 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period { FiveMinutes, Hour }

/// What the recorder asks the store to save (D29, D39).
pub enum Op {
    /// A numeric reading; `raw` is the state string, `None` a gap.
    Reading { key: SeriesKey, at_ms: i64, raw: Option<String> },
    /// A text state; `state` gives the string and the attributes.
    Text { key: SeriesKey, at_ms: i64, state: Arc<State> },
    /// One 5-minute window, possibly partial (D34).
    Stat5m { key: SeriesKey, start_s: i64, mean: f64, min: f64, max: f64, secs: f64 },
    /// The recorder missed events between these times (D39).
    Gap { from_ms: i64, to_ms: i64 },
}

// ---- queries ----
pub enum Page { Newest, Before(Timestamp), After(Timestamp) }
pub struct ReadingsQuery { pub entity_id: String, pub start: Timestamp, pub end: Timestamp, pub page: Page, pub limit: usize }
/// One row of the readings table (main plan §4.3, "Individual readings").
pub struct ReadingRow {
    pub at: Timestamp,
    pub value: Recorded,              // for an hourly row, Num(mean)
    pub unit: String,
    pub until: Option<Timestamp>,     // text rows: when the next change came; None while current
    pub hourly: Option<Stat>,         // set when the raw readings for this hour are gone
}
/// Newest first. `earlier`/`later`: whether rows exist beyond this page inside the range.
pub struct ReadingsPage { pub rows: Vec<ReadingRow>, pub earlier: bool, pub later: bool }

pub struct ChartQuery { pub entity_id: String, pub start: Timestamp, pub end: Timestamp, pub now: Timestamp, pub width: u32 }
pub struct Bucket { pub start: Timestamp, pub end: Timestamp, pub first: f64, pub last: f64, pub min: f64, pub max: f64, pub gap_after: bool }
pub struct Segment { pub start: Timestamp, pub end: Timestamp, pub state: String }
pub enum ChartData {
    Empty,
    /// Every reading in range, the one in effect at `start` first (stamped `start`). None = gap.
    Points { unit: String, points: Vec<(Timestamp, Option<f64>)> },
    Buckets { unit: String, buckets: Vec<Bucket> },
    Hourly { unit: String, hours: Vec<Stat> },
    Timeline { segments: Vec<Segment> },
}
/// `note` says, for example, "Earlier readings were in °C; they are in the table."
pub struct Chart { pub data: ChartData, pub note: Option<String> }

pub struct PeriodQuery { pub entity_ids: Vec<String>, pub start: Timestamp, pub end: Timestamp }
/// One HA state object. The API decides what `minimal_response` and `no_attributes` leave out.
pub struct PeriodState { pub entity_id: String, pub state: String, pub attributes: Attributes, pub last_changed: Timestamp }

pub struct StatsQuery { pub entity_ids: Vec<String>, pub period: Period, pub start: Timestamp, pub end: Timestamp }

pub struct HistoryStatus {
    pub path: PathBuf, pub bytes: u64, pub wal_bytes: u64, pub series: u64,
    pub growth_per_day: Option<i64>,              // bytes; None until two days are logged
    pub gaps: Vec<(Timestamp, Timestamp)>,        // newest 10
    pub write_errors: u64, pub last_write: Option<Timestamp>,   // filled by HistoryHandle
}

pub struct PackReport { pub blocks: usize, pub readings: usize, pub stat_rows: usize, pub hours: usize }
pub struct PurgeReport { pub blocks: usize, pub text_rows: usize, pub stat_rows: usize }
pub struct ImportReport { pub imported: usize, pub skipped: usize }

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HistoryError {
    #[error("{0}")] NotFound(String),
    #[error("{0}")] BadQuery(String),
    #[error("{0}")] TooLarge(String),
    #[error("history store error: {0}")] Backend(String),
    #[error("history store is corrupt: {0}")] Corrupt(String),
    #[error("history is closed")] Closed,
}

/// What the API and UI read (D28). `HistoryHandle` implements it; `FakeHistory` too.
#[async_trait]
pub trait HistoryReader: Send + Sync + 'static {
    async fn series(&self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError>;  // oldest first
    async fn readings(&self, q: ReadingsQuery) -> Result<ReadingsPage, HistoryError>;
    async fn chart(&self, q: ChartQuery) -> Result<Chart, HistoryError>;
    async fn period(&self, q: PeriodQuery) -> Result<Vec<Vec<PeriodState>>, HistoryError>;
    async fn statistics(&self, q: StatsQuery) -> Result<Vec<(String, Vec<Stat>)>, HistoryError>;
    async fn status(&self) -> Result<HistoryStatus, HistoryError>;
}

/// Where the recorder task sends its work (D36). `HistoryHandle` implements it; WR's tests use a recording fake.
pub trait Sink: Send + Sync + 'static {
    fn append(&self, ops: Vec<Op>, now: Timestamp);   // one transaction
    fn pack(&self, before_hour: i64);
    fn purge(&self, now: Timestamp);
    fn close(&self) -> BoxFuture<'_, ()>;             // drains, then closes; idempotent
}

/// Synchronous on purpose: it only runs on the history thread (D36).
pub trait HistoryStore: Send + 'static {
    fn append(&mut self, ops: &[Op]) -> Result<(), HistoryError>;
    fn pack(&mut self, before_hour: i64) -> Result<PackReport, HistoryError>;
    fn purge(&mut self, now: Timestamp, rules: &Rules) -> Result<PurgeReport, HistoryError>;
    fn import_hourly(&mut self, key: &SeriesKey, rows: &[Stat]) -> Result<ImportReport, HistoryError>;
    fn series(&mut self, entity_id: &str) -> Result<Vec<SeriesInfo>, HistoryError>;
    fn readings(&mut self, q: &ReadingsQuery) -> Result<ReadingsPage, HistoryError>;
    fn chart(&mut self, q: &ChartQuery) -> Result<Chart, HistoryError>;
    fn period(&mut self, q: &PeriodQuery) -> Result<Vec<Vec<PeriodState>>, HistoryError>;
    fn statistics(&mut self, q: &StatsQuery) -> Result<Vec<(String, Vec<Stat>)>, HistoryError>;
    fn status(&mut self) -> Result<HistoryStatus, HistoryError>;   // write_errors and last_write left 0/None
}
```

`testing.rs` (F0 in full): `FakeHistory` implements `HistoryReader`. One scripted answer per method (`set_series`, `set_readings`, `set_chart`, `set_period`, `set_statistics`, `set_status`), returned for every call; unscripted methods return empty results (`Ok(vec![])`, a page with no rows, `ChartData::Empty`, a zeroed status). Every call is recorded (`queries() -> Vec<FakeQuery>`, an enum with one variant per method holding its argument).

### 5.4 The block format (CO)

`codec.rs`:

```rust
/// A numeric state as stored: an exact decimal, a float that isn't one, or a gap.
pub enum Sample { Dec { mantissa: i64, scale: u8 }, Float(f64), Gap }
impl Sample {
    /// `^-?[0-9]+(\.[0-9]+)?$` with at most 9 decimals and |mantissa| < 2^53 → Dec;
    /// else any finite `str::parse::<f64>` → Float; else Gap ("unavailable", "inf", "NaN", "").
    pub fn parse(state: &str) -> Sample;
    /// Dec → mantissa as f64 / 10^scale (exact division, so equal to parsing the string); Gap → None.
    pub fn value(&self) -> Option<f64>;
}
pub enum CodecError { Version(u8), Scale(u8), Truncated, Trailing, Unsorted, OutsideHour(i64), Kind(u8), Count }
pub fn encode(hour: i64, points: &[(i64, Sample)]) -> Result<Vec<u8>, CodecError>;
pub fn decode(hour: i64, bytes: &[u8]) -> Result<Vec<(i64, Sample)>, CodecError>;
/// Sorted by time (stable: `existing` first at equal times), dropping a point equal in time and value to the one before it.
pub fn merge(existing: Vec<(i64, Sample)>, staged: Vec<(i64, Sample)>) -> Vec<(i64, Sample)>;
pub fn write_varint(out: &mut Vec<u8>, v: u64);
pub fn read_varint(bytes: &[u8], pos: &mut usize) -> Result<u64, CodecError>;
pub fn zigzag(v: i64) -> u64;
pub fn unzigzag(v: u64) -> i64;
```

**Format v1.** Times are epoch milliseconds; a block holds times in `[hour × 3_600_000, (hour + 1) × 3_600_000)`, sorted, equal times allowed.

1. `0x01` (version), then the scale `p` (one byte, 0–9): the largest `scale` of any `Dec` in the block, 0 if none.
2. Varint (unsigned LEB128): the number of points.
3. Per point, a varint of `(dt << 1) | special`, where `dt` is the gap in ms from the previous point (the first from the hour's start).
   - `special = 0`: a zigzag varint of `m − prev_m`, where `m` is the mantissa rescaled to `p` and `prev_m` starts at 0 and follows each such point. A `Dec` whose rescaled mantissa overflows or reaches 2^53 is written as a float instead.
   - `special = 1`: one byte, `0` a gap or `1` a float followed by its 8 bytes little-endian. `prev_m` is unchanged.
4. Nothing after the last point (`Trailing` otherwise).

Decoding gives `Dec { mantissa, scale: p }` for every decimal point, so `"20"` stored beside `"20.25"` comes back as `Dec { 2000, 2 }`; its `value()` is still exactly 20.0.

**The vector** (hour 0): `(1000, "20.5")`, `(31000, "20.6")`, `(61000, gap)`, `(91000, "1e3")` encodes to 27 bytes:
`01 01 04  D0 0F 9A 03  E0 D4 03 02  E1 D4 03 00  E1 D4 03 01 00 00 00 00 00 40 8F 40`

### 5.5 The schema (F0 writes `sqlite/schema.rs` in full)

```sql
PRAGMA journal_mode = WAL;            -- D42
PRAGMA synchronous = NORMAL;
PRAGMA cache_size = -512;
PRAGMA journal_size_limit = 4194304;
PRAGMA busy_timeout = 5000;
CREATE TABLE IF NOT EXISTS series (
  id INTEGER PRIMARY KEY,
  entity_id TEXT NOT NULL, kind INTEGER NOT NULL /* 0 numeric, 1 text */, unit TEXT NOT NULL,
  first_ms INTEGER,                   -- first reading Lar recorded; NULL while only imported data exists
  last_ms INTEGER,
  UNIQUE (entity_id, kind, unit));
CREATE TABLE IF NOT EXISTS staging (  -- numeric readings not packed yet; append-only, no index (D29)
  id INTEGER PRIMARY KEY, series_id INTEGER NOT NULL, at_ms INTEGER NOT NULL, raw TEXT /* NULL = gap */);
CREATE TABLE IF NOT EXISTS num_blocks (
  series_id INTEGER NOT NULL, hour INTEGER NOT NULL, count INTEGER NOT NULL, data BLOB NOT NULL,
  PRIMARY KEY (series_id, hour)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS attributes (id INTEGER PRIMARY KEY, hash INTEGER NOT NULL, json TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS attributes_hash ON attributes (hash);
CREATE TABLE IF NOT EXISTS text_states (
  series_id INTEGER NOT NULL, at_ms INTEGER NOT NULL, state TEXT NOT NULL, attrs_id INTEGER NOT NULL,
  PRIMARY KEY (series_id, at_ms)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS stats_staging (
  id INTEGER PRIMARY KEY, series_id INTEGER NOT NULL, start_s INTEGER NOT NULL,
  mean REAL NOT NULL, min REAL NOT NULL, max REAL NOT NULL, secs REAL NOT NULL);
CREATE TABLE IF NOT EXISTS stats_5m (
  series_id INTEGER NOT NULL, start_s INTEGER NOT NULL,
  mean REAL NOT NULL, min REAL NOT NULL, max REAL NOT NULL, secs REAL NOT NULL,
  PRIMARY KEY (series_id, start_s)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS stats_hour (
  series_id INTEGER NOT NULL, start_s INTEGER NOT NULL,
  mean REAL NOT NULL, min REAL NOT NULL, max REAL NOT NULL, secs REAL NOT NULL,
  imported INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (series_id, start_s)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS gaps (from_ms INTEGER NOT NULL, to_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS size_log (day TEXT PRIMARY KEY, bytes INTEGER NOT NULL) WITHOUT ROWID;
```

`user_version` 1, set on creation; any other version is `Corrupt("unsupported schema version N")`. `sqlite/mod.rs` (F0 in full): `pub struct SqliteHistory { conn, path, series_cache: HashMap<SeriesKey, i64> }`, `SqliteHistory::open(path) -> Result<Self, HistoryError>`, `pub fn numeric_series(&mut self) -> Result<Vec<SeriesKey>, HistoryError>` (for HI), and the `HistoryStore` impl, each method a one-line call into `write.rs` (`append`, `pack`, `purge`, `import_hourly`) or `read.rs` (the rest). Both files get `pub(crate) fn series_id(&mut self, key, create: bool) -> Result<Option<i64>, HistoryError>` from F0 in `mod.rs` (get-or-create with `INSERT OR IGNORE` then `SELECT`, cached).

### 5.6 What the recorder does (RE)

`recorder.rs`:

```rust
/// Rules resolved per entity; the closure is `Rules::for_entity` in production (WR wires it).
pub type RuleFn = Box<dyn Fn(&str) -> EntityRules + Send>;
pub struct Recorder { /* per entity: rules, series key, last text state, last saved reading, held reading, stats window */ }
impl Recorder {
    pub fn new(rules: RuleFn) -> Self;
    pub fn start(&mut self, now: Timestamp, states: &[Arc<State>]) -> Vec<Op>;   // D39
    pub fn on_change(&mut self, new: &Arc<State>) -> Vec<Op>;
    pub fn tick(&mut self, now: Timestamp) -> Vec<Op>;
    pub fn resync(&mut self, now: Timestamp, states: &[Arc<State>]) -> Vec<Op>;  // D39
    pub fn finish(&mut self, now: Timestamp) -> Vec<Op>;                         // D34
    pub fn tracked(&self) -> usize;
}
/// D31: the series key a state belongs to.
pub fn classify(state: &State) -> SeriesKey;
/// D34: numeric and `state_class` is "measurement".
pub fn has_statistics(state: &State) -> bool;
```

**Per state change** (`on_change`), for entity `e` with rules `r`; "time" means `new.last_changed` in ms:
1. `r.exclude` → nothing at all.
2. `key = classify(new)`. If `e` was tracked under another key (D33): release its held reading (if any, saved with its own time), close its statistics with a partial `Stat5m` at this time, and start fresh under the new key.
3. **Text:** if the state string differs from the last one recorded for `e` (or there is none): `Op::Text`. Otherwise nothing.
4. **Numeric:** `v = Sample::parse(state).value()`. If the state string equals the last one offered for `e`, nothing (an attribute-only change). Otherwise:
   - **Statistics** (if `has_statistics`): advance the window to this time (closing windows as `tick` does), add the value.
   - **Rules:** if `v` is a gap, or the last saved reading was a gap, or nothing was saved yet: save a held reading first (if any), then save this one at once. Otherwise hold it (replacing any held one) and run *release* at this time.
   - **Release at time t:** if a reading is held and (`min_interval` is zero or `t ≥ last_saved_at + min_interval`): drop it from hold; if both it and the last saved value are numbers and `|v − last| < min_change`, discard it; else save it with its **own** time.
   - "Save" emits `Op::Reading { raw: Some(state) }` or `{ raw: None }` for a gap.

**Statistics windows** (one per measurement entity). Window `w` covers `[w×300 s, (w+1)×300 s)` UTC. It keeps `cur: Option<f64>`, `since_ms`, `sum` (value × seconds), `secs`, `min`, `max`.
- *Advance to t:* if `cur` is a number, `sum += cur × (t − since)/1000` and `secs += (t − since)/1000`; then `since = t`. A time before `since` counts as `since`.
- *Add value v at t:* advance to t, `cur = v`; a number updates `min`/`max`.
- *Close:* advance to the window's end; if `secs > 0`, emit `Stat5m { start_s: w×300, mean: sum/secs, min, max, secs }`; then `sum = secs = 0`, `min = max = cur`, `w += 1`.
- `tick(now)` closes every window that ended at or before `now` (a value held through several windows gives each its row). If more than 288 windows (a day) have ended, it closes only the open window and skips to the window holding `now`, with `since` at that window's start: the skipped time is a gap, since Lar was most likely stopped or asleep. A reading's time triggers the same closing first. `tick` also runs *release* at `now` for every entity.
- `start(now, states)`: offers each state with its own `last_changed` (texts as `Op::Text`, numbers as saved readings, ignoring `min_interval`), and opens each measurement entity's window at `now` with `cur` = its value.
- `resync(now, states)`: `Op::Gap { from: the newest event time seen, or the start time; to: now }`, then each state as `on_change` would treat it.
- `finish(now)`: saves every held reading with its own time, then for each window advances to `now` and emits a partial `Stat5m` if `secs > 0` (same `start_s` as the full window would have).

### 5.7 Config and rules (RU)

`lar-config/src/history.rs` (F0: the types and `Default`; RU: the three `deserialize_with` functions and `validate`):

```rust
/// The `history:` section of lar.yaml. Absent = these defaults.
#[derive(Debug, Clone, Deserialize, PartialEq)] #[serde(deny_unknown_fields)]
pub struct HistoryConfig {
    #[serde(default = "yes")] pub enabled: bool,                                  // false: no recorder, no charts
    #[serde(default = "history_db")] pub path: PathBuf,                           // "history.db", relative to the config dir
    #[serde(default = "year", deserialize_with = "keep_raw")] pub keep_raw: KeepRaw,
    #[serde(default)] pub exclude: Vec<String>,
    #[serde(default)] pub entities: BTreeMap<String, EntityRule>,
    #[serde(default = "thirty_s", deserialize_with = "flush_interval")] pub flush_interval: Duration,
}
#[derive(Debug, Clone, Deserialize, PartialEq)] #[serde(deny_unknown_fields)]
pub struct EntityRule {
    pub exclude: Option<bool>,
    #[serde(default, deserialize_with = "opt_keep_raw")] pub keep_raw: Option<KeepRaw>,
    #[serde(default, deserialize_with = "opt_interval")] pub min_interval: Option<Duration>,
    #[serde(default, deserialize_with = "opt_min_change")] pub min_change: Option<f64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum KeepRaw { Forever, For(Duration) }
```

- **Spans:** `<integer><unit>` with unit `s`, `m`, `h`, `d` or `w`, or a bare non-negative integer of seconds. `keep_raw` also takes `forever` and must be at least `1h`; `min_interval` at most `1d`; `flush_interval` from `1s` to `10m`; `min_change` finite and ≥ 0. The `deserialize_with` functions reject bad values at load time, so the error carries `lar.yaml:line:column`. Errors say `expected a number with a unit, such as 30s, 10m, 12h, 365d or 4w` (plus `or forever` for `keep_raw`) and quote the value.
- **Globs** (in `exclude` and as `entities` keys): lowercase letters, digits, `_`, `.`, `*` (any run, including empty) and `?` (one character); nothing else. `validate(&HistoryConfig) -> Vec<String>` lists bad globs; `lar check` prints them (WI).

`lar-history/src/rules.rs` (F0: signatures; RU: bodies):

```rust
pub struct EntityRules { pub exclude: bool, pub keep_raw: KeepRaw, pub min_interval: Duration, pub min_change: f64 }
pub struct Rules { /* defaults, exclude globs, rules sorted by precedence */ }
impl Rules {
    pub fn from_config(c: &HistoryConfig) -> Result<Rules, Vec<String>>;
    pub fn for_entity(&self, entity_id: &str) -> EntityRules;
}
impl Default for Rules { /* nothing excluded, keep_raw 365d, no min_interval, no min_change */ }
pub fn glob_match(pattern: &str, text: &str) -> bool;
```

`for_entity`: excluded if any `exclude` glob matches, or the winning rule says `exclude: true`. The winning rule is the matching `entities` key with no wildcard if there is one; otherwise the one with the most literal (non-wildcard) characters; ties go to the alphabetically first pattern. Its unset fields fall back to the top-level `keep_raw` and to zero.

### 5.8 Queries and chart rules (SR, CH)

**Which data a query sees.** Every query first gets `series(entity)`. "Raw" means `num_blocks` plus `staging` for numeric series and `text_states` for text. Rows the task hasn't flushed yet are not visible (up to `flush_interval`). A staged reading equal in time and value to one already seen (packed or staged) is dropped, because startup re-offers restored states (D39) and only the packer removes those for good.

- **`readings`:** rows of every series of the entity with `start ≤ at < end`, newest first, `limit` per page (`Before(t)`: `at < t`; `After(t)`: the `limit` oldest with `at > t`, returned newest first). For a numeric series, hours older than its `raw_since` come from `stats_hour` as `hourly` rows. A text row's `until` is the next row's time, also when the next row is on another page. `earlier`/`later` say whether rows exist beyond the page within `[start, end)`.
- **`chart`** (D37): the entity's newest series (largest `last`; ties to numeric). `note` mentions any older series' unit. Text → `chart::timeline`. Numeric → `chart::pick_source`; raw → the samples in range plus the one in effect at `start` → `chart::numeric`; hourly → `stats_hour` rows in range → `ChartData::Hourly`.
- **`period`:** per entity, in the order asked, every raw row of every series in `[start, end)` oldest first, preceded by the row in effect at `start` stamped `start`. Numeric states format as `f64` `Display` (`67.7`, `20`), gaps as `unavailable`, attributes `{"unit_of_measurement": unit}` (or `{}` with no unit). Text rows carry their stored attributes. Entities with no rows are left out. More than `MAX_PERIOD_ROWS` in total is `TooLarge("more than 50000 rows; ask for a shorter range")`.
- **`statistics`:** the newest numeric series of each entity. `FiveMinutes`: `stats_5m` plus the merged unpacked `stats_staging` rows; `Hour`: `stats_hour` only (an hour is complete only once packed). Rows with `start` in `[start, end)`, oldest first.
- **`status`:** file sizes of `path` and `path-wal`, the series count, growth per day from `size_log` (newest entry minus the oldest within the last 8 days, divided by the days between; `None` with fewer than two), the newest 10 gaps.

`chart.rs` (CH):

```rust
pub enum Source { Raw, Hourly }
/// D37: Hourly when the range is longer than 7 days or starts before `raw_since`, and the series has statistics.
pub fn pick_source(start: Timestamp, end: Timestamp, raw_since: Option<Timestamp>, has_stats: bool) -> Source;
/// `samples` sorted, the one in effect at `start` first. Empty if there is no number; Points if
/// `samples.len() <= width`; otherwise `width` equal buckets over [start, min(end, now)).
pub fn numeric(unit: &str, samples: &[(Timestamp, Option<f64>)], start: Timestamp, end: Timestamp, now: Timestamp, width: u32) -> ChartData;
/// Segments from each row to the next (the last to min(end, now)); gap states left out; equal neighbours merged.
pub fn timeline(rows: &[(Timestamp, String)], start: Timestamp, end: Timestamp, now: Timestamp) -> ChartData;
```

A **bucket** holds the value carried in from before it (if a number) and every number in it; `first`/`last` are the first and last of those, `gap_after` says the value at the bucket's end is a gap. A bucket with no number is left out. A value that holds through several buckets appears in each of them, so a steady sensor draws a flat line rather than gaps.

### 5.9 The history thread and the recorder task (WR)

```rust
// writer.rs
pub struct HistoryHandle { /* mpsc::Sender<Msg>, Arc<AtomicU64> errors, Arc<Mutex<Option<Timestamp>>> last_write, thread */ }
impl HistoryHandle {
    /// Starts the "lar-history" thread around `store`.
    pub fn spawn(store: Box<dyn HistoryStore>, rules: Arc<Rules>) -> Self;
    pub fn write_errors(&self) -> u64;
}
impl Sink for HistoryHandle { /* queue; failures are logged at error and counted */ }
#[async_trait] impl HistoryReader for HistoryHandle { /* each method: a message with a oneshot; after close: Closed */ }

// task.rs
pub struct Timings { pub flush_every: Duration, pub pack_grace: Duration, pub first_maintenance: Duration, pub purge_every: Duration }
impl Default for Timings { /* 30 s, 60 s, 60 s, 24 h */ }
pub struct RecorderDeps {
    pub bus: Bus, pub states: Arc<dyn StateReader>, pub clock: Arc<dyn Clock>,
    pub sink: Arc<dyn Sink>, pub rules: Arc<Rules>, pub timings: Timings, pub cancel: CancellationToken,
}
/// Subscribes to the bus before returning (call it before plugins start), then runs until `cancel`.
pub fn spawn(deps: RecorderDeps) -> tokio::task::JoinHandle<()>;
```

**The task's loop** keeps a `Vec<Op>` buffer and recomputes its next deadline from `clock.now()` each time round, sleeping at most 60 s at a time (the wall clock can jump while a Mac sleeps):
- **Start:** `recorder.start(now, states.all())`.
- **An event:** `StateChanged` → `on_change(new)`; `Lagged` → `resync(now, states.all())` with a `warn!`; others ignored.
- **Each 5-minute boundary:** `tick(now)`.
- **Every `flush_every`:** if the buffer isn't empty, `sink.append(buffer, now)`.
- **At each hour's start plus `pack_grace`:** flush, then `sink.pack(hour_of(now))`.
- **`first_maintenance` after start, then every `purge_every`:** flush, `pack`, then `purge(now)`.
- **Cancel:** drain the bus with `try_recv` as `store_subscriber` does, append `finish(now)` to the buffer, flush, `sink.close().await`.

**The thread** runs each message in order: `append` (one transaction; sets `last_write`), `pack`, `purge`, queries, and `close` (drop the store, reply, exit). Dropping the handle without `close` lets it drain and exit, like `StoreHandle`.

### 5.10 The API (AP)

`lar-api/src/history.rs` adds these routes behind auth. Without a history reader (`hub.history()` is `None`), each answers `404 {"message": "History is turned off."}`.

| Route | Parameters | Answer |
|---|---|---|
| `GET /api/history/period` and `/api/history/period/{start}` | `start` RFC 3339 (default: now − 1 day); `filter_entity_id` (required, comma-separated); `end_time` (default start + 1 day); `minimal_response`, `no_attributes`, `significant_changes_only` (flags; the last is accepted and ignored) | HA's shape (§2.2). With `minimal_response`, items after each list's first are `{"state", "last_changed"}`; with `no_attributes`, `attributes` is `{}`. Full items have `entity_id`, `state`, `attributes`, `last_changed`, and `last_updated` equal to `last_changed`. |
| `GET /api/lar/statistics` | `statistic_id` (required, comma-separated); `period` `5minute` or `hour` (default `hour`; others → 400 "Lar keeps 5minute and hour statistics"); `start_time` (default now − 1 day); `end_time` (default now) | `{"<id>": [{"start": ms, "end": ms, "mean", "min", "max"}]}`; `start`/`end` are epoch milliseconds as numbers, as HA's WebSocket answer has them. Entities without statistics are left out. |
| `GET /api/lar/history/status` | none | `HistoryStatus` as JSON: `path`, `bytes`, `wal_bytes`, `series`, `growth_per_day` (or null), `write_errors`, `last_write`, `gaps: [{"from", "to"}]` |

Times are RFC 3339 with an offset (`Z` or `+00:00`); anything else → 400 "use an RFC 3339 time such as 2026-11-08T00:00:00Z". An end before the start → 400. Error mapping: `NotFound` 404, `BadQuery` and `TooLarge` 400, `Closed` 503, `Backend` and `Corrupt` 500, all with `{"message"}`. Timestamps in answers use `jiff::Timestamp`'s `Display`, as `/api/states` does.

`hub.rs` (F0): `fn history(&self) -> Option<Arc<dyn HistoryReader>> { None }` as a provided method on `Hub`; `FakeHub::set_history(Arc<dyn HistoryReader>)` makes it return that.

### 5.11 The entity page, the status page and the SVG (UI, SV)

**`ui/svg.rs`** (SV) is pure:

```rust
pub struct ChartView { pub start: Timestamp, pub end: Timestamp, pub now: Timestamp, pub tz: TimeZone }
/// A complete `<svg>` element; every string from the data is XML-escaped.
pub fn render(data: &ChartData, view: &ChartView) -> String;
/// "12.3 MB" style sizes for the status page (decimal units, one decimal from kB up).
pub fn human_bytes(n: u64) -> String;
```

- **Frame:** `viewBox="0 0 800 240"`, `class="chart"`, `role="img"`. The plot area is x 56–792, y 12–200. `x(t) = 56 + (t − start)/(end − start) × 736`; `y(v) = 200 − (v − lo)/(hi − lo) × 188`. Coordinates are written with one decimal.
- **Y axis:** step = the smallest of 1, 2 or 5 × 10^k that splits `[min, max]` into at most 6 intervals; `lo = floor(min/step) × step`, `hi = ceil(max/step) × step`; if `min == max`, `lo = min − 1` and `hi = max + 1`. Labels use as many decimals as the step needs (step 0.5 → one). Grid lines `class="grid"`, labels `class="axis"` at x 50, right-aligned.
- **X axis:** step = the smallest of 1 m, 5 m, 15 m, 30 m, 1 h, 3 h, 6 h, 12 h, 1 d, 2 d, 7 d, 14 d, 30 d, 90 d, 180 d, 365 d giving at most 8 ticks; ticks fall on multiples of the step in local time (steps of a day or more at local midnight). Labels `%H:%M` below a day, otherwise `%b %-d` (check jiff's padding flags on docs.rs), at y 222.
- **Points:** a step line `<path class="line" d="M… H… V…">`, broken (a new `M`) at each gap, the last value held to `min(end, now)`; plus `<circle class="pt" r="2">` per number with `<title>2026-11-08 06:45:00: 67.7 °F</title>`.
- **Buckets:** per bucket, a `<rect class="bk">` from min to max (at least 1 unit tall) with `<title>06:40–06:52: 67.5–68.1 °F</title>`; a `class="line"` path joins each bucket's `last` to the next one's `first`, except after `gap_after`.
- **Hourly:** a `<path class="band">` polygon over min and max, a step line of the means, and per hour (when 800 or fewer) an invisible `<rect class="hit">` with `<title>Nov 8 06:00–07:00: mean 67.8, 67.5–68.1 °F</title>`.
- **Timeline:** one `<rect class="seg sN">` per segment, y 60–140, `N` the palette index (0–7) of the state in order of first appearance, wrapping; `<title>heat: 06:45 – 19:30 (12h 45m)</title>`; a legend of `<text class="legend">` items below the bar.
- **Empty:** `<text class="muted">No history recorded in this range.</text>` centred.

**The entity page** (UI). When `hub.history()` is `Some`, a "History" section goes between the state table and Attributes:
- Range links `1h 6h 24h 7d 30d 1y all` (`?range=`, default `24h`; the current one has `aria-current="page"`), plus "Earlier" and "Later" (`?range=…&end=<RFC 3339>`, moving by one range; no "Later" once `end` reaches now). `all` runs from the entity's earliest `first` to now and has neither.
- The chart (`history.chart` with width 800, rendered with `svg::render` and the system time zone, inserted with `|safe`), and its `note` under it.
- The readings table (`history.readings`, 100 per page, the chart's range): Time; Value with unit; for text "Lasted" (`2h 3m`, or "still" for the current one); for hourly rows "hourly mean" with min and max. "Newer" / "Older" links use `after=` / `before=` with the row times and keep `range` and `end`.
- A bad `range` falls back to `24h`; a bad `end`, `before` or `after` is a 400 page. A history error shows "History unavailable: <error>" in the section; the rest of the page still works (200).

**The status page** (UI) gains a "History" table when `hub.history()` is `Some`: file (path), size (`human_bytes(bytes + wal_bytes)`), growth per day (or "not known yet"), series, write errors (`bad` class when non-zero), and the newest gaps (or "none").

**`style.css`** (UI) styles `.chart` (width 100%, height auto), `.grid`, `.axis`, `.line` (no fill), `.pt`, `.bk`, `.band` (translucent), `.hit` (transparent), `.legend`, and `.s0`–`.s7`.

### 5.12 Command line additions (F0: the clap definitions in full)

```
lar history <entity_id> [--since <span|time>] [--until <time>] [--csv] [--stats 5minute|hour] [--config <dir>]
lar import history --from <home-assistant_v2.db> [--entity <entity_id>]... [--config <dir>]
```

- `--since` takes `<n>m|h|d|w` (ago) or an RFC 3339 time; default `24h`. `--until` defaults to now.
- `lar import history` needs no running hub (D40), and is safe while one runs.

---

## 6. Wave 0

### F0: Contracts and skeletons

- **Owns:** the [F0] files in §5.2.
- **Steps:**
  1. The workspace changes in §5.1.
  2. `lar-history`: `lib.rs` in full (§5.3, with `hour_of` and `window_of`); `testing.rs` in full; `sqlite/mod.rs` and `sqlite/schema.rs` in full (§5.5); every other module with its §5 signatures and `todo!()` bodies.
  3. `lar-config`: `history.rs` with the §5.7 types, defaults and `Default`; the five `deserialize_with` functions and `validate` as `todo!()`; `LarConfig` gains `#[serde(default)] pub history: HistoryConfig`; re-exports in `lib.rs`.
  4. `lar-api`: `Hub::history` (provided method) and `FakeHub::set_history`; `history.rs` with the §5.10 route table and `todo!()` handlers, merged into the protected router in `lib.rs`; `ui/mod.rs` gains `mod svg; mod history;`; `ui/svg.rs` and `ui/history.rs` with signatures.
  5. `crates/lar`: the `history` feature, the §5.12 clap definitions and dispatch, and `cli::history` and `import::history` stubs.
- **Tests:**
  - `tests/schema.rs`: opening a new file sets `user_version` 1, `journal_mode` `wal` and `synchronous` 1 (NORMAL), and creates every table; opening it again works; a file with `user_version` 7 is `Corrupt("unsupported schema version 7")`.
  - `hour_of(-1) == -1`, `hour_of(3_599_999) == 0`, `window_of(299_999) == 0`, `window_of(300_000) == 300`, `window_of(-1) == -300`.
  - `HistoryConfig::default()`: enabled, `history.db`, `KeepRaw::For(365 days)`, 30 s flush, no rules. A `lar.yaml` without `history:` still loads.
  - `FakeHistory`: a scripted answer comes back for every call; unscripted methods return empty results; `queries()` lists each call with its argument.
  - `HistoryError`'s `Display` texts.
  - `lar --help` lists `history`, and `lar import --help` lists `history`; `--stats` accepts only `5minute` and `hour`.
  - The existing `ui_entities.rs` and `api` tests still pass (no history: nothing changes).
- **Done when:** `cargo check --workspace --all-targets --all-features` passes, and `cargo test --workspace --all-features` passes (tests that reach a `todo!()` are `#[ignore = "until card <X>"]`, listed in the report).
- **Size:** about 800 lines, mostly declarations.

### L0: Live findings (the orchestrator; runs alongside F0)

No Lar code, nothing restarted. Uses HA's own history, which has recorded the Dysons for months.

> **Changed 2026-11-10:** Jim took the HA VM down, so L0 now uses Lar's own `history.db` after its first week (from 2026-11-16). The steps stay the same, but they read Lar's readings and not HA's history API. Lar has recorded the Dysons since 2026-11-09 17:38.

1. **Change rates.** In the browser pane (signed in to HA at `http://192.168.68.55:8123`, as in Phase 2's L0), call HA's `history/period/<7 days ago>?filter_entity_id=…&minimal_response&no_attributes` through the frontend's own `hass.callApi` (so no token is handled) for `sensor.evelyn_temperature`, `sensor.evelyn_humidity`, `sensor.evelyn_air_quality_index`, `sensor.evelyn_volatile_organic_compounds_index`, the four `office` ones, and `climate.evelyn`. Record in §2.4: state changes per day for each, and the share that are `unknown`/`unavailable`.
2. **The fixture.** Save the eight sensors' rows as `crates/lar-history/tests/fixtures/dyson-7d.csv` (`entity_id,ms,state`), with every time shifted so the first is `2026-01-01T00:00:00Z` (`1767225600000`). Commit it on `main` once F0 has merged. No location, name or credential is in it.
3. **Estimate:** changes per day × ~4 bytes × 365 for the two Dysons, in §2.3, against the main plan's ~35 MB.

---

## 7. Wave 1 (6 chunks; batch A: CO, RE, RU; batch B: CH, SV, AP)

### CO: The block codec

- **Owns:** `crates/lar-history/src/codec.rs` (bodies), `crates/lar-history/tests/codec.rs`.
- **Build:** §5.4 exactly, by hand: varints, zigzag, `Sample::parse` (parse the digits as an integer, never through `f64`), `value`, `encode`, `decode`, `merge`.
- **Tests:**
  - §5.4's 27-byte vector, both ways.
  - Varints: 0 → `00`, 127 → `7F`, 128 → `80 01`, 300 → `AC 02`, `u64::MAX` → nine `FF` then `01`; a varint with an eleventh byte and a cut-off varint are errors. Zigzag: 0 → 0, −1 → 1, 1 → 2, −2 → 3, `i64::MAX` → `u64::MAX − 1`, `i64::MIN` → `u64::MAX`.
  - `Sample::parse`: `"20.5"` → `Dec{205,1}`; `"-0.25"` → `Dec{-25,2}`; `"45"` → `Dec{45,0}`; `"007"` → `Dec{7,0}`; `"1.0000000001"` (10 decimals) → `Float`; `"9007199254740993"` → `Float(9007199254740992.0)`; `"1e3"` → `Float(1000.0)`; `"+5"`, `".5"`, `"5."` → `Float`; `"inf"`, `"NaN"`, `"unavailable"`, `""`, `"−3"` (Unicode minus), `" 20"` → `Gap`.
  - **Lossless:** 10,000 random blocks (xorshift, seed 42) mixing scales 0–9, floats, gaps and equal times: `decode(encode(x))` gives the same times, and `value()` bit-for-bit equal (`to_bits`), gaps as gaps.
  - Mixed scales: `"20"` and `"20.25"` → scale 2, decoded `Dec{2000,2}` and `Dec{2025,2}`. Overflow: `"900719925474099"` with `"0.123456789"` → the first is stored as a float, and its value is still exact.
  - Errors: version 2, scale 10, a truncated float, trailing bytes, unsorted times, a time outside the hour, kind byte 2, a count larger than the points present.
  - `merge`: an identical point (same time and value) is dropped; the same time with a different value keeps both, `existing` first; the result is sorted.
  - **Size, synthetic:** a sensor reading every 30 s for an hour with a ±0.1 random walk at one decimal: at most 4.5 bytes per reading, block header included.
  - **Size, real** (skipped with a message if `tests/fixtures/dyson-7d.csv` is missing): encode every sensor-hour of the fixture; print bytes per reading for each sensor and overall; assert under 6.
- **Size:** about 400 lines.

### RE: The recorder

- **Owns:** `crates/lar-history/src/recorder.rs` (bodies), `crates/lar-history/tests/recorder.rs`.
- **Build:** §5.6. No I/O, no clock: every time comes from a `State` or an argument. Keep per-entity memory small (a `HashMap<String, Tracked>`; about 150 bytes per entity).
- **Tests** (rules as closures; times as offsets from `2026-11-08T00:00:00Z`; assert the exact `Vec<Op>`):

  | # | Setup | Expect |
  |---|---|---|
  | 1 | `classify` | `sensor.x` with `state_class` → Numeric, unit ""; with `unit_of_measurement: °F` → Numeric "°F"; `number.x` with a unit → Numeric; `climate.x` with a unit → Text; `sensor.x` without either → Text |
  | 2 | text `on` → `on` with new attributes → `off` | two `Op::Text` (the attribute-only change adds nothing) |
  | 3 | numeric `20.5` → same state, new attributes | one `Reading` |
  | 4 | numeric `20.5` → `unavailable` → `21` | three readings: `Some("20.5")`, `None`, `Some("21")` |
  | 5 | `min_change 0.5`: 20.0, 20.3, 20.6, 20.2 | saved 20.0, 20.6; 20.3 and 20.2 dropped |
  | 6 | `min_interval 10s`: 20, 21, 22, 23 at 0, 1, 2, 3 s, then `tick` at 5 s and at 13 s | 20 saved at 0; nothing at 5 s; at 13 s, 23 with its own time (3 s) |
  | 7 | `min_interval 10s`: 20 at 0, 21 at 1 s, `unavailable` at 2 s | 20 at 0; 21 at 1 s (released before the gap); gap at 2 s |
  | 8 | `min_interval 10s` + `min_change 0.5`: 20.0 at 0, 20.6 at 1 s, 20.1 at 2 s, tick at 15 s | only 20.0: the newest held value (20.1) is within 0.5 at release |
  | 9 | statistics: `start` at 0 with 20; 22 at 60 s; `unavailable` at 120 s; 21 at 240 s; `tick` at 300 s | the tick emits exactly `Stat5m{start_s 0, mean 21.0, min 20, max 22, secs 180}` |
  | 10 | a steady 20 for 20 minutes, `tick` every 5 minutes | four rows, each mean 20, secs 300 |
  | 11 | a steady 20, `tick` 8 hours after the last one | 96 rows, each mean 20, secs 300 |
  | 12 | a steady 20, `tick` exactly 30 hours after the last one | one row (the window that was open); a `tick` 5 minutes later emits one row with secs 300 |
  | 13 | `finish` 90 s into a window, the value held since its start | a partial row with `start_s` of that window and secs 90 |
  | 14 | unit changes from °C to °F | the °C window closes with a partial row; readings continue under the °F key |
  | 15 | excluded entity | no ops at all, also no statistics |
  | 16 | `start` with restored states | text and numeric states offered at their own `last_changed`; windows open at `now` |
  | 17 | `resync` | `Op::Gap` from the newest event time seen to `now`, then changed states only |
  | 18 | sensor without `state_class` (Home Connect's progress) | readings, never `Stat5m` |

- **Size:** about 550 lines.

### RU: History config and rules

- **Owns:** `crates/lar-config/src/history.rs` (the `deserialize_with` bodies and `validate`), `crates/lar-config/tests/history.rs`, `crates/lar-history/src/rules.rs` (bodies), `crates/lar-history/tests/rules.rs`.
- **Build:** §5.7.
- **Tests:**
  - This loads, with every value as written:
    ```yaml
    history:
      keep_raw: 365d
      exclude: ["sensor.*_signal_strength"]
      entities:
        "sensor.*_temperature": { keep_raw: forever }
        "sensor.circuit_*": { keep_raw: 30d, min_interval: 10s }
    ```
  - Spans: `30s`, `10m`, `12h`, `365d`, `4w`, `45` (seconds) parse; `1.5h`, `10 m`, `-5s`, `5y`, `""` fail with the exact message; `keep_raw: 30m` fails (below 1 h); `min_interval: 2d` fails; `flush_interval: 0s` fails; `min_change: -1` fails.
  - The main plan's old key `sensors:` is an unknown-field error naming `sensors`.
  - `validate`: `Sensor.X`, `sensor.a b` and `sensor.[ab]` are each reported, quoting the glob.
  - `glob_match`: `sensor.*` matches `sensor.a` and `sensor.` but not `switch.a`; `*` matches everything; `sensor.?` matches `sensor.a` only; `*_temperature` matches `sensor.evelyn_temperature`; `a*b*c` matches `abc` and `axxbyyc`.
  - `for_entity`: an exact key beats `sensor.*_temperature`; `sensor.evelyn_*` (13 literal characters) beats `sensor.*` (7); equal specificity goes alphabetically; an `exclude` glob wins over any rule; unset fields fall back to the top level; `Rules::default()` excludes nothing and keeps 365 days.
- **Size:** about 350 lines.

### CH: Chart data

- **Owns:** `crates/lar-history/src/chart.rs` (bodies), `crates/lar-history/tests/chart.rs`.
- **Build:** §5.8's three functions.
- **Tests:**
  - `pick_source`: 24 h inside the raw window → Raw; 8 days → Hourly; 24 h starting before `raw_since` → Hourly; either without statistics → Raw; `raw_since` None with statistics → Hourly.
  - `numeric`: 10 samples, width 800 → `Points` unchanged; only gaps → `Empty`; 2,000 samples over 1 h, width 100 → 100 buckets (36 s each), each with correct min/max/first/last; one spike sample in a bucket shows as that bucket's max; a value set once before the range and never changed fills every bucket up to `now` (and none after it); a gap in the middle gives `gap_after` on the bucket before and no bucket where nothing was a number.
  - `timeline`: `heat` 06:00, `off` 06:45, `unavailable` 10:00, `off` 10:05, now 12:00, end 24:00 → segments heat 06:00–06:45, off 06:45–10:00, off 10:05–12:00 (the gap left out, not merged across it); two neighbours with the same state merge; a row exactly at `end` is ignored.
- **Size:** about 300 lines.

### SV: The SVG renderer

- **Owns:** `crates/lar-api/src/ui/svg.rs` (bodies), `crates/lar-api/src/ui/svg_tests.rs` (F0 declares it in `svg.rs` as `#[cfg(test)] #[path = "svg_tests.rs"] mod tests;`, because `svg` is a private module).
- **Build:** §5.11's `render` and `human_bytes`, with plain string building (`write!` into a `String`). Escape `&`, `<`, `>`, `"` and `'` in every text and attribute value.
- **Tests** (time zone `America/Los_Angeles`, start `2026-11-08T08:00:00Z`, end `+1 h`):
  - `Points` with 20 at start and 22 at 30 minutes (unit °F), now after end: the y axis runs 20–22 in steps of 0.5; the path is exactly `M56.0,200.0 H424.0 V12.0 H792.0`; there are two circles with titles `2026-11-08 00:00:00: 20 °F` and `2026-11-08 00:30:00: 22 °F`.
  - A gap breaks the path into two `M` segments; with `now` at 45 minutes the line ends at x 608.0.
  - Y ticks: data 66.2–69.8 → step 1, ticks 66 to 70; data 0.125–0.175 → step 0.01, ticks 0.12 to 0.18 with two decimals; one value 5 → 4 to 6 in steps of 0.5. Compute ticks as integer multiples of the step (divide, then round with a 1e-9 tolerance), so float error never adds a tick.
  - X ticks over 24 h → step 3 h, labels `00:00`, `03:00`, …; over 7 days → 1 d at local midnight, label `Nov 8`; a range across the DST change on 2026-11-01 still puts day ticks at local midnight.
  - Buckets: one `rect.bk` per bucket with its title; no joining line after `gap_after`.
  - Hourly: one `path.band`, a mean line, and 24 `rect.hit` for a day.
  - Timeline: states `heat`, `off`, `heat` → classes `s0`, `s1`, `s0`; a state `<b>&` appears only escaped; nine distinct states wrap to `s0`.
  - `Empty` → the message; no `<script` anywhere in any output.
  - `human_bytes`: 999 → `999 B`, 1_234 → `1.2 kB`, 12_345_678 → `12.3 MB`, 1_500_000_000 → `1.5 GB`.
- **Size:** about 450 lines.

### AP: The history API

- **Owns:** `crates/lar-api/src/history.rs` (bodies), `crates/lar-api/tests/history_api.rs`.
- **Build:** §5.10, with `FakeHub` + `FakeHistory`.
- **Tests:**
  - No history reader → 404 with the message, for all three routes.
  - `period/2026-11-08T00:00:00Z?filter_entity_id=sensor.a,switch.b&end_time=2026-11-08T12:00:00Z` → the fake saw exactly that `PeriodQuery`; the JSON is a list of two lists of full state objects with `last_updated` equal to `last_changed`.
  - `minimal_response`: the second and later items are exactly `{"state","last_changed"}`; `no_attributes`: `attributes` is `{}`.
  - `/api/history/period` without a start: start is now − 1 day (within a second); without `filter_entity_id` → 400.
  - `start` `2026-11-08T00:00:00%2B00:00` parses; `2026-11-08T00:00:00` (no offset) → 400 with the message; end before start → 400.
  - Statistics: `period=hour` → the fake saw `Period::Hour`; `start` and `end` come back as numbers (`1794096000000`); `period=day` → 400; a missing `statistic_id` → 400.
  - Status: every field present, `growth_per_day` null when `None`.
  - Error mapping: `TooLarge` → 400, `Closed` → 503, `Corrupt` → 500, each with `{"message"}`.
  - Without a token or session → 401, as other `/api` routes.
- **Size:** about 400 lines.

---

## 8. Wave 2 (3 chunks: SW, SR, WR)

### SW: SQLite writes, packing, purge, import rows

- **Needs:** CO and RU merged.
- **Owns:** `crates/lar-history/src/sqlite/write.rs` (bodies), `crates/lar-history/tests/sqlite_write.rs`.
- **Build:**
  - **`append(ops)`:** one `BEGIN IMMEDIATE` transaction. `Reading` → `staging`. `Text` → its attribute set (hash: FNV-1a 64 of the attributes' JSON, stored as `i64`; reuse a row whose hash and JSON both match), then `text_states`. An existing row at the same time with the same state is skipped; with a different state, try 1 ms later, up to 1000 times. `Stat5m` → `stats_staging`. `Gap` → `gaps`. Each touched series gets `last_ms` raised and `first_ms` set if NULL (once per series per batch).
  - **`pack(before_hour)`:** one transaction.
    1. Read every `staging` row with `at_ms < before_hour × 3_600_000` in rowid order; group by (series, hour); for each group decode the existing block (if any), `codec::merge`, `encode`, `INSERT OR REPLACE` into `num_blocks`; delete exactly the rows read.
    2. Read every `stats_staging` row with `start_s < before_hour × 3600`; merge rows with the same (series, start) and fold in an existing `stats_5m` row for that key (mean weighted by `secs`, min of mins, max of maxes, sum of `secs`); `INSERT OR REPLACE` into `stats_5m`; delete the rows read.
    3. For each (series, hour) touched in step 2, compute the hour from all its `stats_5m` rows the same way, and `INSERT OR REPLACE` into `stats_hour` with `imported = 0`.
  - **`purge(now, rules)`** (D43), one transaction: per series, `rules.for_entity(entity).keep_raw`; with `For(d)`, cutoff = now − d: delete `num_blocks` with `hour < hour_of(cutoff)`, staged readings older than the cutoff, and `text_states` older than the cutoff except the newest one before it. Then `stats_5m` older than `KEEP_5M`, `gaps` older than 365 days, and attribute sets no text row uses. Finally `INSERT OR REPLACE INTO size_log` today's UTC date with `page_count × page_size`.
  - **`import_hourly(key, rows)`** (D40): get-or-create the series; skip rows whose hour doesn't end before `first_ms` (all are allowed when it is NULL); `INSERT OR IGNORE` the rest with `imported = 1`. One transaction.
- **Tests** (a temporary file; read back with plain SQL and `codec::decode`):
  - A batch of 3 readings, 2 texts, 1 stat and 1 gap lands in the right tables.
  - The same attribute set twice → one `attributes` row; a different one → two. Reuse checks the JSON, not just the hash: a row inserted by hand with the same hash and different JSON is not reused.
  - Text at the same time: same state skipped; a different state lands 1 ms later.
  - `first_ms`/`last_ms` after two batches.
  - Pack: 120 readings over two hours → two blocks with the right counts, staging empty, decoded values equal the inputs; packing again changes nothing; a reading staged later for an already-packed hour is merged into its block; an exact duplicate is dropped.
  - Pack statistics: twelve 5-minute rows → twelve `stats_5m` rows and one hourly row (mean weighted by `secs`: rows of mean 20 for 300 s and mean 23 for 100 s give 20.75); two partial rows for the same window (D34, 90 s at 20 and 210 s at 30) merge into one with mean 27 and secs 300.
  - Purge: `keep_raw 1h` deletes older whole hours only; text keeps the row in effect at the cutoff; `forever` deletes nothing; `stats_5m` older than 10 days goes, `stats_hour` stays; an orphaned attribute set goes; `size_log` gets today's row.
  - Import: rows before `first_ms` are imported with `imported = 1`; overlapping ones are skipped; a second import skips everything; with `first_ms` NULL everything is imported.
  - **Write volume** (printed, not asserted): 200 series, a reading each per 30 s batch for one hour, then a pack: the WAL file's growth per batch and for the pack.
- **Size:** about 600 lines.

### SR: SQLite reads

- **Needs:** CO and CH merged.
- **Owns:** `crates/lar-history/src/sqlite/read.rs` (bodies), `crates/lar-history/tests/sqlite_read.rs`.
- **Build:** §5.8's query rules for `series`, `readings`, `chart`, `period`, `statistics` and `status`. Decode blocks newest first and stop once a page is full. The reading in effect at `start` comes from the newest earlier block or staged row.
- **Tests** (data inserted with plain SQL and `codec::encode`, independent of SW):
  - `series`: `first` includes imported hourly rows; `raw_since` is the oldest kept block or staged row; `has_stats`.
  - `readings`: 250 readings across packed hours and staging → pages of 100, 100, 50 newest first with the right `earlier`/`later`; `After` returns the 100 oldest after the time, newest first; text rows carry `until` across a page boundary and `None` for the current one; for hours before `raw_since`, hourly rows with `hourly` set; rows from an older °C series appear with their unit.
  - `chart`: 24 h of 30-second readings → `Points` (≤ 800) starting with the value in effect at `start`; 30 days → `Hourly`; a text entity → `Timeline`; with an older °C series the note mentions °C; nothing in range → `Empty`.
  - `period`: two entities in the asked order, the first item stamped at `start`; numeric `20.0` comes back as `"20"`, a gap as `"unavailable"`, attributes `{"unit_of_measurement":"°F"}`; an entity without rows is left out; 50,001 rows → `TooLarge`.
  - `statistics`: hourly from `stats_hour` only; 5-minute includes merged staged rows; only the newest series.
  - `status`: sizes from the files; growth from a `size_log` with rows 7 days apart; `None` with one row; the newest 10 gaps.
- **Size:** about 650 lines.

### WR: The history thread and the recorder task

- **Needs:** RE merged.
- **Owns:** `crates/lar-history/src/writer.rs`, `crates/lar-history/src/task.rs` (bodies), `crates/lar-history/tests/writer.rs`, `crates/lar-history/tests/task.rs`.
- **Build:** §5.9. The thread follows `lar-store/src/writer.rs`. `HistoryHandle::status` fills `write_errors` and `last_write` on top of the store's answer.
- **Tests:**
  - **Thread** (a recording `HistoryStore` fake in the test file, real thread): calls arrive in order; a failing `append` is counted and logged, and the next one still runs; queries see every append queued before them; `close` drains, and later calls get `Closed`; dropping the handle drains and exits.
  - **Task** (paused time, `FakeClock` from `2026-11-08T07:58:00Z`, a real `Bus` and `StateMachine`, and a recording fake `Sink` with no thread):
    - Subscribing happens inside `spawn`: a state set right after `spawn` returns (before the task first runs) is recorded.
    - A reading of a measurement sensor at 07:58:10 reaches the sink at the first flush (07:58:30), not before.
    - The 08:00 boundary produces a `Stat5m` for 07:55 in the following flush.
    - Maintenance 60 s after start (07:59:00): flush, pack, purge, in that order; then every 24 h.
    - Pack at 08:01:00 with `before_hour = hour_of(08:00)`, right after a flush; again at 09:01:00.
    - A `FakeClock::jump` of +3 h: the next loop closes the missed windows (one tick) and packs.
    - `Lagged`: with a bus of 1024 and 2,000 quick sets before the task runs, a `Gap` op and the current states arrive.
    - Cancel: the partial window and held readings are appended, then `close` is called, all within 1 s.
- **Size:** about 550 lines.

---

## 9. Wave 3 (3 chunks: WI, UI, CL)

### WI: Wiring, the pipeline test and the crash test

- **Needs:** SW, SR and WR merged.
- **Owns:** `crates/lar/src/serve.rs`, `crates/lar/src/hub.rs`, `crates/lar/tests/history_check.rs`, `crates/lar-history/tests/pipeline.rs`, `crates/lar-history/examples/crash_loop.rs`.
- **Build:**
  - **`serve`:** with the `history` feature and `history.enabled`, open `history.db` (relative to the config dir) with `SqliteHistory::open` before the runtime starts, as the store is; an open failure is a startup error naming the file. Build `Rules::from_config`, `HistoryHandle::spawn`, and call `lar_history::spawn` after `states.restore` and **before** `Supervisor::start`, with its own cancellation token and `Timings { flush_every: history.flush_interval, ..Default }`. Pass the handle to `LarHubDeps` as `history: Option<Arc<dyn HistoryReader>>`.
  - **Shutdown:** cancel the recorder after the API stops, together with the store subscriber, and wait for both within `SHUTDOWN_BUDGET`.
  - **`lar check`:** `validate` and `Rules::from_config` problems are printed with the `lar.yaml` path.
  - **`hub.rs`:** `history()` returns the handle.
- **Tests:**
  - `pipeline.rs` (paused time, `FakeClock` from `2026-11-08T07:00:00Z`, a real `StateMachine`, `Bus`, `HistoryHandle` and `SqliteHistory` in a temporary directory): publish `sensor.t` (°F, measurement) every 30 s with a slow ramp, `switch.s` every 20 minutes, for 2 h 10 min; cancel and await the task. Then reopen the file with `SqliteHistory::open` (no thread, no paused clock) and check: every published value is in `readings`; hour 07:00 has a block and an hourly row equal to the mean of its twelve 5-minute rows; `chart` for the last 24 h is `Points`; `switch.s`'s `Timeline` has the right segments. Start a second run on the same file with the same final states restored, for 2 simulated minutes: afterwards no reading appears twice in `readings`, and after a `pack` no block holds a duplicate (D39).
  - `history_check.rs`: `lar check` on a config with a bad glob prints it with the path and exits 1; a valid `history:` section passes; `enabled: false` starts without creating `history.db` (run `lar serve --exit-when-ready`).
  - The existing `e2e`, `midnight_e2e`, `dyson_e2e` and `live_config_e2e` tests still pass.
- **`examples/crash_loop.rs`** (X2 for history, the shape of `lar-store`'s): `--path FILE --iterations N`. The child opens `SqliteHistory`, appends batches of 50 readings for 20 series with an increasing counter, packs every 10th batch, and prints `ACK n` after each append returns. The parent kills it with SIGKILL after 50–500 ms, reopens, runs `PRAGMA integrity_check` (must be `ok`), and checks that every acknowledged batch's readings are present, staged or packed. Run it with `--iterations 100` (debug build) and put the result in the report.
- **Size:** about 450 lines.

### UI: The entity page's history section and the status page

- **Needs:** SV merged.
- **Owns:** `crates/lar-api/src/ui/history.rs` (bodies), in `crates/lar-api/src/ui/mod.rs` only `entity_page`, the `entity` handler's query parsing and the `status` handler, `templates/entity.html`, `templates/status.html`, `templates/style.css`, `crates/lar-api/tests/ui_history.rs`.
- **Build:** §5.11's page parts. Put the parsing of `range`, `end`, `before` and `after`, the link building and the row formatting in `ui/history.rs` as pure functions, unit-tested in `ui/history_tests.rs` (declared with `#[path]` as SV's are), with durations formatted as `2h 3m`, `45s`, `3d 4h`.
- **Tests** (pages through `FakeHub` + `FakeHistory`, as `tests/ui_entities.rs` does):
  - Without history: the entity page and status page look as before (no "History" heading).
  - With history: the default request asks `chart` and `readings` for 24 h ending now (within a second) with width 800; the page contains the SVG and the range links with `24h` marked current.
  - `?range=7d&end=2026-11-08T00:00:00Z` → the queries use exactly that window; "Earlier" links to `end=2026-11-01T00:00:00Z`; "Later" links to `2026-11-15…` unless that is after now, when it's absent.
  - `?range=bogus` → 24 h; `?end=yesterday` → 400.
  - `all` uses the earliest `first` from `series` and shows neither Earlier nor Later.
  - The table: numeric rows show value and unit; text rows show "Lasted 2h 3m" and "still"; hourly rows say "hourly mean" with min and max; "Older" links to `before=<last row's time>` keeping `range` and `end`.
  - A chart answer of `Err(Closed)` shows "History unavailable: history is closed" and the page is still 200 with its controls.
  - A state string `<script>` in a timeline appears only escaped.
  - Status: size `12.3 MB`, growth "not known yet" for `None`, write errors with the `bad` class when non-zero, gaps listed.
- **Size:** about 450 lines.

### CL: `lar history`

- **Needs:** AP merged.
- **Owns:** the `history` function in `crates/lar/src/cli.rs` (F0's stub), `crates/lar/tests/history_cli.rs`.
- **Build:** §5.12. `GET /api/history/period/{start}?filter_entity_id=<id>&end_time=…&minimal_response` with the existing helpers in `cli.rs`. Print oldest first: local time (`%Y-%m-%d %H:%M:%S`), the state, and the unit from the first item's attributes; for text states, how long each lasted (`for 2h 3m`, or `still` for the last). `--csv` prints `time,state` with UTC RFC 3339 times and nothing else. `--stats hour|5minute` uses `/api/lar/statistics` and prints start, mean, min and max. Exit 0 with rows, 1 with none ("no history for <id> in that range") or bad arguments, 2 when Lar can't be reached (Phase 1 plan §5.10).
- **Tests** (against `lar_api::router` with `FakeHub` + `FakeHistory` on a loopback port, as `tests/states.rs` does): `--since 2h` asks for now − 2 h (within a second); `--since 2026-11-08T00:00:00Z` passes through; `--since 5y` → exit 1; the table and CSV outputs for a numeric and a text entity match exactly (time zone set with `TZ=America/Los_Angeles` on the child process); `--stats hour` prints four columns; no rows → exit 1; no server → exit 2.
- **Size:** about 250 lines.

---

## 10. Wave 4 (2 chunks: E, HI)

### E: End to end, CI, footprint and the soak run

- **Needs:** every earlier card merged except HI.
- **Owns:** `crates/lar/tests/history_e2e.rs`, `crates/lar-history/examples/soak.rs`, `dev/ci-config/**`, `.github/workflows/ci.yml`, `budgets.toml`, the Phase 3 section of `bench/BASELINE.md`, `bench/results/phase3/**`.
- **End-to-end test `history_e2e.rs`** (real time, under 60 s):
  1. Start two `mock-dyson`s and `mock-ntfy` in-process; write a temporary config from `dev/live-config` pointed at them (as `dyson_e2e.rs` does), with `history: {flush_interval: 1s}`.
  2. Start the real binary; wait for `READY`.
  3. Three times: `set_env("tact", …)` on the office mock, then `lar call dyson.refresh` (the plugin's own environment poll is at least 10 s apart). Then `lar call climate.set_hvac_mode` off on Evelyn.
  4. Within 5 s: `lar history sensor.office_temperature --since 10m --csv` lists the three readings in order; `lar history climate.evelyn` shows its first state, then `off`.
  5. `GET /ui/entities/sensor.office_temperature` with the API token → 200 with an `<svg` and the readings table; `GET /api/history/period/…` and `/api/lar/history/status` answer.
  6. One more `set_env` and `dyson.refresh`; as soon as `lar states office_temperature` shows it, SIGTERM: exit 0 within 5 s. Start again, and the last reading is in `lar history` (saved at shutdown, before any flush).
  7. `history.db` exists next to `lar.db`, and `history: {enabled: false}` in a second run creates no file and serves 404 on the history API.
- **CI:** `dev/ci-config` needs no change for history (it's on by default); add a comment in its `lar.yaml` saying so. Make sure the `footprint` job's config directory is fresh each run, so `history.db` doesn't carry over. Check the workflow with `actionlint` if it's installed.
- **Soak run** (`examples/soak.rs`, `--series 200 --interval 30 --days 7 --path FILE`): drive `SqliteHistory` directly with simulated time, the way the task would: a batch every 30 s, a pack every hour, a purge every day; values as random walks at one decimal, with the change share L0 measured for the Dysons. Report bytes per reading, file size per simulated day, the largest WAL size seen, and the WAL growth per batch and per pack. Run it once with 200 series and once with the Dysons' 8, and put both in `BASELINE.md` against §2.3.
- **Footprint** (Mac, quiet machine, nothing else building, mocks running as in Phase 2):
  - `cargo xtask size`, `cargo xtask startup --config dev/ci-config`, and `cargo xtask idle --duration 10m --config dev/ci-config`, once as is and once with `history: {enabled: false}` in a scratch copy of the config, to get history's own cost.
  - Update `budgets.toml`'s `aarch64-apple-darwin` baseline and add a "Phase 3" section to `BASELINE.md`: size, startup and idle against Phase 2; history on against off (target: under 1 MB of RSS); the size of `lar_history` with `cargo bloat --profile bloat --crates`.
- **Size:** about 450 lines plus the measurements.

### HI: Import of HA's statistics

- **Needs:** SW merged.
- **Owns:** `crates/lar-history/src/ha_import.rs` (bodies), `crates/lar-history/tests/ha_import.rs`, the `history` function in `crates/lar/src/import.rs` (F0's stub), `crates/lar/tests/import_history.rs`.
- **Build:**
  - `ha_import.rs`:
    ```rust
    pub struct HaStatistic { pub statistic_id: String, pub unit: String, pub hours: usize }
    /// Opens with `file:<path>?mode=ro&immutable=1`; never writes.
    pub fn open(path: &Path) -> Result<HaDb, HistoryError>;
    impl HaDb {
        pub fn schema_version(&self) -> Result<Option<i64>, HistoryError>;   // max(schema_version) from schema_changes
        /// Recorder-sourced statistics with a mean: `mean_type = 1` if that column exists, else `has_mean = 1`.
        pub fn statistics(&self) -> Result<Vec<HaStatistic>, HistoryError>;
        /// Hourly rows with mean, min and max all present, oldest first; `secs` 3600.
        pub fn hourly(&self, statistic_id: &str) -> Result<Vec<Stat>, HistoryError>;
    }
    ```
    Read column lists with `PRAGMA table_info`; `start_ts` is epoch seconds as REAL; statistic ids containing `:` (external sources) are skipped.
  - **`lar import history`:** the config directory from `--config` or `LAR_CONFIG`; load `lar.yaml` for `history.path`; open `history.db` with `SqliteHistory::open`. The entities are each `--entity`, or else every entity of `numeric_series()`. For each that HA has: import with `import_hourly` in chunks of 5,000 rows, into the series with HA's unit (a unit that differs from Lar's current one starts its own series, D33, and the output says so). Print per entity: unit, hours imported, first and last hour (local), and how many were skipped because Lar already has them. Entities HA doesn't have are listed once. Print HA's schema version first. Say that it's safe while Lar runs, and that a file copied while HA was running may miss its newest minutes. Exit 0 on success, 1 otherwise.
- **Tests:** build two small HA databases in the test with rusqlite: one with `has_mean` only, one with `mean_type` as well (a statistic with `mean_type = 2`, circular, must be skipped). Check `statistics()` and `hourly()` (NULL means skipped, external ids skipped); then, through the real binary in a temporary config directory: an import into an empty `history.db` with `--entity`; a second import skips everything; with Lar's own readings present, hours from `first_ms` on are skipped; a missing file → exit 1; a unit mismatch says so.
- **Size:** about 450 lines.

---

## 11. Wave 5: Going live (main session with Jim)

Each step is small; stop and fix anything that surprises. Restart the service only between runs: not within 10 minutes of 00:00 (midnight tasks), 06:45 (Wakeup) or 19:30 (Bedtime).

1. **Upgrade the service.** `lar check --config "~/Library/Application Support/Lar"`; build `--release`; **`rm` `~/.local/bin/lar`, then copy** the new binary (never `cp` over it: the next exec is SIGKILLed); `lar service install --config "…/Lar"` again. `history.db` appears next to `lar.db`.
2. **First look** (after an hour): the status page shows the file and its size. On `sensor.evelyn_temperature` and `sensor.office_temperature`, the 1 h and 6 h charts show every reading as a point and the table lists them; `climate.evelyn`, `fan.office` and `switch.evelyn_night_mode` show timelines. Compare a few values with HA's history for the same minutes.
3. **Statistics** (after 2 hours): `curl` `/api/lar/statistics?statistic_id=sensor.evelyn_temperature&period=hour` with the API token; check one hour's mean against the readings by eye.
4. **The hourly band** (after about 3 hours). Make a scratch copy of the config directory **without `plugins/`** (a Dyson takes at most three MQTT clients, and HA and Lar hold two), with `api.listen` on `127.0.0.1:18124`, `history.keep_raw: 1h`, and a copy of `history.db` (`sqlite3 history.db ".backup …"`). Run `lar serve` on it for 2 minutes (the purge runs after 60 s), then open `/ui/entities/sensor.evelyn_temperature?range=7d`: the hourly mean with its band. Delete the scratch copy.
5. **The crash test on the Mac:** `cargo run --release -p lar-history --example crash_loop -- --path <scratch>/h.db --iterations 100`. Record the result.
6. **Measure** with the real Dysons and Home Connect connected: `cargo xtask idle --duration 10m --config "…/Lar"`, added to `BASELINE.md` against Phase 2's live number and main plan §3's ≤ 20 MB.
7. **Optional: HA's statistics** (Jim's call; the VM is down since 2026-11-09, and its database is the only record of the Dysons before Lar). If Jim wants graphs from before Lar: he copies `home-assistant_v2.db` out of the VM (an HA backup with the database included, or the Samba or SSH add-on), to `~/Library/Application Support/Lar/ha.db` with mode 0600. `lar import history --from …/ha.db --config "…/Lar"`; check a 1 y chart; record the schema version and `statistics_meta` columns in §2.2; delete the copy.
8. **The first week:** each day, note the size and growth from the status page in §15; look at any gap or write error.
9. **Write back to the main plan:**
   - §3: Phase 3's numbers (size, idle with history on and off).
   - §4.3: done; the `entities:` key (D35); measured change rates and bytes per reading; the write-volume numbers.
   - §5.1: the recorder and `history.db` as built (D28, D36).
   - §5.4: the history API routes and the chart rules (D37, D38).
   - §5.5: `crates/lar-history` contents.
   - §6: Phase 3 done.
   - §11: what Jim provided.

**Rolling back** at any point: `history: {enabled: false}` in `lar.yaml` and restart; delete `history.db` to drop the data. Nothing else depends on it.

---

## 12. Exit checklist

- [x] Every agent wave (0–4) merged; `cargo test --workspace --all-features`, clippy and `cargo deny check` are clean on macOS, with no change to `deny.toml`.
- [x] E's end-to-end test passes locally. CI not checked: nothing is pushed yet.
- [ ] ~~L0's change rates and fixture are recorded (§2.4).~~ Dropped by Jim 2026-11-10.
- [x] Both Dysons' entity pages show history recorded by Lar: individual readings for the last day, and timelines for the text entities (§11 step 2).
- [x] The hourly band shows beyond the raw window on a scratch copy with `keep_raw: 1h` (§11 step 4).
- [x] The crash test passes 100 kills on the Mac (§11 step 5).
- [x] Footprint with history on is in `BASELINE.md` and inside main plan §3's budgets; history adds under 1 MB of idle RSS.
- [ ] ~~A week of size and growth recorded in §15.~~ Dropped by Jim 2026-11-10.
- [x] The main plan is updated (§11 step 9): revision 9.

---

## 13. What Jim needs to provide

**For L0:** nothing new. HA's session in the browser pane (from Phase 2) is enough to read its history API.

**For wave 5:**
- Nothing for the main exit.
- Optionally, a copy of `home-assistant_v2.db` from the VM, to import HA's long-term statistics (§11 step 7).

---

## 14. Risks

| Risk | Mitigation |
|---|---|
| F0 gets a contract wrong, and wave 1 builds on it | The contracts are written out here; the orchestrator reviews F0 closely; changes go through the orchestrator |
| A codec bug silently corrupts readings | Lossless round trip on 10,000 random blocks, an exact byte vector, a real-data fixture, and the pipeline test comparing every published value |
| Statistics are subtly wrong (weighting, windows, restarts) | RE's exact table, SW's weighted-merge cases, the pipeline test's hour-equals-its-twelve-windows check, and a check by eye against HA in wave 5 |
| `history.db` grows faster than expected as sensors are added | Recording rules and per-entity retention; size and growth on the status page; E's soak run against §2.3 before going live |
| SD-card wear on a Pi | D29's staging and hourly packing; E measures write volume per batch and per pack |
| The history thread falls behind or a query is slow, and the UI stalls | Queries and writes share one thread; decoding stops once a page is full; long ranges use hourly rows (D37); flushes are one transaction every 30 s |
| A crash loses history | WAL with `synchronous=NORMAL` survives process kills; the crash test checks 100 of them; a power cut loses at most the last batch, and startup re-offers restored states (D39) |
| Recording adds memory | A 512 KiB page cache, about 150 bytes per tracked entity; E measures history on against off |
| HA's database schema differs from what HI expects | HI reads columns with `PRAGMA table_info` and handles `has_mean` and `mean_type`; the import is optional and read-only on HA's file |
| Parallel agents fill the disk or the memory | At most 3 at once, one target directory each, deleted after merging, `df -h` before each batch, no release builds before E |

---

## 15. Progress log

**2026-11-08/09: agent waves 0–4 merged on local `main`** (not pushed). F0, then CO, RU, RE, CH, SW, WR, SR, SV, AP, WI, UI, CL, HI and E, each a Sonnet worktree agent, reviewed and merged in that order. After the last merge: `cargo fmt`, `cargo clippy --workspace --all-targets --all-features -D warnings` and `cargo deny check` are clean, and `cargo test --workspace --all-features` passes 883 tests with 0 failures (6 ignored are the existing live tests).

**L0 not done.** The Home Assistant VM was down (192.168.68.55: host down), so there are no Dyson change rates and no `tests/fixtures/dyson-7d.csv`. CO's real-data size test skips until the fixture lands. E's soak run used a change on every reading (worst case) instead.

**Changes and decisions made while merging:**
- **Plan errors fixed.** AP's card had the wrong epoch ms for 2026-11-08 (corrected to `1794096000000`). SR's card expected `Points` for 24 h of 30 s readings, but that is 2,880 readings, so D37 gives `Buckets`; SR tests 1 h, 10 h and 30 d instead.
- **D37 refined.** The raw window reaches back to any start until something older than the raw readings exists (a purge or an import). Without this, a new install's default 24 h chart, and §11 step 2's first look, showed hourly rows. The rule is in `sqlite/read.rs`'s `chart`, and `pipeline.rs` checks it.
- **CO:** `"-0"` parses as `Float(-0.0)`, so negative zero round-trips bit for bit (D30). Synthetic size: 4.02 bytes per reading.
- **RE** classifies numbers with `codec::Sample::parse` (it started with a stand-in while CO ran).
- **Accepted outside-card edits.** UI made the private `entity_page` async and gave it the page's query settings. HI added `rusqlite` (already a workspace crate) as a dev-dependency of `lar`. WI put the `lar check` history problems into `semantic_problems`, so `lar serve` also refuses a bad `history:` section.
- **SW and SR** use `prepare`, not `prepare_cached`, because rusqlite's cache feature isn't enabled. That could be a later optimisation.

**WI crash test** (debug, `--iterations 100`): 0 failures, 48,928 acknowledged batches, `integrity_check` `ok` every time.

**E's measurements.** Details are in `bench/BASELINE.md` Phase 3; the HA VM was down during them.

| | Measured | Plan (§2.3 / §1.1) |
|---|---|---|
| Binary | 6.19 MB (+6.3 %) | ratchet raised in `budgets.toml` |
| Physical footprint, history on vs off | +0.64 MB | under 1 MB |
| Startup to READY, p50 | 133 ms both ways | — |
| Raw blocks, bytes per reading | 4.0 (4.8 with pages) | ~3 |
| 200 series, every reading a change: growth | ~3.0 MB/day after day 10, ~1.1 GB/yr | ~670 MB/yr |
| 200 series: WAL per 30 s batch | 8 pages | 2–3 |
| 200 series: WAL per hourly pack | ~1,400 pages; ~237 MB/day of WAL | ~600 pages; ~80 MB/day |
| 2 Dysons (8 series), worst case | 0.24 MB/day | ~35 MB/yr |

**Open: write volume is about 3× the estimate**, from the `series` row updates per batch and the pack rewriting blocks and statistics. It is fine for the Mac and for the two Dysons, but worth a look before a Pi with an SD card.

**2026-11-09, wave 5:**
- **Step 1 (upgrade), 17:17.** The release build first failed: the Xcode license prompt was back, and Jim accepted it. `lar check` passed on the live config. `lar service install` failed with "Bootstrap failed: 5" again, and a plain `launchctl bootstrap` brought the service back.
- **Local Network permission.** The new binary lost it, so the Dysons failed with "No route to host" (os error 65). Jim re-allowed `lar`, and after a `launchctl kickstart -k` both Dysons connected. The later redeploy (below) did not need the permission again.
- **Bug found live, fixed and redeployed at 17:38.** Disconnected Dyson sensors report `unavailable` with no unit or `state_class`. The recorder classified those as text, so every disconnect started a second series for the entity and cut its statistics window (27 → 35 series in 20 minutes). Now an `unavailable`/`unknown` state stays a gap in the entity's current series, and counts as a gap in its statistics. Before an entity's first real state, it records nothing. Tests t19 and t20 in `tests/recorder.rs` cover it. The 20-minute-old `history.db` was deleted at the redeploy. Since then there is one series per entity (21).
- **First check after the redeploy:** `lar history` and the status page (127.7 kB, 21 series, no write errors) answer, and the entity page has its SVG.
- **Step 5 (crash test, release, scratch file):** 100 iterations, 0 failures, 108,545 acknowledged batches, `integrity_check` `ok` every time. Took 1 min 43 s.

**2026-11-10, wave 5 continued** (a day later than planned):
- **Two service restarts at 17:57 and 17:59** came with the new `lg_thinq` plugin (washer and dryer). The series count rose from 21 to 29, all legitimate: LG, the dishwasher, and Office's temperature and humidity once they had values. There are no duplicate series.
- **Step 2 (first look).** Seen as pages fetched with the API token, because the UI login needs Jim's password:
  - Evelyn's 1 h, 6 h and 24 h charts show every reading as a point on a step line (3, 27 and 173 points), with the table underneath.
  - `climate.evelyn`, `fan.office` and `switch.evelyn_night_mode` show timelines.
  - Restarts appear as 1–2 s `unavailable` rows.
- **Bug found and fixed.** Office's 24 h chart fell back to the hourly band. Its readings started mid-hour (05:41), but its hourly row starts at 05:00, which the raw-window rule from wave 4 counted as older data. The rule now compares whole hours (`sqlite_read.rs`: `chart_raw_until_hours_are_purged`).
- **Step 3 (statistics).** `/api/lar/statistics` gives hourly rows for Evelyn's temperature. The 15:00 hour's stored mean (68.91, min 68.6, max 69.2) equals the time-weighted mean of its five readings, worked out by hand.
- **Step 4 (hourly band).** A scratch copy (no plugins, API on 127.0.0.1:18124, `keep_raw: 1h`, run from the target dir) purged all but the current hour's raw block 60 s after start. Then the 7 d and 24 h charts drew the hourly band (one `path.band`, 26 and 24 hit areas), and the table showed "hourly mean" rows. Their three-decimal means (`69.789 °F`) now round to two decimals.
- **Redeploy at 19:41**, after Bedtime ran at 19:30. Lar's own history shows Evelyn's fan and night mode turning on at 19:30:00–01. Both Dysons reconnected at once, with no Local Network prompt. Office's 24 h chart then drew its 40 readings.
- **Not Phase 3:** Lar's stylesheet sets no colours, so in a dark-mode browser its pages show black text on a dark background.
- **L0 and step 7:** Jim took the HA VM down. L0 now uses Lar's own data after a week (§6), and step 7 is Jim's call.
- **Step 6 (live idle, 19:43–19:53).** The service was stopped for the run. Idle RSS p50 12.71 MB, max 16.30 MB, physical footprint 5.82 MB, CPU 0.038 %. That is inside §3's 20 MB. It is not like for like with Phase 2, because the LG plugin was added in between and the HA VM is down (`bench/BASELINE.md`, Phase 3 wave 5). The service came back at 19:53 with both Dysons connected.
- **Closed 2026-11-10.** Jim dropped the long-term checks: the week of growth (step 8) and L0. The status page keeps showing size and growth, and CO's real-data test still skips without a fixture. Step 7 stays optional. Step 9 is done: the main plan is at revision 9.
- **Gaps in the readings table, explained.** About 6 of each Dyson entity's 9 `unavailable` rows over two days are 1-second blips at service restarts. There were six restarts on 2026-11-10: the LG setup and wave 5's redeploy and measurement. The Dyson plugin marks its entities unavailable until MQTT connects, about 0.5 s later. The rest is real:
  - a 3-minute network outage at 03:01 on 2026-11-10, which also hit Home Connect;
  - VOC sensors going unavailable for about a minute when the fan starts;
  - Office's temperature and humidity stopping when Wakeup turns its heater off;
  - the dishwasher's `unknown` while it's off.
- **Restart gaps fixed 2026-11-10 (Dyson plugin, `d39184e` and `a66d584`).** The plugin no longer publishes `unavailable` when Lar stops, and no longer publishes its empty cache before the first connection. Its first publish also waits for the environment data, so the sensors don't flash `unknown`. Checked live: the restarts at 20:16:42 and 20:17:18 left no rows on any Dyson entity. Home Connect had the same pattern: it published a newly found dishwasher before reading its status, so its entities read `unknown` for about a second. Fixed in `04830d5`. LG and ntfy were clean. The recorder also no longer writes a second gap row when `unknown` follows `unavailable` (`3d68dee`). Checked live: the restarts at 20:25:25 and 20:26:03 left no rows on any of the 29 recorded entities.
